//! The settings store over `settings.json` (SET-1..SET-4).

use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use onda_domain::cleanup::{CleanupModel, CleanupPrompt, CleanupProvider};
use onda_domain::hotkey::Shortcut;
use onda_domain::language_menu::encode_recent;
use onda_domain::languages::{
    LanguageSetting, StoredLanguage, default_language, resolve_stored_language,
};
use onda_domain::messages::UserMessage;
use onda_domain::models::{Catalog, ModelId};
use onda_domain::preferences::Preferences;
use onda_domain::replacements::{ReplacementRule, decode_rules};
use onda_domain::routing::default_model;
use onda_domain::types::{ActivationMode, HistoryRetention, OutputMode};
use serde_json::{Map, Value};

use crate::Key;

type Observer = Box<dyn Fn(Key) + Send + Sync>;

/// Typed access to `<data>/settings.json`.
///
/// The file is read at [`Settings::open`] and cached. Every setter takes an
/// exclusive lock on the sibling `settings.json.lock`, rereads the file,
/// applies only its own keys, and replaces the file atomically through a
/// uniquely named temp file. Other instances and processes may write the same
/// file: a write never undoes theirs, keys this version does not know are
/// kept, and the cache picks up the file's latest contents on each write.
/// Getters never write and never fail. A missing key uses its default.
/// Invalid values usually use the default and are logged (SET-2). A corrupt
/// or unreadable file disables history saving and age pruning.
///
/// `Settings` is `Send + Sync`; share it behind an `Arc`.
pub struct Settings {
    path: PathBuf,
    values: Mutex<CachedSettings>,
    observer: Option<Observer>,
}

#[derive(Default)]
struct CachedSettings {
    values: Map<String, Value>,
    preferences: Preferences,
}

/// Consistent read-only view over the in-memory settings cache while its lock
/// is held by [`Settings::read`].
pub struct SettingsRead<'a>(MutexGuard<'a, CachedSettings>);

