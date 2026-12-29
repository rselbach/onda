//! The windows inside the session actor: which pages are visible, the
//! commands their controls send, the status menu items that open them, and
//! the complete view models published when their inputs change (UI-2,
//! UI-4, UI-6, UI-11, WIN-1..WIN-21).

use std::collections::{HashMap, VecDeque};

use onda_domain::cleanup::{
    CleanupError, CleanupModel, CleanupProvider, LocalModelStatus, OnDeviceStatus,
};
use onda_domain::hotkey::HotkeyPreset;
use onda_domain::languages::LanguageSetting;
use onda_domain::messages::{LoginItemError, LoginItemRegistryStatus, LoginItemStatus};
use onda_domain::migration::{Migration, NoticeChoice};
use onda_domain::models::ModelId;
use onda_domain::onboarding::OnboardingOrigin;
use onda_domain::setup::{PermissionFix, SetupAction, base_model_to_download};
use onda_domain::types::{ActivationMode, HistoryRetention, MicrophonePermission, OutputMode};
use onda_domain::updates::UpdateAction;
use uuid::Uuid;

use super::blood;
use super::cleanup::CleanupPageState;
use super::history::HistoryState;
use super::onboarding::OnboardingState;
use super::rules_editor::ReplacementsEditor;
use super::{Actor, Msg, PermissionSnapshot, SerialQueue, Task, blocking_send, blocking_send_or};
use crate::effects::Effect;
use crate::events::Event;
use crate::ports::{CopyOutcome, PrivacyPane};
use crate::seams::{DownloadUpdateKind, InputDeviceInfo, SettingChange};
use crate::views::{
    AboutPage, GeneralInputs, GeneralPage, GettingStartedPage, HistoryPage, HotkeyPage,
    MainWindowSection, OnboardingView, PostProcessingPage, ReplacementsPage, SpeechAlert,
    SpeechInputs, SpeechPage, UpdaterState, about_page, general_page, getting_started_page,
    hotkey_page, speech_page,
};

