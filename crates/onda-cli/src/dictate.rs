//! `dictate`: the whole session engine against a real microphone and the
//! real Parakeet engine (M4).
//!
//! The terminal stands in for the shell. Delivered text prints to stdout;
//! overlay, tray, and cue changes print to stderr. The hotkey is simulated:
//!
//! - `--hold-ms N` presses the hotkey, holds it N ms, releases it, and exits
//!   when the session ends. Works in every activation mode.
//! - Otherwise Enter drives the hotkey: in toggle and automatic modes each
//!   Enter is a quick tap (start, then stop); in hold mode the first Enter
//!   presses and the next one releases. `q` then Enter quits.
//!
//! Settings, history, and the OpenRouter client are the real ones, under
//! `--data-dir`. Flags like `--mode` are saved to that settings file. The
//! OpenRouter key comes from `ONDA_OPENROUTER_KEY` when set (kept in memory
//! only), else from the Keychain.

use std::future::{Future, pending};
use std::io::BufRead;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use onda_adapters::{
    CloudCleanup, DataPaths, DownloadListener, History, Keychain, Microphone, Models,
    SettingsAdapter, forward_audio_events, forward_download_events,
};
use onda_app::ports::{
    CopyOutcome, Cue, Delivery, FieldText, Files, HotkeySource, InsertOutcome, LoginItem, Notifier,
    Permissions, Power, PrivacyPane, SoundPlayer, Target, TextOutput, Updater,
};
use onda_app::seams::{ModelStore, SecretSource, SettingsSource};
use onda_app::views::UpdaterState;
use onda_app::{App, DictationPressState as PressState, Event, EventSink, HotkeyEvent, Ports};
use onda_asr_gguf::manifest;
use onda_audio::{AudioCapture, AudioDeviceEvents, DeviceSelection, PollingDeviceEvents};
use onda_cleanup::CleanupClient;
use onda_domain::cleanup::{ApiKey, CleanupProvider};
use onda_domain::hotkey::{GlobeKeyAction, ModifierSet, Shortcut};
use onda_domain::messages::{LoginItemRegistryStatus, NotificationAuthorization};
use onda_domain::models::{Catalog, ModelId};
use onda_domain::overlay::{OverlayContent, OverlayView};
use onda_domain::platform::Platform;
use onda_domain::privacy_naming::PrivacyNaming;
use onda_domain::types::{ActivationMode, MicrophonePermission};
use onda_history::{HistoryHooks, HistoryStore};
use onda_models::ModelManager;
use onda_settings::{KeychainSecretStore, SecretError, SecretStore, Settings};
use tokio::runtime::Runtime;
use tokio::time::{Instant as TokioInstant, sleep_until};

use crate::models::parse_model;

const KEY_VARIABLE: &str = "ONDA_OPENROUTER_KEY";
const READY_LABEL: &str = "Onda, ready to dictate";
const LOAD_TIMEOUT: Duration = Duration::from_secs(180);
const SESSION_TIMEOUT: Duration = Duration::from_secs(120);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);
const RUNTIME_SHUTDOWN: Duration = Duration::from_secs(1);

/// `dictate` options.
#[derive(clap::Args)]
pub struct Args {
    /// Input device id from `devices`, or "" for the system default (saved
    /// to settings).
    #[arg(long)]
    device: Option<String>,
    /// Select this model (saved to settings).
    #[arg(long, value_parser = parse_model)]
    model: Option<ModelId>,
    /// Activation mode: hold, toggle, or automatic (saved to settings).
    #[arg(long, value_parser = parse_mode)]
    mode: Option<ActivationMode>,
    /// Turn OpenRouter cleanup on or off (saved to settings).
    #[arg(long)]
    cleanup: Option<bool>,
    /// Mark first-run onboarding complete (saved to settings); until then
    /// the core loads no model (ASR-1).
    #[arg(long)]
    complete_onboarding: bool,
    /// Hold the simulated hotkey this long, then exit after one dictation.
    #[arg(long)]
    hold_ms: Option<u64>,
}

fn parse_mode(mode: &str) -> Result<ActivationMode, String> {
    ActivationMode::ALL
        .into_iter()
        .find(|m| m.display_name().eq_ignore_ascii_case(mode))
        .ok_or_else(|| format!("unknown mode {mode}; use hold, toggle, or automatic"))
}