impl SettingsRead<'_> {
    /// Whether `key` is stored, valid or not.
    pub fn is_set(&self, key: Key) -> bool {
        self.0.values.contains_key(key.as_str())
    }

    /// The stored `selectedModel` id, or the recommended model for the
    /// default language when unset.
    pub fn selected_model(&self, catalog: &Catalog, os_language: Option<&str>) -> String {
        if let Some(id) = self.string(Key::SelectedModel) {
            return id;
        }
        default_model(catalog, default_language(os_language))
            .as_str()
            .to_owned()
    }

    /// The selected language.
    pub fn selected_language(&self, os_language: Option<&str>) -> LanguageSetting {
        let Some(code) = self.string(Key::SelectedLanguage) else {
            return default_language(os_language);
        };
        match resolve_stored_language(&code) {
            StoredLanguage::Valid(language) => language,
            StoredLanguage::Invalid { .. } => {
                tracing::warn!(key = %Key::SelectedLanguage, "unrecognized language code; reading as auto");
                LanguageSetting::Auto
            }
        }
    }

    /// The comma-separated `recentLanguages` value.
    pub fn recent_languages(&self) -> String {
        self.string(Key::RecentLanguages).unwrap_or_default()
    }

    /// The input device UID; empty means the system default.
    pub fn input_device_uid(&self) -> String {
        self.string(Key::InputDeviceUid).unwrap_or_default()
    }

    /// Where transcripts go.
    pub fn output_mode(&self) -> OutputMode {
        self.0.preferences.output()
    }

    /// The dictation shortcut.
    pub fn hotkey(&self, default: &Shortcut) -> Shortcut {
        let Some(raw) = self.raw(Key::Hotkey) else {
            return default.clone();
        };
        Shortcut::from_setting(&raw).unwrap_or_else(|error| {
            tracing::warn!(key = %Key::Hotkey, %error, "invalid setting; using the default");
            default.clone()
        })
    }

    /// How the hotkey starts and stops recording.
    pub fn activation_mode(&self) -> ActivationMode {
        self.0.preferences.activation()
    }

    /// "Pause media while recording".
    pub fn pause_media_during_recording(&self) -> bool {
        self.0.preferences.pause
    }

    /// Whether Linux pastes with Ctrl+Shift+V.
    pub fn terminal_paste_shortcut(&self) -> bool {
        self.0.preferences.terminal
    }

    /// Start/stop cues.
    pub fn sound_feedback_enabled(&self) -> bool {
        self.0.preferences.sounds
    }

    /// Whether the main window was open when Onda last ran.
    pub fn main_window_open(&self) -> bool {
        self.0.preferences.main_window_open
    }

    /// Whether history is saved.
    pub fn history_enabled(&self) -> bool {
        self.0.preferences.save
    }

    /// Whether history keeps audio recordings.
    pub fn history_keeps_audio(&self) -> bool {
        self.0.preferences.audio
    }

    /// How long history is kept.
    pub fn history_retention(&self) -> HistoryRetention {
        self.0.preferences.retention()
    }

    /// Instant-replacement rules.
    pub fn replacement_rules(&self) -> Vec<ReplacementRule> {
        let raw = self.raw(Key::ReplacementEntries);
        let decoded = decode_rules(raw.as_ref());
        if let Some(error) = decoded.error {
            tracing::error!(
                key = %Key::ReplacementEntries,
                category = ?error.classify(),
                "corrupt replacement rules; reading the rows that decode"
            );
        }
        decoded.rules
    }

    /// "Post-process transcripts".
    pub fn post_processing_enabled(&self) -> bool {
        self.0.preferences.cleanup
    }

    /// Configured cleanup provider, if readable.
    pub fn cleanup_provider(&self) -> Option<CleanupProvider> {
        self.0.preferences.provider()
    }

    /// The resolved cleanup model for `provider`.
    pub fn cleanup_model(&self, provider: CleanupProvider) -> CleanupModel {
        let stored = model_key(provider).and_then(|key| self.string(key));
        provider.resolve_model(stored.as_deref())
    }

    /// The cleanup prompt in use.
    pub fn cleanup_prompt(&self) -> CleanupPrompt {
        let Some(text) = self.string(Key::CleanupPrompt) else {
            return CleanupPrompt::default();
        };
        CleanupPrompt::from_text(&text).unwrap_or_else(|_blank| {
            tracing::warn!(key = %Key::CleanupPrompt, "blank prompt; using the default");
            CleanupPrompt::default()
        })
    }

    /// `onboardingCompleted`.
    pub fn onboarding_completed(&self) -> bool {
        self.0.preferences.completed
    }

    /// `didShowFirstRunSetup`.
    pub fn did_show_first_run_setup(&self) -> bool {
        self.0.preferences.shown
    }

    /// Whether first-run onboarding is pending.
    pub fn first_run_pending(&self) -> bool {
        self.0.preferences.pending
    }

    /// The `old->new` key of the last model-migration notice shown.
    pub fn last_model_migration_notice_key(&self) -> String {
        self.string(Key::LastModelMigrationNoticeKey)
            .unwrap_or_default()
    }

    /// The `old->new` key of the declined model-migration notice.
    pub fn declined_model_migration_notice_key(&self) -> String {
        self.string(Key::DeclinedModelMigrationNoticeKey)
            .unwrap_or_default()
    }

    fn raw(&self, key: Key) -> Option<Value> {
        self.0.values.get(key.as_str()).cloned()
    }

    fn string(&self, key: Key) -> Option<String> {
        match self.raw(key)? {
            Value::String(value) => Some(value),
            other => {
                wrong_type(key, &other);
                None
            }
        }
    }
}

impl CachedSettings {
    fn from_read(stored: Option<Map<String, Value>>) -> Self {
        let readable = stored.is_some();
        let values = stored.unwrap_or_default();
        let preferences = Self::resolve(&values, readable);
        Self {
            values,
            preferences,
        }
    }

    fn resolve(values: &Map<String, Value>, readable: bool) -> Preferences {
        // Never send replacement rules, prompt text, or unknown keys to the
        // scalar decoder. Bound its input even for a corrupt settings file.
        let mut scalars = Map::new();
        for key in [
            Key::PauseMediaDuringRecording,
            Key::TerminalPasteShortcut,
            Key::SoundFeedbackEnabled,
            Key::MainWindowOpen,
            Key::HistoryEnabled,
            Key::HistoryKeepsAudio,
            Key::PostProcessingEnabled,
            Key::OnboardingCompleted,
            Key::DidShowFirstRunSetup,
            Key::OutputMode,
            Key::HotkeyActivationMode,
            Key::HistoryRetention,
            Key::CleanupProvider,
        ] {
            if let Some(value) = values.get(key.as_str()) {
                let scalar = match value {
                    Value::Bool(_) => value.clone(),
                    Value::String(text) if text.len() <= 64 => value.clone(),
                    _ => Value::Null,
                };
                scalars.insert(key.to_string(), scalar);
            }
        }
        let bytes = serde_json::to_vec(&scalars).expect("scalar settings encode as JSON");
        Preferences::resolve(&bytes, readable)
    }

    fn invalidate(&mut self) {
        self.preferences = Self::resolve(&self.values, false);
    }
}

impl fmt::Debug for Settings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Settings")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