/// Window commands, timers, and background results for the actor.
pub(crate) enum UiMsg {
    // windows (UI-2)
    PageAppeared(MainWindowSection),
    PageDisappeared(MainWindowSection),
    MainWindowAppeared,
    MainWindowClosed,
    Present,
    ToggleMainWindow,
    OpenSection(MainWindowSection),
    // status menu (UI-6..UI-11, LANG-8..LANG-10, DL-11, UPD-1)
    MenuWillOpen,
    SelectLanguageFromMenu(LanguageSetting),
    RedownloadModel,
    UpdateAction(UpdateAction),
    /// The updater answered a restart: `true` while Onda quits to relaunch.
    RestartAnswered(bool),
    UpdaterChanged,
    InputDevicesChanged,
    // Getting Started and General (WIN-5, WIN-8..WIN-14)
    FixPermission(PermissionFix),
    SetupAction(SetupAction),
    SelectInput(String),
    SetOutputMode(OutputMode),
    SetPauseMedia(bool),
    SetSounds(bool),
    SetLaunchAtLogin(bool),
    OpenLoginItems,
    SetAutomaticUpdates(bool),
    // Hotkey (WIN-16, WIN-17, HOT-35)
    SetActivationMode(ActivationMode),
    ResetHotkey,
    OpenKeyboardSettings,
    // Speech (WIN-18..WIN-20)
    SelectLanguage(LanguageSetting),
    CancelDownload(ModelId),
    RequestDeleteModel(ModelId),
    ConfirmSpeechAlert(u64),
    DismissSpeechAlert(u64),
    // Post-Processing (CLN-24..CLN-27)
    SetCleanupEnabled(bool),
    SelectCleanupModel {
        provider: CleanupProvider,
        slug: String,
    },
    OpenProvidersDialog,
    CloseProvidersDialog,
    SelectDialogProvider(CleanupProvider),
    RefreshCleanupModels,
    ApiKeyEdited(String),
    ApiKeyCommit,
    OpenPromptEditor,
    PromptEdited(String),
    RestoreDefaultPrompt,
    CancelPromptEditor,
    SavePrompt,
    TestCleanup,
    DismissCleanupTestError,
    DownloadLocalModel,
    CancelLocalDownload,
    RequestDeleteLocalModel,
    ConfirmDeleteLocalModel,
    CancelDeleteLocalModel,
    LocalDownloadEvent(DownloadUpdateKind),
    // Replacements (REP-8..REP-12)
    AddRule,
    SetRuleTriggers(String, String),
    SetRuleReplacement(String, String),
    DeleteRule(String),
    // History (HIS-17..HIS-27)
    SetHistoryEnabled(bool),
    SetHistoryRetention(HistoryRetention),
    SetHistoryKeepsAudio(bool),
    SearchHistory(String),
    CopyEntry(Uuid),
    CopyOriginal(Uuid),
    PlayRecording(Uuid),
    ShowRecording(Uuid),
    DeleteEntry(Uuid),
    RequestClearHistory,
    ConfirmHistoryDialog,
    CancelHistoryDialog,
    DismissHistoryError,
    // onboarding (ONB-1..ONB-13, WIN-4)
    RunSetupAgain,
    OnboardingContinue,
    OnboardingBack,
    OnboardingClosed,
    OnboardingSelectLanguage(LanguageSetting),
    OnboardingSearch(String),
    OnboardingToggleAllLanguages,
    OnboardingUseClipboard,
    OnboardingSelectHotkey(HotkeyPreset),
    // the update notice (DL-14)
    NoticeChoice(NoticeChoice),
    // timers
    AutoOnboarding,
    ShowNotice,
    OnboardingPoll,
    ReplacementsDebounce(u64),
    CopiedElapsed(u64),
    // background results
    Devices {
        generation: u64,
        devices: Vec<InputDeviceInfo>,
    },
    LoginStatus {
        generation: u64,
        status: Option<LoginItemRegistryStatus>,
    },
    LoginToggled {
        generation: u64,
        enabling: bool,
        result: Result<(), String>,
        status: Option<LoginItemRegistryStatus>,
    },
    Updater {
        generation: u64,
        state: UpdaterState,
    },
    OnDeviceStatus {
        generation: u64,
        status: OnDeviceStatus,
    },
    LocalModelStatus {
        generation: u64,
        status: LocalModelStatus,
    },
    LocalModelDeleted(Result<(), String>),
    KeyLoaded {
        generation: u64,
        result: Result<Option<String>, String>,
    },
    KeySaved {
        generation: u64,
        seq: u64,
        provider: CleanupProvider,
        value: String,
        result: Result<(), String>,
    },
    TestFinished {
        generation: u64,
        result: Result<String, String>,
    },
    ModelsListed {
        generation: u64,
        provider: CleanupProvider,
        result: Result<Vec<CleanupModel>, CleanupError>,
    },
    HistoryLoaded {
        generation: u64,
        read: u64,
        retained: Result<bool, String>,
        result: Result<Vec<onda_domain::history::HistoryEntry>, String>,
    },
    HistoryOpDone(Result<(), String>),
    HistoryCopied {
        id: Uuid,
        generation: u64,
        outcome: CopyOutcome,
    },
    ModelDeleted {
        model: ModelId,
        result: Result<(), String>,
    },
}

/// What confirming a Speech page alert does.
pub(super) enum PendingAlertAction {
    Delete(ModelId),
}

/// The Speech page's alert queue (WIN-20).
#[derive(Default)]
pub(super) struct SpeechState {
    pub(super) alerts: VecDeque<SpeechAlert>,
    pub(super) actions: HashMap<u64, PendingAlertAction>,
    pub(super) next_id: u64,
}

/// General page state read from the shell's ports.
#[derive(Default)]
pub(super) struct GeneralState {
    pub(super) devices: Vec<InputDeviceInfo>,
    pub(super) devices_gen: u64,
    // `None` until read; `Some(None)` when Onda cannot register (LOGIN-1)
    pub(super) login: Option<Option<LoginItemRegistryStatus>>,
    pub(super) login_gen: u64,
    pub(super) login_error: Option<LoginItemError>,
    pub(super) updater: UpdaterState,
    pub(super) updater_gen: u64,
    pub(super) input_queue: Option<SerialQueue>,
    pub(super) login_queue: Option<SerialQueue>,
    pub(super) updater_queue: Option<SerialQueue>,
}

/// The update notice (DL-14).
#[derive(Default)]
pub(super) struct NoticeState {
    pub(super) pending: Option<Migration>,
    pub(super) open: Option<Migration>,
    pub(super) timer: Option<Task>,
}

#[derive(Default)]
struct PublishedWindows {
    getting_started: Option<GettingStartedPage>,
    general: Option<GeneralPage>,
    hotkey: Option<HotkeyPage>,
    speech: Option<SpeechPage>,
    post_processing: Option<PostProcessingPage>,
    replacements: Option<ReplacementsPage>,
    history: Option<HistoryPage>,
    about: Option<AboutPage>,
    onboarding: Option<OnboardingView>,
    regular: bool,
}