pub fn run(args: &Args, paths: &DataPaths, models_dir: &Path) -> Result<()> {
    let started = Instant::now();
    let settings = Arc::new(Settings::open(paths.settings_file()));
    if let Err(error) = settings.canonicalize() {
        eprintln!("warning: could not canonicalize settings: {error}");
    }
    apply_overrides(args, &settings)?;
    let os_language = crate::os_language();
    let catalog = Catalog::new(None);
    // the terminal always reports Accessibility as trusted, so no copy
    // names the permission
    let platform = Platform::macos(PrivacyNaming::Accessibility);
    let settings_source = SettingsAdapter::new(
        settings.clone(),
        catalog.clone(),
        os_language,
        platform.default_shortcut,
    );
    let snapshot = settings_source.snapshot();
    if snapshot.first_run_pending {
        bail!(
            "first-run onboarding is pending in {}, so the core loads no model (ASR-1); \
             pass --complete-onboarding to mark it done",
            paths.root().display()
        );
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("onda-core")
        .enable_all()
        .build()?;
    let (manager, download_events) = ModelManager::new(models_dir, manifest)?;
    let download_listener: DownloadListener = Arc::new(|update| {
        eprintln!("download of {}: {:?}", update.model, update.kind);
    });
    forward_download_events(runtime.handle(), download_events, download_listener.clone());
    let models = Models::new(
        manager,
        catalog.clone(),
        Box::new(onda_asr_gguf::engine),
        runtime.handle().clone(),
        download_listener,
    );
    models.remove_obsolete();
    if !models.downloaded().contains(&snapshot.selected_model) {
        bail!(
            "{} is not installed in {}; run `onda-cli models download {}`",
            snapshot.selected_model,
            models_dir.display(),
            snapshot.selected_model
        );
    }

    let selection = DeviceSelection::from_setting(&settings.input_device_uid());
    let (capture, audio_events) = AudioCapture::new(selection)?;
    let mut device_events = PollingDeviceEvents::new(Duration::from_millis(500));
    device_events.subscribe(capture.device_change_sink());
    capture.prepare();
    let (tray_tx, trays) = mpsc::channel();
    let console = Arc::new(Console {
        started,
        last: Mutex::new(Shown::default()),
        trays: tray_tx,
    });
    let history = HistoryStore::new(paths.history_dir(), Logged(console.clone()));
    let terminal = Arc::new(Terminal {
        console: console.clone(),
    });
    let (local_manager, _local_downloads) = onda_models::ModelManager::<
        onda_cleanup_local::CleanupModelId,
    >::new(
        paths.models_dir(), onda_cleanup_local::manifest
    )?;
    let local_cleanup = Arc::new(onda_adapters::LocalCleanup::new(
        local_manager,
        runtime.handle().clone(),
        Arc::new(|_| {}),
    ));
    let ports = Ports {
        text_output: terminal.clone(),
        permissions: terminal.clone(),
        media: None,
        sounds: terminal.clone(),
        power: terminal.clone(),
        hotkeys: terminal.clone(),
        notifier: terminal.clone(),
        login_item: terminal.clone(),
        updater: terminal.clone(),
        files: terminal.clone(),
        audio: Arc::new(Microphone::new(capture)),
        models: Arc::new(models),
        catalog,
        history: Arc::new(History::new(Arc::new(history), settings.clone())),
        cleanup: Arc::new(CloudCleanup::with_local(
            CleanupClient::new()?,
            None,
            Some(local_cleanup),
            platform.computer_term,
        )),
        secrets: secrets(),
        settings: Arc::new(settings_source),
        platform,
        app_version: env!("CARGO_PKG_VERSION").to_owned(),
    };
    let mut app = App::start_on(runtime.handle(), ports, console.clone());
    forward_audio_events(audio_events, app.audio_signals());

    app.ui_ready();
    console.say(&format!(
        "data in {}; loading {}...",
        paths.root().display(),
        snapshot.selected_model
    ));
    let ready =
        wait_for_label(&trays, &console, READY_LABEL, LOAD_TIMEOUT).context("loading the model");
    drop(trays);
    let result = ready.and_then(|()| {
        let mode = snapshot.activation_mode;
        console.say(&format!("ready ({} mode)", mode.display_name()));
        match args.hold_ms {
            Some(hold_ms) => {
                console.say(&format!("holding the hotkey for {hold_ms} ms"));
                runtime.block_on(dictate_once(
                    &mut app,
                    Duration::from_millis(hold_ms),
                    SESSION_TIMEOUT,
                ))
            }
            None => interactive(&app, &console, mode),
        }
    });
    let stopped = shutdown(
        runtime,
        async move { app.shutdown_async().await },
        SHUTDOWN_TIMEOUT,
    );
    result.and_then(|()| stopped.context("shutting down dictation"))
}

fn apply_overrides(args: &Args, settings: &Settings) -> Result<()> {
    if let Some(model) = args.model {
        settings.set_selected_model(model)?;
    }
    if let Some(mode) = args.mode {
        settings.set_activation_mode(mode)?;
    }
    if let Some(cleanup) = args.cleanup {
        settings.set_post_processing_enabled(cleanup)?;
    }
    if args.complete_onboarding {
        settings.complete_onboarding()?;
    }
    if let Some(device) = &args.device {
        settings.set_input_device_uid(device)?;
    }
    Ok(())
}

struct EnvOpenRouterKey<S> {
    override_key: String,
    inner: S,
}

impl<S: SecretStore> SecretStore for EnvOpenRouterKey<S> {
    fn read(&self, provider: CleanupProvider) -> Result<Option<ApiKey>, SecretError> {
        if provider == CleanupProvider::OpenRouter
            && let Ok(key) = ApiKey::new(&self.override_key)
        {
            return Ok(Some(key));
        }
        self.inner.read(provider)
    }

    fn write(&self, provider: CleanupProvider, key: &ApiKey) -> Result<(), SecretError> {
        self.inner.write(provider, key)
    }

    fn delete(&self, provider: CleanupProvider) -> Result<(), SecretError> {
        self.inner.delete(provider)
    }
}

fn secrets() -> Arc<dyn SecretSource> {
    let keychain = KeychainSecretStore::new();
    let Some(override_key) = std::env::var(KEY_VARIABLE)
        .ok()
        .filter(|key| ApiKey::new(key).is_ok())
    else {
        return Arc::new(Keychain::new(keychain));
    };
    Arc::new(Keychain::new(EnvOpenRouterKey {
        override_key,
        inner: keychain,
    }))
}

/// History hooks for the terminal: no backup exclusion outside the app.
struct Logged(Arc<Console>);

impl HistoryHooks for Logged {
    fn history_changed(&self) {
        self.0.say("history saved");
    }

    fn exclude_from_backup(&self, directory: &Path) -> std::io::Result<()> {
        self.0
            .say(&format!("history folder ready: {}", directory.display()));
        Ok(())
    }
}

async fn dictate_once(app: &mut App, held_for: Duration, budget: Duration) -> Result<()> {
    let pressed = TokioInstant::now();
    let release_at = pressed
        .checked_add(held_for)
        .ok_or_else(|| anyhow::anyhow!("--hold-ms duration is too large"))?;
    let mut press = app.press_dictation_hotkey();
    let mut state = PressState::Pending;
    let mut release_requested = None;
    loop {
        let (deadline, error) = match state {
            PressState::Pending | PressState::Starting(_) => {
                (Some(pressed + budget), "timed out starting dictation")
            }
            // A release must also time out if the actor never acknowledges it.
            PressState::Recording => (
                release_requested.map(|at| at + budget),
                "timed out waiting for dictation to finish",
            ),
            PressState::Finishing(at) => (
                Some(release_requested.map_or(at, |requested| at.min(requested)) + budget),
                "timed out waiting for dictation to finish",
            ),
            PressState::Done(result) => return result.map_err(Into::into),
        };
        let can_release = release_requested.is_none()
            && matches!(
                state,
                PressState::Starting(ActivationMode::Hold | ActivationMode::Toggle)
                    | PressState::Recording
            );
        let wait_for_deadline = async {
            match deadline {
                Some(at) => sleep_until(at).await,
                None => pending().await,
            }
        };
        tokio::select! {
            biased;
            update = press.changed() => state = update?,
            () = wait_for_deadline => bail!("{error}"),
            () = sleep_until(release_at), if can_release => {
                release_requested = Some(TokioInstant::now());
                press.release();
            }
        }
    }
}

fn shutdown(
    runtime: Runtime,
    stop: impl Future<Output = ()> + Send + 'static,
    budget: Duration,
) -> Result<()> {
    let handle = runtime.handle().clone();
    let (done, wait) = mpsc::channel();
    // App shutdown can join a blocked event thread or wait for a blocked audio worker.
    runtime.spawn_blocking(move || {
        handle.block_on(stop);
        let _ = done.send(());
    });
    let stopped = wait.recv_timeout(budget);
    runtime.shutdown_timeout(RUNTIME_SHUTDOWN);
    stopped.context("dictation core did not stop")
}

fn interactive(app: &App, console: &Console, mode: ActivationMode) -> Result<()> {
    match mode {
        ActivationMode::Hold => {
            console.say("Enter presses the hotkey, Enter again releases it; q quits")
        }
        ActivationMode::Toggle | ActivationMode::Automatic => {
            console.say("Enter taps the hotkey (start, then stop); q quits");
        }
    }
    let mut held = false;
    for line in std::io::stdin().lock().lines() {
        if line?.trim() == "q" {
            return Ok(());
        }
        match mode {
            ActivationMode::Hold if held => {
                app.on_hotkey_event(HotkeyEvent::ComboUp);
                held = false;
            }
            ActivationMode::Hold => {
                app.on_hotkey_event(HotkeyEvent::ComboDown);
                held = true;
            }
            ActivationMode::Toggle | ActivationMode::Automatic => {
                app.on_hotkey_event(HotkeyEvent::ComboDown);
                app.on_hotkey_event(HotkeyEvent::ComboUp);
            }
        }
    }
    Ok(())
}

const PREPARING_LABEL: &str = "Onda, preparing speech model";
const UNAVAILABLE_LABEL: &str = "Onda, model unavailable";

fn wait_for_label(
    trays: &Receiver<String>,
    console: &Console,
    wanted: &str,
    timeout: Duration,
) -> Result<()> {
    let deadline = Instant::now() + timeout;
    let mut saw_preparing = false;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match trays.recv_timeout(left) {
            Ok(label) if label == wanted => return Ok(()),
            Ok(label) if label == PREPARING_LABEL => saw_preparing = true,
            Ok(label) if saw_preparing && label == UNAVAILABLE_LABEL => {
                let notice = console.last_overlay();
                if notice.is_empty() {
                    bail!("model failed to load");
                }
                bail!("model failed to load: {notice}");
            }
            Ok(_) => {}
            Err(_) => bail!("timed out"),
        }
    }
}