/// A setter could not save `settings.json`. The stored values are
/// unchanged.
#[derive(Debug)]
pub enum SettingsError {
    /// Locking, reading, creating, writing, syncing, or renaming the file
    /// failed. An unreadable file is never replaced.
    Io(io::Error),
    /// A value could not be encoded as JSON.
    Encode(serde_json::Error),
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "couldn't write settings: {error}"),
            Self::Encode(error) => write!(f, "couldn't encode settings: {error}"),
        }
    }
}

impl std::error::Error for SettingsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Encode(error) => Some(error),
        }
    }
}

impl From<io::Error> for SettingsError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl Settings {
    /// Opens the store at `path` (normally `<data>/settings.json`).
    ///
    /// Never fails. A missing file is empty settings. A corrupt or unreadable
    /// file is logged and disables history saving and age pruning. The next
    /// setter copies a corrupt file to `settings.json.corrupt-<random>` before
    /// replacing it, and fails rather than replace a file it cannot read.
    /// The parent directory is created on first write.
    pub fn open(path: impl Into<PathBuf>) -> Settings {
        let path = path.into();
        let values = CachedSettings::from_read(reload(&path).ok().flatten());
        Settings {
            path,
            values: Mutex::new(values),
            observer: None,
        }
    }

    /// Opens a fresh snapshot of the file without refreshing this instance
    /// or copying its change observer.
    pub fn reopen(&self) -> Self {
        Self::open(&self.path)
    }

    /// Calls `observer` with each key whose stored value a setter, reset, or
    /// [`Settings::canonicalize`] changed, after the file is saved. Setting
    /// a key to the value the file already has saves nothing and reports
    /// nothing; keys other writers changed are not reported. The observer
    /// runs on the caller's thread without the store or file locked, so it
    /// may read and write settings.
    pub fn on_change(mut self, observer: impl Fn(Key) + Send + Sync + 'static) -> Settings {
        self.observer = Some(Box::new(observer));
        self
    }