impl PublishedWindows {
    fn forget(&mut self, page: MainWindowSection) {
        match page {
            MainWindowSection::GettingStarted => self.getting_started = None,
            MainWindowSection::General => self.general = None,
            MainWindowSection::Hotkey => self.hotkey = None,
            MainWindowSection::Speech => self.speech = None,
            MainWindowSection::PostProcessing => self.post_processing = None,
            MainWindowSection::Replacements => self.replacements = None,
            MainWindowSection::History => self.history = None,
            MainWindowSection::About => self.about = None,
        }
    }
}

// See windows.blood. All page state stays on the actor thread.
#[derive(Default)]
#[repr(C)]
pub(super) struct Pages {
    order: [u8; MainWindowSection::ALL.len()],
    count: u8,
    open: bool,
}

impl Pages {
    fn visible(&self) -> &[u8] {
        &self.order[..usize::from(self.count)]
    }
}

#[derive(Default)]
#[repr(C)]
pub(super) struct PageEffects {
    permissions: bool,
    downloaded: bool,
    login: bool,
    devices: bool,
    updater: bool,
    hotkey: bool,
    providers: bool,
    replacements: bool,
    history: bool,
}

/// Window state the session actor owns.
#[derive(Default)]
pub(super) struct Ui {
    pages: Pages,
    pub(super) general: GeneralState,
    pub(super) speech: SpeechState,
    pub(super) cleanup: CleanupPageState,
    pub(super) replacements: ReplacementsEditor,
    pub(super) history: HistoryState,
    pub(super) onboarding: Option<OnboardingState>,
    pub(super) notice: NoticeState,
    pub(super) launch_onboarding: Option<Task>,
    pub(super) model_queue: Option<SerialQueue>,
    published: PublishedWindows,
}

impl Ui {
    pub(super) fn is_visible(&self, page: MainWindowSection) -> bool {
        self.pages.visible().contains(&(page as u8))
    }
}