/// Prints events and feeds model startup status to the main thread.
struct Console {
    started: Instant,
    last: Mutex<Shown>,
    trays: Sender<String>,
}

#[derive(Default)]
struct Shown {
    overlay: String,
}

impl Console {
    fn say(&self, line: &str) {
        eprintln!("[{:7.3}s] {line}", self.started.elapsed().as_secs_f64());
    }

    fn last_overlay(&self) -> String {
        self.last
            .lock()
            .map(|shown| shown.overlay.clone())
            .unwrap_or_default()
    }
}

impl EventSink for Console {
    fn emit(&self, event: Event) {
        match event {
            Event::TrayChanged(tray) => {
                self.say(&format!("tray: {}", tray.accessibility_label));
                let _ = self.trays.send(tray.accessibility_label);
            }
            Event::OverlayChanged(view) => {
                let line = describe(&view);
                let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
                if line != last.overlay {
                    self.say(&line);
                    last.overlay = line;
                }
            }
            Event::HistoryChanged => self.say("history changed"),
            Event::OpenOnboarding => self.say("would open onboarding"),
            Event::OpenMainWindow(section) => self.say(&format!("would open {section:?}")),
            Event::ShowUpdateNotice(notice) => {
                self.say(&format!("would show the update notice: {}", notice.body));
            }
            // windows the terminal cannot show
            _ => {}
        }
    }
}