    /// Calls `reader` once with the settings mutex held, so multi-key reads
    /// observe one consistent snapshot.
    pub fn read<T>(&self, reader: impl FnOnce(&SettingsRead<'_>) -> T) -> T {
        reader(&SettingsRead(self.lock()))
    }

    /// Whether `key` is stored, valid or not.
    pub fn is_set(&self, key: Key) -> bool {
        self.read(|s| s.is_set(key))
    }

    /// Removes `key`, so it reads as its default again.
    pub fn remove(&self, key: Key) -> Result<(), SettingsError> {
        self.apply(|| vec![(key, None)]).map(drop)
    }

    /// Rewrites stale enum-like values to their canonical form at launch
    /// (SET-3): `outputMode`, `hotkeyActivationMode`, `historyRetention`,
    /// `openRouterModel`, `fireworksModel`, and `deepseekModel` (replaced slugs
    /// map to their successor, blank ones to the default; CLN-21). Unset keys
    /// stay unset. Idempotent: returns the keys it rewrote, empty once
    /// everything is canonical.
    pub fn canonicalize(&self) -> Result<Vec<Key>, SettingsError> {
        self.apply(|| {
            self.read(|s| {
                let openrouter = s.cleanup_model(CleanupProvider::OpenRouter);
                let fireworks = s.cleanup_model(CleanupProvider::Fireworks);
                let deepseek = s.cleanup_model(CleanupProvider::DeepSeek);
                let canonical = [
                    (Key::OutputMode, s.output_mode().as_setting()),
                    (Key::HotkeyActivationMode, s.activation_mode().as_setting()),
                    (Key::HistoryRetention, s.history_retention().as_setting()),
                    (Key::OpenRouterModel, openrouter.slug.as_ref()),
                    (Key::FireworksModel, fireworks.slug.as_ref()),
                    (Key::DeepSeekModel, deepseek.slug.as_ref()),
                ];
                canonical
                    .into_iter()
                    .filter(|(key, value)| s.raw(*key).is_some_and(|raw| raw != *value))
                    .map(|(key, value)| (key, Some(Value::from(value))))
                    .collect()
            })
        })
    }

    /// The stored `selectedModel` id, or the recommended model for the
    /// default language when unset (LANG-6, SET-2a).
    ///
    /// A stored id is returned as-is even when unknown or removed; pass it to
    /// `onda_domain::migration::resolve_selection` (DL-12, ASR-4).
    /// `catalog` says whether a system engine exists; `os_language` is the
    /// OS locale's ISO language code (e.g. `pt` for `pt-BR`).
    pub fn selected_model(&self, catalog: &Catalog, os_language: Option<&str>) -> String {
        self.read(|s| s.selected_model(catalog, os_language))
    }

    /// Stores `selectedModel`.
    pub fn set_selected_model(&self, model: ModelId) -> Result<(), SettingsError> {
        self.put(Key::SelectedModel, Value::from(model.as_str()))
    }

    /// The selected language. Unset follows `os_language` live (LANG-2,
    /// SET-2a). A stored code that is not offered reads as `auto` (LANG-3);
    /// call [`Settings::reset_invalid_language`] to store that and get the
    /// warning.
    pub fn selected_language(&self, os_language: Option<&str>) -> LanguageSetting {
        self.read(|s| s.selected_language(os_language))
    }

    /// Stores `selectedLanguage`, ending the live OS-locale default.
    pub fn set_selected_language(&self, language: LanguageSetting) -> Result<(), SettingsError> {
        self.put(Key::SelectedLanguage, Value::from(language.code()))
    }

    /// LANG-3: if the stored language code is neither `auto` nor offered,
    /// stores `auto` and returns the "Invalid Language Setting" warning for
    /// the caller to post. `None` when nothing needed resetting.
    pub fn reset_invalid_language(&self) -> Result<Option<UserMessage>, SettingsError> {
        let mut invalid = None;
        self.apply(|| {
            let stored = self.read(|s| s.string(Key::SelectedLanguage));
            let Some(StoredLanguage::Invalid { code }) =
                stored.as_deref().map(resolve_stored_language)
            else {
                return Vec::new();
            };
            invalid = Some(code);
            let auto = Value::from(LanguageSetting::Auto.code());
            vec![(Key::SelectedLanguage, Some(auto))]
        })?;
        let Some(code) = invalid else {
            return Ok(None);
        };
        tracing::warn!(key = %Key::SelectedLanguage, "reset an unrecognized language code to auto");
        Ok(Some(UserMessage::InvalidLanguageSetting { code }))
    }

    /// The comma-separated `recentLanguages` value (LANG-8); decode it with
    /// `onda_domain::language_menu::recent_languages`.
    pub fn recent_languages(&self) -> String {
        self.read(|s| s.recent_languages())
    }

    /// Stores `recentLanguages`, most recent first.
    pub fn set_recent_languages(&self, languages: &[LanguageSetting]) -> Result<(), SettingsError> {
        self.put(Key::RecentLanguages, Value::from(encode_recent(languages)))
    }

    /// The input device UID; empty means the system default (AUD-2).
    pub fn input_device_uid(&self) -> String {
        self.read(|s| s.input_device_uid())
    }

    /// Stores `inputDeviceUID`; pass `""` for the system default.
    pub fn set_input_device_uid(&self, uid: &str) -> Result<(), SettingsError> {
        self.put(Key::InputDeviceUid, Value::from(uid))
    }

    /// Where transcripts go. Default `type`.
    pub fn output_mode(&self) -> OutputMode {
        self.read(|s| s.output_mode())
    }

    /// Stores `outputMode`.
    pub fn set_output_mode(&self, mode: OutputMode) -> Result<(), SettingsError> {
        self.put_enum(mode)
    }

    /// The dictation shortcut. `default` is the platform's (HOT-2); a
    /// stored value that does not parse or fails HOT-4 reads as it too
    /// (HOT-5).
    pub fn hotkey(&self, default: &Shortcut) -> Shortcut {
        self.read(|s| s.hotkey(default))
    }

    /// Stores `hotkey` as `{key, modifiers[]}`.
    pub fn set_hotkey(&self, shortcut: &Shortcut) -> Result<(), SettingsError> {
        let value = serde_json::to_value(shortcut).map_err(SettingsError::Encode)?;
        self.put(Key::Hotkey, value)
    }

    /// How the hotkey starts and stops recording. Default `hold`.
    pub fn activation_mode(&self) -> ActivationMode {
        self.read(|s| s.activation_mode())
    }

    /// Stores `hotkeyActivationMode`.
    pub fn set_activation_mode(&self, mode: ActivationMode) -> Result<(), SettingsError> {
        self.put_enum(mode)
    }

    /// "Pause media while recording". Default false.
    pub fn pause_media_during_recording(&self) -> bool {
        self.read(|s| s.pause_media_during_recording())
    }

    /// Stores `pauseMediaDuringRecording`.
    pub fn set_pause_media_during_recording(&self, enabled: bool) -> Result<(), SettingsError> {
        self.put(Key::PauseMediaDuringRecording, Value::from(enabled))
    }

    /// Whether Linux pastes with Ctrl+Shift+V instead of Ctrl+V, as
    /// terminals expect. Default false.
    pub fn terminal_paste_shortcut(&self) -> bool {
        self.read(|s| s.terminal_paste_shortcut())
    }

    /// Stores `terminalPasteShortcut`.
    pub fn set_terminal_paste_shortcut(&self, enabled: bool) -> Result<(), SettingsError> {
        self.put(Key::TerminalPasteShortcut, Value::from(enabled))
    }

    /// Start/stop cues. Default true.
    pub fn sound_feedback_enabled(&self) -> bool {
        self.read(|s| s.sound_feedback_enabled())
    }

    /// Stores `soundFeedbackEnabled`.
    pub fn set_sound_feedback_enabled(&self, enabled: bool) -> Result<(), SettingsError> {
        self.put(Key::SoundFeedbackEnabled, Value::from(enabled))
    }

    /// Whether the main window was open when Onda last ran. Default true.
    pub fn main_window_open(&self) -> bool {
        self.read(|s| s.main_window_open())
    }

    /// Stores `mainWindowOpen`.
    pub fn set_main_window_open(&self, open: bool) -> Result<(), SettingsError> {
        self.put(Key::MainWindowOpen, Value::from(open))
    }

    /// Whether history is saved. An unset key in valid settings defaults to
    /// true. An invalid value or unreadable settings disables saving history.
    pub fn history_enabled(&self) -> bool {
        self.read(|s| s.history_enabled())
    }

    /// Stores `historyEnabled`.
    pub fn set_history_enabled(&self, enabled: bool) -> Result<(), SettingsError> {
        self.put(Key::HistoryEnabled, Value::from(enabled))
    }

    /// Whether history keeps recordings. Default false.
    pub fn history_keeps_audio(&self) -> bool {
        self.read(|s| s.history_keeps_audio())
    }

    /// Stores `historyKeepsAudio`.
    pub fn set_history_keeps_audio(&self, enabled: bool) -> Result<(), SettingsError> {
        self.put(Key::HistoryKeepsAudio, Value::from(enabled))
    }

    /// How long history is kept. Default `month`. A stored value this build
    /// does not recognize reads as `forever`: it may come from a newer build,
    /// and a guessed shorter limit would delete history.
    pub fn history_retention(&self) -> HistoryRetention {
        self.read(|s| s.history_retention())
    }

    /// Stores `historyRetention`.
    pub fn set_history_retention(&self, retention: HistoryRetention) -> Result<(), SettingsError> {
        self.put_enum(retention)
    }

    /// Instant-replacement rules. Corrupt rows are logged and left out; a
    /// value that is not a list reads as empty. The stored value stays as
    /// it is until [`Settings::set_replacement_rules`] replaces it (REP-7).
    pub fn replacement_rules(&self) -> Vec<ReplacementRule> {
        self.read(|s| s.replacement_rules())
    }

    /// Stores `replacementEntries` exactly as given; filter with
    /// `onda_domain::replacements::rules_to_persist` first (REP-12).
    pub fn set_replacement_rules(&self, rules: &[ReplacementRule]) -> Result<(), SettingsError> {
        let value = serde_json::to_value(rules).map_err(SettingsError::Encode)?;
        self.put(Key::ReplacementEntries, value)
    }

    /// "Post-process transcripts". Default false.
    pub fn post_processing_enabled(&self) -> bool {
        self.read(|s| s.post_processing_enabled())
    }

    /// Stores `postProcessingEnabled`. On a fresh install with no saved
    /// provider or post-processing preference yet, pins `cleanupProvider` to
    /// `local` so the first write of either value keeps the default Local
    /// provider.
    pub fn set_post_processing_enabled(&self, enabled: bool) -> Result<(), SettingsError> {
        self.apply(|| {
            let mut updates = Vec::new();
            let fresh = self.read(|s| {
                s.raw(Key::CleanupProvider).is_none() && s.raw(Key::PostProcessingEnabled).is_none()
            });
            if fresh {
                updates.push((
                    Key::CleanupProvider,
                    Some(Value::from(CleanupProvider::Local.id())),
                ));
            }
            updates.push((Key::PostProcessingEnabled, Some(Value::from(enabled))));
            updates
        })
        .map(drop)
    }

    /// An unset provider uses the default. An unreadable selection authorizes no provider.
    pub fn cleanup_provider(&self) -> Option<CleanupProvider> {
        self.read(|s| s.cleanup_provider())
    }

    /// Runs `handoff` under a shared file lock if the on-disk settings still
    /// enable cleanup for `provider`. Returns `None` if the lock is busy,
    /// settings are unreadable, or the provider is not enabled.
    /// Run this off the async executor. The handoff must not wait or do I/O.
    pub fn with_cleanup_admission<T>(
        &self,
        provider: CleanupProvider,
        handoff: impl FnOnce() -> T,
    ) -> Option<T> {
        let file = match open_lock_file(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
            Err(error) => {
                tracing::warn!(%error, "could not open settings lock for cleanup");
                return None;
            }
        };
        match file.try_lock_shared() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return None,
            Err(TryLockError::Error(error)) => {
                tracing::warn!(%error, "could not lock settings for cleanup");
                return None;
            }
        }
        let stored = Self::open(&self.path);
        (stored.post_processing_enabled() && stored.cleanup_provider() == Some(provider))
            .then(handoff)
    }