impl Actor {
    pub(super) fn on_ui(&mut self, msg: UiMsg) {
        match msg {
            UiMsg::PageAppeared(page) => self.page_appeared(page),
            UiMsg::PageDisappeared(page) => self.page_disappeared(page),
            UiMsg::MainWindowAppeared => {
                self.ui.pages.open = true;
                self.apply_setting(SettingChange::MainWindowOpen(true));
            }
            UiMsg::MainWindowClosed => {
                let pages = self.ui.pages.order;
                for &key in &pages[..usize::from(self.ui.pages.count)] {
                    self.page_disappeared(MainWindowSection::ALL[usize::from(key)]);
                }
                self.ui.pages.open = false;
                self.apply_setting(SettingChange::MainWindowOpen(false));
            }
            UiMsg::Present => self.activate_window(false),
            UiMsg::ToggleMainWindow => self.activate_window(true),
            UiMsg::OpenSection(page) => self.open_section(page),
            UiMsg::MenuWillOpen => {
                self.refresh_settings();
                self.refresh_permissions();
                self.refresh_downloaded();
                self.refresh_updater();
                self.record_recent_languages();
                self.refresh_recent();
            }
            UiMsg::SelectLanguageFromMenu(language) => {
                self.refresh_settings();
                self.select_language_from_menu(language);
            }
            UiMsg::RedownloadModel => {
                self.refresh_settings();
                self.redownload_model();
            }
            UiMsg::UpdateAction(action) => self.update_action(action),
            UiMsg::RestartAnswered(relaunching) => self.restart_answered(relaunching),
            UiMsg::UpdaterChanged => self.refresh_updater(),
            UiMsg::InputDevicesChanged => {
                if self.ui.is_visible(MainWindowSection::General) {
                    self.refresh_devices();
                }
            }
            UiMsg::FixPermission(fix) => self.fix_permission(fix),
            UiMsg::SetupAction(action) => self.setup_action(action),
            UiMsg::SelectInput(uid) => {
                self.apply_setting(SettingChange::InputDevice(uid.clone()));
                let audio = self.ports.audio.clone();
                self.input_queue().enqueue(move || audio.select_input(&uid));
            }
            UiMsg::SetOutputMode(mode) => self.apply_setting(SettingChange::OutputMode(mode)),
            UiMsg::SetPauseMedia(on) => self.apply_setting(SettingChange::PauseMedia(on)),
            UiMsg::SetSounds(on) => self.apply_setting(SettingChange::Sounds(on)),
            UiMsg::SetLaunchAtLogin(enabling) => {
                self.ui.general.login_gen += 1;
                let generation = self.ui.general.login_gen;
                let login = self.ports.login_item.clone();
                let messages = self.messages.clone();
                self.login_queue().enqueue(move || {
                    let result = login.set_enabled(enabling);
                    // LOGIN-3: re-read after every toggle attempt
                    let _ = messages.send(Msg::Ui(UiMsg::LoginToggled {
                        generation,
                        enabling,
                        result,
                        status: login.status(),
                    }));
                });
            }
            UiMsg::OpenLoginItems => self.effects.send(Effect::OpenLoginItems),
            UiMsg::SetAutomaticUpdates(on) => {
                self.ui.general.updater_gen += 1;
                let generation = self.ui.general.updater_gen;
                let updater = self.ports.updater.clone();
                let messages = self.messages.clone();
                self.updater_queue().enqueue(move || {
                    updater.set_automatic_checks(on);
                    let _ = messages.send(Msg::Ui(UiMsg::Updater {
                        generation,
                        state: updater.state(),
                    }));
                });
            }
            UiMsg::SetActivationMode(mode) => {
                self.apply_setting(SettingChange::ActivationMode(mode));
            }
            UiMsg::ResetHotkey => self.set_hotkey(self.ports.platform.default_shortcut),
            UiMsg::OpenKeyboardSettings => self.effects.send(Effect::OpenKeyboardSettings),
            UiMsg::SelectLanguage(language) => {
                self.apply_setting(SettingChange::Language(language));
            }
            UiMsg::CancelDownload(model) => self.cancel_download(model),
            UiMsg::RequestDeleteModel(model) => self.request_delete_model(model),
            UiMsg::ConfirmSpeechAlert(id) => self.close_speech_alert(id, true),
            UiMsg::DismissSpeechAlert(id) => self.close_speech_alert(id, false),
            UiMsg::SetCleanupEnabled(on) => self.set_cleanup_enabled(on),
            UiMsg::SelectCleanupModel { provider, slug } => {
                self.select_cleanup_model(provider, &slug);
            }
            UiMsg::OpenProvidersDialog => self.open_providers_dialog(),
            UiMsg::CloseProvidersDialog => self.close_providers_dialog(),
            UiMsg::SelectDialogProvider(provider) => self.select_dialog_provider(provider),
            UiMsg::RefreshCleanupModels => self.refresh_cleanup_models(),
            UiMsg::ApiKeyEdited(text) => self.api_key_edited(text),
            UiMsg::ApiKeyCommit => self.save_api_key(),
            UiMsg::OpenPromptEditor => self.open_prompt_editor(),
            UiMsg::PromptEdited(text) => self.prompt_edited(text),
            UiMsg::RestoreDefaultPrompt => self.restore_default_prompt(),
            UiMsg::CancelPromptEditor => self.cancel_prompt_editor(),
            UiMsg::SavePrompt => self.save_prompt(),
            UiMsg::TestCleanup => self.test_cleanup(),
            UiMsg::DismissCleanupTestError => self.ui.cleanup.test_error = None,
            UiMsg::DownloadLocalModel => self.download_local_model(),
            UiMsg::CancelLocalDownload => self.cancel_local_download(),
            UiMsg::RequestDeleteLocalModel => self.request_delete_local_model(),
            UiMsg::ConfirmDeleteLocalModel => self.confirm_delete_local_model(),
            UiMsg::CancelDeleteLocalModel => self.cancel_delete_local_model(),
            UiMsg::LocalDownloadEvent(kind) => self.local_download_event(kind),
            UiMsg::AddRule => self.add_rule(),
            UiMsg::SetRuleTriggers(id, text) => self.edit_rule(&id, Some(text), None),
            UiMsg::SetRuleReplacement(id, text) => self.edit_rule(&id, None, Some(text)),
            UiMsg::DeleteRule(id) => self.delete_rule(&id),
            UiMsg::SetHistoryEnabled(on) => self.set_history_enabled(on),
            UiMsg::SetHistoryRetention(retention) => self.set_history_retention(retention),
            UiMsg::SetHistoryKeepsAudio(on) => {
                self.apply_setting(SettingChange::HistoryKeepsAudio(on));
            }
            UiMsg::SearchHistory(query) => self.ui.history.query = query,
            UiMsg::CopyEntry(id) => self.copy_entry(id, false),
            UiMsg::CopyOriginal(id) => self.copy_entry(id, true),
            UiMsg::PlayRecording(id) => self.open_recording(id, false),
            UiMsg::ShowRecording(id) => self.open_recording(id, true),
            UiMsg::DeleteEntry(id) => self.delete_entry(id),
            UiMsg::RequestClearHistory => self.request_clear_history(),
            UiMsg::ConfirmHistoryDialog => self.confirm_history_dialog(),
            UiMsg::CancelHistoryDialog => self.ui.history.dialog = None,
            UiMsg::DismissHistoryError => self.ui.history.error = None,
            UiMsg::RunSetupAgain => self.open_onboarding(OnboardingOrigin::RunSetupAgain),
            UiMsg::OnboardingContinue => self.onboarding_continue(),
            UiMsg::OnboardingBack => self.onboarding_back(),
            UiMsg::OnboardingClosed => self.onboarding_closed(),
            UiMsg::OnboardingSelectLanguage(language) => self.onboarding_select_language(language),
            UiMsg::OnboardingSearch(query) => {
                if let Some(onboarding) = &mut self.ui.onboarding {
                    onboarding.query = query;
                }
            }
            UiMsg::OnboardingToggleAllLanguages => {
                if let Some(onboarding) = &mut self.ui.onboarding {
                    onboarding.show_all_languages = !onboarding.show_all_languages;
                }
            }
            UiMsg::OnboardingUseClipboard => self.onboarding_use_clipboard(),
            UiMsg::OnboardingSelectHotkey(preset) => self.onboarding_select_hotkey(preset),
            UiMsg::NoticeChoice(choice) => {
                self.refresh_settings();
                self.notice_choice(choice);
            }
            UiMsg::AutoOnboarding => {
                self.ui.launch_onboarding = None;
                self.refresh_settings();
                if self.settings.first_run_pending {
                    self.open_onboarding(OnboardingOrigin::Automatic);
                }
            }
            UiMsg::ShowNotice => self.show_pending_notice(),
            UiMsg::OnboardingPoll => self.onboarding_poll(),
            UiMsg::ReplacementsDebounce(generation) => {
                if generation == self.ui.replacements.generation {
                    self.flush_replacements();
                }
            }
            UiMsg::CopiedElapsed(generation) => self.copied_elapsed(generation),
            UiMsg::Devices {
                generation,
                devices,
            } => {
                if generation == self.ui.general.devices_gen {
                    self.ui.general.devices = devices;
                }
            }
            UiMsg::LoginStatus { generation, status } => {
                if generation == self.ui.general.login_gen {
                    self.ui.general.login = Some(status);
                }
            }
            UiMsg::LoginToggled {
                generation,
                enabling,
                result,
                status,
            } => {
                if generation == self.ui.general.login_gen {
                    self.ui.general.login = Some(status);
                    self.ui.general.login_error = result.err().map(|description| {
                        tracing::error!(error = %description, enabling, "login item toggle failed");
                        LoginItemError {
                            enabling,
                            description,
                        }
                    });
                }
            }
            UiMsg::Updater { generation, state } => {
                if generation == self.ui.general.updater_gen {
                    self.ui.general.updater = state;
                }
            }
            UiMsg::OnDeviceStatus { generation, status } => {
                self.on_device_status(generation, status);
            }
            UiMsg::LocalModelStatus { generation, status } => {
                self.local_model_status(generation, status);
            }
            UiMsg::LocalModelDeleted(result) => self.local_model_deleted(result),
            UiMsg::KeyLoaded { generation, result } => self.key_loaded(generation, result),
            UiMsg::KeySaved {
                generation,
                seq,
                provider,
                value,
                result,
            } => self.key_saved(generation, seq, provider, value, result),
            UiMsg::TestFinished { generation, result } => self.test_finished(generation, result),
            UiMsg::ModelsListed {
                generation,
                provider,
                result,
            } => self.models_listed(generation, provider, result),
            UiMsg::HistoryLoaded {
                generation,
                read,
                retained,
                result,
            } => self.history_loaded(generation, read, retained, result),
            UiMsg::HistoryOpDone(result) => self.history_op_done(result),
            UiMsg::HistoryCopied {
                id,
                generation,
                outcome,
            } => self.history_copied(id, generation, outcome),
            UiMsg::ModelDeleted { model, result } => self.model_deleted(model, result),
        }
    }