// one line per overlay state, ignoring level-only changes
fn describe(view: &OverlayView) -> String {
    if !view.visible {
        return "overlay: hidden".to_owned();
    }
    let clock = view
        .trailing
        .as_ref()
        .and_then(|t| t.clock.as_ref())
        .map_or(String::new(), |c| format!(" [{}]", c.text));
    match &view.content {
        OverlayContent::Notice(notice) => format!("notice: {} — {}", notice.title, notice.message),
        OverlayContent::Processing { label, preview } => match preview {
            Some(preview) => format!("overlay: {label} (last preview: {preview})"),
            None => format!("overlay: {label}"),
        },
        OverlayContent::SilentMicrophone { title, .. } => format!("overlay: {title}{clock}"),
        OverlayContent::Preview { text, .. } => format!("preview: {text}{clock}"),
        OverlayContent::Waveform { .. } => format!("overlay: recording{clock}"),
    }
}

/// The terminal as the shell's ports.
struct Terminal {
    console: Arc<Console>,
}

impl TextOutput for Terminal {
    fn focused_target(&self) -> Option<Target> {
        Some(Target {
            process_id: std::process::id(),
            name: Some("Terminal".to_owned()),
            app_id: None,
        })
    }

    fn field_text(&self, _: Option<&Target>) -> Option<FieldText> {
        None
    }