    /// Stores `cleanupProvider`.
    pub fn set_cleanup_provider(&self, provider: CleanupProvider) -> Result<(), SettingsError> {
        self.put(Key::CleanupProvider, Value::from(provider.id()))
    }

    /// The model `provider` actually uses (CLN-21): replaced slugs map to
    /// their successor, blank or corrupt values to the default, and any
    /// other slug is kept.
    pub fn cleanup_model(&self, provider: CleanupProvider) -> CleanupModel {
        self.read(|s| s.cleanup_model(provider))
    }

    /// Stores `provider`'s model slug; a provider with one fixed model
    /// stores nothing.
    pub fn set_cleanup_model(
        &self,
        provider: CleanupProvider,
        model: &CleanupModel,
    ) -> Result<(), SettingsError> {
        let Some(key) = model_key(provider) else {
            return Ok(());
        };
        self.put(key, Value::from(model.slug.as_ref()))
    }

    /// Selects the provider and model together so a failed write activates neither.
    pub fn select_cleanup_model(
        &self,
        provider: CleanupProvider,
        model: &CleanupModel,
    ) -> Result<(), SettingsError> {
        self.apply(|| {
            let mut changes = vec![(Key::CleanupProvider, Some(Value::from(provider.id())))];
            if let Some(key) = model_key(provider) {
                changes.push((key, Some(Value::from(model.slug.as_ref()))));
            }
            changes
        })
        .map(drop)
    }