    /// Persists one settings change and re-reads settings (SET-5).
    pub(super) fn apply_setting(&mut self, change: SettingChange) {
        if let Err(error) = self.ports.settings.apply(change) {
            tracing::error!(%error, "could not save a setting");
        }
        self.refresh_settings();
    }

    /// Opens the main window on `page` (UI-4, UI-11).
    pub(super) fn open_section(&mut self, page: MainWindowSection) {
        self.events.emit(Event::OpenMainWindow(page));
    }

    fn activate_window(&mut self, toggle: bool) {
        self.refresh_settings();
        match blood::onda_window_action(
            self.ui.pages.open,
            self.ui.onboarding.is_some(),
            self.settings.first_run_pending,
            toggle,
        ) {
            0 => self.events.emit(Event::CloseMainWindow),
            1 => self.open_section(MainWindowSection::GettingStarted),
            2 => self.events.emit(Event::OpenOnboarding),
            3 => self.open_onboarding(OnboardingOrigin::Automatic),
            _ => unreachable!("unknown window action"),
        }
    }

    // --- page visibility (WIN-7, WIN-15, HIS-16, CLN-25, REP-12, HOT-8) ---

    fn page_appeared(&mut self, page: MainWindowSection) {
        let mut effects = PageEffects::default();
        blood::onda_page_enter(&mut self.ui.pages, page as u8, &mut effects);
        self.forget_page(page);
        self.refresh_settings();
        if effects.permissions {
            self.refresh_permissions();
        }
        if effects.downloaded {
            self.refresh_downloaded();
        }
        if effects.login {
            self.refresh_login_item();
        }
        if effects.devices {
            self.refresh_devices();
        }
        if effects.updater {
            self.refresh_updater();
        }
        if effects.hotkey {
            self.hotkey_app_became_active();
        }
        if effects.providers {
            self.post_processing_appeared();
        }
        if effects.replacements {
            self.reload_replacements();
        }
        if effects.history {
            self.reload_history(true);
        }
    }