    fn insert(&self, text: &str, _: Option<&Target>, delivery: &Delivery) -> InsertOutcome {
        if !delivery.commit() {
            return InsertOutcome::Cancelled;
        }
        self.console.say("delivered (stdout)");
        println!("{text}");
        InsertOutcome::Inserted
    }

    fn copy(&self, text: &str, delivery: &Delivery) -> CopyOutcome {
        if !delivery.commit() {
            return CopyOutcome::Cancelled;
        }
        println!("{text}");
        CopyOutcome::Copied
    }
}

impl Permissions for Terminal {
    fn microphone(&self) -> MicrophonePermission {
        // the OS prompts on first capture; the terminal app owns the grant
        MicrophonePermission::Granted
    }

    fn request_microphone(&self) -> bool {
        true
    }

    fn accessibility_trusted(&self) -> bool {
        true
    }

    fn open_settings(&self, pane: PrivacyPane) {
        self.console.say(&format!("open {pane:?} privacy settings"));
    }
}

impl SoundPlayer for Terminal {
    fn play(&self, cue: Cue) {
        self.console.say(&format!("cue: {cue:?}"));
    }
}

impl Power for Terminal {
    fn begin_prevent_idle_sleep(&self, reason: &str) {
        self.console.say(&format!("idle sleep held: {reason}"));
    }

    fn end_prevent_idle_sleep(&self) {
        self.console.say("idle sleep released");
    }
}

// the terminal feeds combo presses itself, so registering always works
impl HotkeySource for Terminal {
    fn register(&self, _: &Shortcut) -> Result<(), i32> {
        Ok(())
    }

    fn unregister(&self) {}

    fn reenable_stream(&self) {}

    fn register_cancel(&self, _: &[ModifierSet]) -> Result<(), String> {
        Err("the terminal has no global Escape".to_owned())
    }

    fn unregister_cancel(&self) {}

    fn globe_key_action(&self) -> GlobeKeyAction {
        GlobeKeyAction::Unknown
    }

    fn open_keyboard_settings(&self) {}
}

impl Notifier for Terminal {
    fn authorization(&self) -> NotificationAuthorization {
        NotificationAuthorization::Unsupported
    }

    fn post(&self, _: &str, _: &str) -> Result<(), String> {
        Err("no notifications in the terminal".to_owned())
    }

    fn request_authorization(&self) {}
}

// the terminal has no login item, updater, or file manager
impl LoginItem for Terminal {
    fn status(&self) -> Option<LoginItemRegistryStatus> {
        None
    }

    fn set_enabled(&self, _: bool) -> Result<(), String> {
        Err("no login items in the terminal".to_owned())
    }

    fn open_settings(&self) {}
}

impl Updater for Terminal {
    fn state(&self) -> UpdaterState {
        UpdaterState::default()
    }

    fn check_now(&self) {}

    fn set_automatic_checks(&self, _: bool) {}

    fn restart_to_update(&self) -> bool {
        false
    }

    fn open_download(&self) {}
}

impl Files for Terminal {
    fn reveal(&self, path: &Path) -> Result<(), String> {
        self.console.say(&format!("reveal {}", path.display()));
        Ok(())
    }

    fn open(&self, path: &Path) -> Result<(), String> {
        self.console.say(&format!("open {}", path.display()));
        Ok(())
    }
}

#[cfg(test)]
mod tests;