    /// The cleanup prompt in use, for every provider and model: the stored
    /// `cleanupPrompt`, or Onda's default when it is unset, blank, or
    /// corrupt.
    pub fn cleanup_prompt(&self) -> CleanupPrompt {
        self.read(|s| s.cleanup_prompt())
    }

    /// Stores a custom prompt as `cleanupPrompt`. The default removes the
    /// key, so a later version's default is adopted.
    pub fn set_cleanup_prompt(&self, prompt: &CleanupPrompt) -> Result<(), SettingsError> {
        let value = prompt.custom().map(Value::from);
        self.apply(|| vec![(Key::CleanupPrompt, value)]).map(drop)
    }

    /// `onboardingCompleted`. Default false.
    pub fn onboarding_completed(&self) -> bool {
        self.read(|s| s.onboarding_completed())
    }

    /// `didShowFirstRunSetup`. Default false.
    pub fn did_show_first_run_setup(&self) -> bool {
        self.read(|s| s.did_show_first_run_setup())
    }

    /// First-run onboarding is pending while both onboarding flags are false
    /// (SET-4). This, not `onboardingCompleted` alone, drives automatic
    /// onboarding, "Finish Setup to Dictate", and the launch-time load skip.
    pub fn first_run_pending(&self) -> bool {
        self.read(|s| s.first_run_pending())
    }

    /// Finishing onboarding sets both flags in one write (SET-4).
    pub fn complete_onboarding(&self) -> Result<(), SettingsError> {
        self.apply(|| {
            vec![
                (Key::OnboardingCompleted, Some(Value::Bool(true))),
                (Key::DidShowFirstRunSetup, Some(Value::Bool(true))),
            ]
        })
        .map(drop)
    }

    /// Stores both onboarding flags in one write, e.g. the outcome of closing
    /// onboarding early (ONB-11).
    pub fn set_onboarding_flags(
        &self,
        onboarding_completed: bool,
        did_show_first_run_setup: bool,
    ) -> Result<(), SettingsError> {
        self.apply(|| {
            vec![
                (
                    Key::OnboardingCompleted,
                    Some(Value::Bool(onboarding_completed)),
                ),
                (
                    Key::DidShowFirstRunSetup,
                    Some(Value::Bool(did_show_first_run_setup)),
                ),
            ]
        })
        .map(drop)
    }

    /// "Run Setup Again" clears only `onboardingCompleted` (SET-4), so first
    /// run is not pending again.
    pub fn rerun_setup(&self) -> Result<(), SettingsError> {
        self.put(Key::OnboardingCompleted, Value::Bool(false))
    }