    fn page_disappeared(&mut self, page: MainWindowSection) {
        let action = blood::onda_page_leave(&mut self.ui.pages, page as u8);
        if action == 0 {
            return;
        }
        self.forget_page(page);
        match action {
            2 => {
                // Commit the key field, discard the draft, and cancel any test silently.
                self.close_providers_dialog();
                self.cancel_prompt_editor();
                self.ui.cleanup.prompt_status = None;
                self.cancel_cleanup_test();
            }
            3 => self.flush_replacements(),
            4 => self.end_recorder_capture(),
            _ => {}
        }
    }

    fn forget_page(&mut self, page: MainWindowSection) {
        self.ui.published.forget(page);
        if page == MainWindowSection::History {
            self.forget_history_view();
        }
    }

    pub(super) fn windows_app_became_active(&mut self) {
        if self.ui.is_visible(MainWindowSection::General) {
            self.refresh_login_item();
            self.refresh_updater();
        }
        if self.ui.is_visible(MainWindowSection::GettingStarted) {
            self.refresh_downloaded();
        }
    }

    fn input_queue(&mut self) -> SerialQueue {
        self.ui
            .general
            .input_queue
            .get_or_insert_with(|| SerialQueue::start("input-selection"))
            .clone()
    }

    fn login_queue(&mut self) -> SerialQueue {
        self.ui
            .general
            .login_queue
            .get_or_insert_with(|| SerialQueue::start("login-item"))
            .clone()
    }

    fn updater_queue(&mut self) -> SerialQueue {
        self.ui
            .general
            .updater_queue
            .get_or_insert_with(|| SerialQueue::start("updater"))
            .clone()
    }

    // --- shell reads (LOGIN-3, UPD-1, WIN-9) ---

    fn refresh_login_item(&mut self) {
        self.ui.general.login_gen += 1;
        let generation = self.ui.general.login_gen;
        let login = self.ports.login_item.clone();
        let messages = self.messages.clone();
        self.login_queue().enqueue(move || {
            let _ = messages.send(Msg::Ui(UiMsg::LoginStatus {
                generation,
                status: login.status(),
            }));
        });
    }

    pub(super) fn refresh_updater(&mut self) {
        self.ui.general.updater_gen += 1;
        let generation = self.ui.general.updater_gen;
        let updater = self.ports.updater.clone();
        let messages = self.messages.clone();
        self.updater_queue().enqueue(move || {
            let _ = messages.send(Msg::Ui(UiMsg::Updater {
                generation,
                state: updater.state(),
            }));
        });
    }