    /// The `old->new` key of the last model-migration notice shown (DL-14).
    pub fn last_model_migration_notice_key(&self) -> String {
        self.read(|s| s.last_model_migration_notice_key())
    }

    /// Stores `lastModelMigrationNoticeKey`.
    pub fn set_last_model_migration_notice_key(&self, key: &str) -> Result<(), SettingsError> {
        self.put(Key::LastModelMigrationNoticeKey, Value::from(key))
    }

    /// The `old->new` key of the declined model-migration notice, or empty
    /// when not declined (DL-14).
    pub fn declined_model_migration_notice_key(&self) -> String {
        self.read(|s| s.declined_model_migration_notice_key())
    }

    /// Stores `declinedModelMigrationNoticeKey`; pass `""` to end the
    /// declined state.
    pub fn set_declined_model_migration_notice_key(&self, key: &str) -> Result<(), SettingsError> {
        self.put(Key::DeclinedModelMigrationNoticeKey, Value::from(key))
    }

    fn lock(&self) -> MutexGuard<'_, CachedSettings> {
        self.values.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn put(&self, key: Key, value: Value) -> Result<(), SettingsError> {
        self.apply(|| vec![(key, Some(value))]).map(drop)
    }

    fn put_enum<E: SettingEnum>(&self, value: E) -> Result<(), SettingsError> {
        self.put(E::KEY, Value::from(value.as_setting()))
    }

    // Under the file lock: reread the file into the cache, ask `changes` for
    // this write's keys (it may call getters, which now see the file), and
    // save only if one differs from the file. `None` removes the key. Returns
    // the changed keys, which are reported after both locks are released.
    fn apply(
        &self,
        changes: impl FnOnce() -> Vec<(Key, Option<Value>)>,
    ) -> Result<Vec<Key>, SettingsError> {
        let changed = {
            let _file_lock = lock_file(&self.path)?;
            let stored = reload(&self.path).inspect_err(|_| self.lock().invalidate())?;
            let corrupt = stored.is_none();
            *self.lock() = CachedSettings::from_read(stored.clone());
            let mut next = stored.unwrap_or_default();
            let mut changed = Vec::new();
            for (key, value) in changes() {
                if next.get(key.as_str()) == value.as_ref() {
                    continue;
                }
                match value {
                    Some(value) => next.insert(key.as_str().to_owned(), value),
                    None => next.remove(key.as_str()),
                };
                changed.push(key);
            }
            if changed.is_empty() {
                return Ok(changed);
            }
            if corrupt {
                for (key, fallback) in [
                    (Key::HistoryEnabled, Value::Bool(false)),
                    (
                        Key::HistoryRetention,
                        Value::from(HistoryRetention::Forever.as_setting()),
                    ),
                    (Key::CleanupProvider, Value::Null),
                ] {
                    if let serde_json::map::Entry::Vacant(entry) = next.entry(key.as_str()) {
                        entry.insert(fallback);
                        changed.push(key);
                    }
                }
            }
            if let Err(error) = save(&self.path, &next, corrupt) {
                let keys: Vec<&str> = changed.iter().map(|key| key.as_str()).collect();
                tracing::error!(path = %self.path.display(), ?keys, %error, "couldn't save settings");
                return Err(error);
            }
            *self.lock() = CachedSettings::from_read(Some(next));
            changed
        };
        if let Some(observer) = &self.observer {
            changed.iter().copied().for_each(observer);
        }
        Ok(changed)
    }
}

fn model_key(provider: CleanupProvider) -> Option<Key> {
    match provider {
        CleanupProvider::Local | CleanupProvider::AppleIntelligence => None,
        CleanupProvider::OpenRouter => Some(Key::OpenRouterModel),
        CleanupProvider::Fireworks => Some(Key::FireworksModel),
        CleanupProvider::DeepSeek => Some(Key::DeepSeekModel),
    }
}

fn wrong_type(key: Key, value: &Value) {
    let found = match value {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    };
    tracing::warn!(%key, found, "setting has the wrong type; using the default");
}

// the file's settings for a write: `None` when it is corrupt, an error when
// it cannot be read, since replacing it would lose settings we never saw
fn reload(path: &Path) -> Result<Option<Map<String, Value>>, SettingsError> {
    match read(path) {
        Ok(Ok(values)) => Ok(Some(values)),
        Ok(Err(problem)) => {
            tracing::error!(path = %path.display(), problem, "corrupt settings; ignoring their contents");
            Ok(None)
        }
        Err(error) => {
            tracing::error!(path = %path.display(), %error, "couldn't read settings");
            Err(SettingsError::Io(error))
        }
    }
}

// the outer error is I/O; the inner one says why the contents are corrupt
fn read(path: &Path) -> io::Result<Result<Map<String, Value>, &'static str>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Ok(Map::new())),
        Err(error) => return Err(error),
    };
    Ok(match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(values)) => Ok(values),
        Ok(_) => Err("not a JSON object"),
        Err(_) => Err("not valid JSON"),
    })
}

fn lock_file(path: &Path) -> Result<File, SettingsError> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let file = open_lock_file(path)?;
    file.lock()?;
    Ok(file)
}

// the lock file is never removed, so writers and cleanup lock the same inode
fn open_lock_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
        .mode(0o600)
        .open(sibling(path, ".lock"))
}

// replaces the file through a uniquely named sibling temp file, first copying
// corrupt contents to a unique backup without moving the original
fn save(path: &Path, values: &Map<String, Value>, corrupt: bool) -> Result<(), SettingsError> {
    let bytes = serde_json::to_vec_pretty(values).map_err(SettingsError::Encode)?;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let prefix = sibling(path, ".");
    let mut tmp = tempfile::Builder::new()
        .prefix(prefix.file_name().unwrap_or_default())
        .suffix(".tmp")
        .tempfile_in(parent)?;
    tmp.write_all(&bytes)?;
    tmp.as_file().sync_all()?;
    if corrupt {
        let backup_prefix = sibling(path, ".corrupt-");
        let mut backup = tempfile::Builder::new()
            .prefix(backup_prefix.file_name().unwrap_or_default())
            .tempfile_in(parent)?;
        let mut original = File::open(path)?;
        io::copy(&mut original, &mut backup)?;
        backup.as_file().sync_all()?;
        let (_, backup_path) = backup.keep().map_err(|error| error.error)?;
        tracing::warn!(path = %backup_path.display(), "preserved corrupt settings");
    }
    tmp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

/// Canonical stored string forms of the domain enums (shared with CLI/tools).
pub trait SettingEnum: Copy + Default + PartialEq + 'static {
    /// The `settings.json` key storing this enum.
    const KEY: Key;

    /// `(setting_string, variant)` pairs in canonical order.
    const VARIANTS: &'static [(&'static str, Self)];

    /// Returns the stored string form of `self`.
    fn as_setting(self) -> &'static str {
        Self::VARIANTS
            .iter()
            .find(|(_, variant)| *variant == self)
            .map_or("", |(name, _)| *name)
    }

    /// Parses the stored string form, or `None` if unrecognized.
    fn from_setting(value: &str) -> Option<Self> {
        Self::VARIANTS
            .iter()
            .find(|(name, _)| *name == value)
            .map(|(_, variant)| *variant)
    }
}

impl SettingEnum for OutputMode {
    const KEY: Key = Key::OutputMode;
    const VARIANTS: &'static [(&'static str, Self)] = &[
        ("type", OutputMode::Type),
        ("clipboard", OutputMode::Clipboard),
    ];
}

impl SettingEnum for ActivationMode {
    const KEY: Key = Key::HotkeyActivationMode;
    const VARIANTS: &'static [(&'static str, Self)] = &[
        ("hold", ActivationMode::Hold),
        ("toggle", ActivationMode::Toggle),
        ("automatic", ActivationMode::Automatic),
    ];
}

impl SettingEnum for HistoryRetention {
    const KEY: Key = Key::HistoryRetention;
    const VARIANTS: &'static [(&'static str, Self)] = &[
        ("week", HistoryRetention::Week),
        ("month", HistoryRetention::Month),
        ("forever", HistoryRetention::Forever),
    ];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enum_forms_round_trip() {
        for mode in [OutputMode::Type, OutputMode::Clipboard] {
            assert_eq!(OutputMode::from_setting(mode.as_setting()), Some(mode));
        }
        for mode in [
            ActivationMode::Hold,
            ActivationMode::Toggle,
            ActivationMode::Automatic,
        ] {
            assert_eq!(ActivationMode::from_setting(mode.as_setting()), Some(mode));
        }
        for retention in [
            HistoryRetention::Week,
            HistoryRetention::Month,
            HistoryRetention::Forever,
        ] {
            assert_eq!(
                HistoryRetention::from_setting(retention.as_setting()),
                Some(retention)
            );
        }
    }

    #[test]
    fn sibling_shares_the_folder() {
        let got = sibling(Path::new("/greendale/Onda/settings.json"), ".lock");
        assert_eq!(got, PathBuf::from("/greendale/Onda/settings.json.lock"));
    }
}