    /// The update control in the menu or on General (UPD-1, UPD-6, UPD-7).
    /// The restart never interrupts a dictation (UPD-8): it is refused while
    /// one runs, and once accepted no dictation starts until the updater
    /// declines or fails (`restarting`). The updater itself refuses a
    /// restart unless an update is ready, so a stale menu does no harm.
    fn update_action(&mut self, action: UpdateAction) {
        match action {
            UpdateAction::Check => self.effects.send(Effect::CheckForUpdates),
            UpdateAction::Download => self.effects.send(Effect::OpenUpdateDownload),
            UpdateAction::Restart if self.dictating() => {
                tracing::info!("the update restart waits for dictation to finish");
            }
            UpdateAction::Restart if self.restarting => {}
            UpdateAction::Restart => {
                self.restarting = true;
                let updater = self.ports.updater.clone();
                tokio::spawn(blocking_send_or(
                    self.messages.clone(),
                    move || Msg::Ui(UiMsg::RestartAnswered(updater.restart_to_update())),
                    || Msg::Ui(UiMsg::RestartAnswered(false)),
                ));
            }
        }
    }

    fn restart_answered(&mut self, relaunching: bool) {
        if relaunching {
            tracing::info!("Onda is quitting to finish the update");
            return;
        }
        self.restarting = false;
        self.refresh_updater();
    }

    fn refresh_devices(&mut self) {
        self.ui.general.devices_gen += 1;
        let generation = self.ui.general.devices_gen;
        let audio = self.ports.audio.clone();
        tokio::spawn(blocking_send(self.messages.clone(), move || {
            Msg::Ui(UiMsg::Devices {
                generation,
                devices: audio.input_devices(),
            })
        }));
    }

    // --- permission fixes (WIN-5, WIN-8, ONB-6, PERM-3) ---

    pub(super) fn fix_permission(&mut self, fix: PermissionFix) {
        self.permissions_gen += 1;
        let generation = self.permissions_gen;
        let permissions = self.ports.permissions.clone();
        tokio::spawn(blocking_send(self.messages.clone(), move || {
            match fix {
                PermissionFix::RequestMicrophone => {
                    let granted = match permissions.microphone() {
                        MicrophonePermission::Granted => true,
                        MicrophonePermission::NotDetermined => permissions.request_microphone(),
                        MicrophonePermission::Denied | MicrophonePermission::Restricted => false,
                    };
                    // a denial can only be undone in settings (PERM-1)
                    if !granted {
                        permissions.open_settings(PrivacyPane::Microphone);
                    }
                }
                PermissionFix::OpenMicrophoneSettings => {
                    permissions.open_settings(PrivacyPane::Microphone);
                }
                // no system prompt: the window's guide beside the pane offers
                // Onda to drag into the list (ONB-6)
                PermissionFix::OpenAccessibilitySettings => {
                    permissions.open_settings(PrivacyPane::Accessibility);
                }
                PermissionFix::RequestTypingAccess => {
                    let _ = permissions.request_typing_access();
                }
            }
            let _ = generation;
            Msg::PermissionFixed(PermissionSnapshot {
                microphone: permissions.microphone(),
                accessibility: permissions.accessibility_trusted(),
            })
        }));
    }

    fn setup_action(&mut self, action: SetupAction) {
        match action {
            SetupAction::RequestMicrophone => self.fix_permission(PermissionFix::RequestMicrophone),
            SetupAction::OpenAccessibilitySettings => {
                self.fix_permission(PermissionFix::OpenAccessibilitySettings);
            }
            SetupAction::RequestTypingAccess => {
                self.fix_permission(PermissionFix::RequestTypingAccess);
            }
            SetupAction::DownloadBaseModel => {
                let selected = self.settings.selected_model;
                let recommended =
                    onda_domain::routing::recommended_model(&self.catalog, self.settings.language)
                        .unwrap_or(selected);
                let model = base_model_to_download(
                    selected.as_str(),
                    !self.catalog.is_built_in(selected),
                    recommended.as_str(),
                );
                if let Some(model) = ModelId::parse(model) {
                    self.begin_download(model);
                }
            }
        }
    }

    // --- publishing ---

    pub(super) fn publish_windows(&mut self) {
        let regular = blood::onda_presence(
            self.ui.pages.open,
            self.ui.onboarding.is_some(),
            self.ui.notice.open.is_some(),
        );
        if regular != self.ui.published.regular {
            self.ui.published.regular = regular;
            self.events.emit(Event::AppPresenceChanged { regular });
        }
        for page in MainWindowSection::ALL {
            if self.ui.is_visible(page) {
                self.publish_page(page);
            }
        }
        self.publish_onboarding();
    }

    fn publish_page(&mut self, page: MainWindowSection) {
        match page {
            MainWindowSection::GettingStarted => {
                let names = self.ports.platform.key_names;
                let view = getting_started_page(
                    &self.checklist(),
                    self.settings.hotkey.keycaps(names),
                    self.settings.output_mode,
                    names,
                    self.ports.platform.privacy_naming(),
                );
                if self.ui.published.getting_started.as_ref() != Some(&view) {
                    self.events
                        .emit(Event::GettingStartedChanged(Box::new(view.clone())));
                    self.ui.published.getting_started = Some(view);
                }
            }
            MainWindowSection::General => {
                let view = self.general_view();
                if self.ui.published.general.as_ref() != Some(&view) {
                    self.events
                        .emit(Event::GeneralChanged(Box::new(view.clone())));
                    self.ui.published.general = Some(view);
                }
            }
            MainWindowSection::Hotkey => {
                let view = hotkey_page(
                    &self.settings.hotkey,
                    self.settings.activation_mode,
                    self.ports.platform,
                );
                if self.ui.published.hotkey.as_ref() != Some(&view) {
                    self.events
                        .emit(Event::HotkeyPageChanged(Box::new(view.clone())));
                    self.ui.published.hotkey = Some(view);
                }
            }
            MainWindowSection::Speech => {
                let view = speech_page(SpeechInputs {
                    catalog: &self.catalog,
                    language: self.settings.language,
                    selected_model: self.settings.selected_model,
                    os_language: self.settings.os_language.as_deref(),
                    downloaded: &self.downloaded,
                    downloads: &self.downloads,
                    alert: self.ui.speech.alerts.front(),
                });
                if self.ui.published.speech.as_ref() != Some(&view) {
                    self.events
                        .emit(Event::SpeechChanged(Box::new(view.clone())));
                    self.ui.published.speech = Some(view);
                }
            }
            MainWindowSection::PostProcessing => {
                let view = self.post_processing_view();
                if self.ui.published.post_processing.as_ref() != Some(&view) {
                    self.events
                        .emit(Event::PostProcessingChanged(Box::new(view.clone())));
                    self.ui.published.post_processing = Some(view);
                }
            }
            MainWindowSection::Replacements => {
                let view = self.replacements_view();
                if self.ui.published.replacements.as_ref() != Some(&view) {
                    self.events
                        .emit(Event::ReplacementsChanged(Box::new(view.clone())));
                    self.ui.published.replacements = Some(view);
                }
            }
            MainWindowSection::History => {
                let Some(view) = self.history_view() else {
                    return;
                };
                if self.ui.published.history.as_ref() != Some(&view) {
                    self.events
                        .emit(Event::HistoryPageChanged(Box::new(view.clone())));
                    self.ui.published.history = Some(view);
                }
            }
            MainWindowSection::About => {
                let view = about_page(&self.catalog, &self.ports.app_version, self.ports.platform);
                if self.ui.published.about.as_ref() != Some(&view) {
                    self.events
                        .emit(Event::AboutChanged(Box::new(view.clone())));
                    self.ui.published.about = Some(view);
                }
            }
        }
    }

    fn general_view(&self) -> GeneralPage {
        let general = &self.ui.general;
        let login = match general.login {
            // not read yet: show it off until the registry answers
            None => LoginItemStatus::Disabled,
            Some(None) => LoginItemStatus::Unavailable,
            Some(Some(status)) => LoginItemStatus::from_registry(status, true),
        };
        general_page(GeneralInputs {
            microphone: self.permissions.microphone,
            accessibility_granted: self.permissions.accessibility,
            accessibility_needed: self.accessibility_needed(),
            platform: self.ports.platform,
            devices: &general.devices,
            selected_uid: &self.settings.input_device_uid,
            output_mode: self.settings.output_mode,
            pause_media: self.settings.pause_media,
            sounds: self.settings.sounds,
            login,
            login_error: general.login_error.as_ref(),
            updater: &general.updater,
            dictating: self.dictating(),
            restarting: self.restarting,
            version: &self.ports.app_version,
        })
    }

    fn publish_onboarding(&mut self) {
        let Some(view) = self.onboarding_view() else {
            self.ui.published.onboarding = None;
            return;
        };
        if self.ui.published.onboarding.as_ref() != Some(&view) {
            self.events
                .emit(Event::OnboardingChanged(Box::new(view.clone())));
            self.ui.published.onboarding = Some(view);
        }
    }
}
