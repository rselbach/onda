//! The onboarding wizard inside the session actor (ONB-1..ONB-13, WIN-4):
//! opening it, its 1 s refresh, every user action, finishing, and closing
//! early.

use std::time::Duration;

use onda_domain::hotkey::HotkeyPreset;
use onda_domain::languages::LanguageSetting;
use onda_domain::models::ModelId;
use onda_domain::onboarding::{
    Onboarding, OnboardingEffect, OnboardingEnv, OnboardingOrigin, OnboardingStep, POLL_INTERVAL,
};
use onda_domain::routing::{recommended_model, supports};
use tokio::sync::mpsc;

use super::{Actor, Msg, Task, UiMsg};
use crate::effects::Effect;
use crate::events::Event;
use crate::seams::SettingChange;
use crate::views::{MainWindowSection, OnboardingInputs, OnboardingView, onboarding_view};

/// The open onboarding window's state.
pub(super) struct OnboardingState {
    pub(super) wizard: Onboarding,
    pub(super) query: String,
    pub(super) show_all_languages: bool,
    _poll: Task,
}

fn ticker(every: Duration, messages: mpsc::UnboundedSender<Msg>) -> Task {
    Task(
        tokio::spawn(async move {
            let mut ticks = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
            loop {
                ticks.tick().await;
                if messages.send(Msg::Ui(UiMsg::OnboardingPoll)).is_err() {
                    return;
                }
            }
        })
        .abort_handle(),
    )
}

impl Actor {
    /// Shows onboarding, automatically (first run, setup guidance), for
    /// "Run Setup Again", which first clears `onboardingCompleted` (WIN-4),
    /// or as its Permissions step alone when a lone-modifier hotkey lost
    /// Typing Access (HOT-19).
    pub(super) fn open_onboarding(&mut self, origin: OnboardingOrigin) {
        let replace_typing_loss =
            origin == OnboardingOrigin::RunSetupAgain
                && self.ui.onboarding.as_ref().is_some_and(|state| {
                    state.wizard.origin() == OnboardingOrigin::TypingAccessLost
                });
        if self.ui.onboarding.is_some() && !replace_typing_loss {
            self.events.emit(Event::OpenOnboarding);
            return;
        }
        self.ui.launch_onboarding = None;
        self.refresh_settings();
        let flags = self.settings.onboarding;
        if origin == OnboardingOrigin::RunSetupAgain {
            self.apply_setting(SettingChange::Onboarding(flags.rerun()));
        }
        let wizard = Onboarding::open(
            origin,
            flags,
            Some(self.settings.language.code().to_owned()),
            self.ports.platform,
            &self.catalog,
        );
        self.ui.onboarding = Some(OnboardingState {
            wizard,
            query: String::new(),
            show_all_languages: false,
            _poll: ticker(POLL_INTERVAL, self.messages.clone()),
        });
        self.onboarding_refresh();
        self.events.emit(Event::OpenOnboarding);
    }

    // ONB-2: every second and on every navigation
    pub(super) fn onboarding_refresh(&mut self) {
        self.refresh_settings();
        self.refresh_permissions();
        self.refresh_downloaded();
        self.read_globe_key();
    }

    pub(super) fn onboarding_poll(&mut self) {
        if self.ui.onboarding.is_some() {
            self.onboarding_refresh();
        }
    }

    // the language the wizard shows, else the stored one
    fn onboarding_language(&self) -> LanguageSetting {
        self.ui
            .onboarding
            .as_ref()
            .and_then(|state| state.wizard.language())
            .and_then(LanguageSetting::parse)
            .unwrap_or(self.settings.language)
    }

    fn onboarding_env<'a>(&self, display: &'a str) -> OnboardingEnv<'a> {
        OnboardingEnv {
            microphone: self.permissions.microphone,
            accessibility_granted: self.permissions.accessibility,
            hotkey_display: display,
            hotkey_needs_accessibility: self
                .settings
                .hotkey
                .needs_accessibility(self.ports.platform),
            privacy_naming: self.ports.platform.privacy_naming(),
        }
    }

    pub(super) fn onboarding_continue(&mut self) {
        self.refresh_settings();
        let display = self.settings.hotkey.display(self.ports.platform.key_names);
        let env = self.onboarding_env(&display);
        let Some(state) = &mut self.ui.onboarding else {
            return;
        };
        let leaving = state.wizard.step();
        let effect = state.wizard.advance(&env);
        let left_hotkey = leaving == OnboardingStep::Hotkey && state.wizard.step() != leaving;
        if left_hotkey {
            self.end_recorder_capture();
        }
        match effect {
            Some(OnboardingEffect::PrepareModel) => {
                let language = self.onboarding_language();
                let mut model = self.settings.selected_model;
                if !supports(&self.catalog, language, model) {
                    let Some(recommended) = recommended_model(&self.catalog, language) else {
                        return;
                    };
                    model = recommended;
                    self.select_setup_model(model);
                }
                if !self.downloaded.contains(&model) && self.downloads.get(model.as_str()).is_none()
                {
                    self.begin_download(model);
                }
            }
            Some(OnboardingEffect::ReachedReady) => {
                // load the chosen model so the try-it box works (ONB-9)
                if !self.in_flight_for(self.desired_model()) {
                    self.override_model = None;
                    self.start_load(false);
                }
            }
            Some(OnboardingEffect::Finish) => {
                self.finish_onboarding();
                return;
            }
            Some(OnboardingEffect::Close) => {
                self.onboarding_closed();
                self.events.emit(Event::CloseOnboarding);
                return;
            }
            None => {}
        }
        self.onboarding_refresh();
    }

    // ONB-10, ONB-12
    fn finish_onboarding(&mut self) {
        self.end_recorder_capture();
        self.ui.onboarding = None;
        self.apply_setting(SettingChange::Onboarding(
            self.settings.onboarding.finished(),
        ));
        self.events.emit(Event::CloseOnboarding);
        self.open_section(MainWindowSection::GettingStarted);
        if !self.in_flight_for(self.desired_model()) {
            self.override_model = None;
            self.start_load(false);
        }
        self.effects.send(Effect::RequestNotifications);
    }

    pub(super) fn onboarding_back(&mut self) {
        let Some(state) = &mut self.ui.onboarding else {
            return;
        };
        let leaving = state.wizard.step();
        if state.wizard.go_back() && leaving == OnboardingStep::Hotkey {
            self.end_recorder_capture();
        }
        self.onboarding_refresh();
    }

    // ONB-11, ONB-12: closed early, finished or not
    pub(super) fn onboarding_closed(&mut self) {
        let Some(state) = self.ui.onboarding.take() else {
            return;
        };
        self.end_recorder_capture();
        self.refresh_settings();
        let selected = self.settings.selected_model;
        let outcome = state.wizard.close(
            self.settings.onboarding,
            self.downloaded.contains(&selected),
            self.service.loaded_model() == Some(selected),
            self.in_flight_for(selected),
        );
        if outcome.flags != self.settings.onboarding {
            self.apply_setting(SettingChange::Onboarding(outcome.flags));
        }
        // never start a download the user did not agree to
        if outcome.load_model && !self.load_declined_fallback() {
            self.override_model = None;
            self.start_load(false);
        }
        if outcome.request_notifications {
            self.effects.send(Effect::RequestNotifications);
        }
    }

    // ONB-4: picking saves the language and its recommended model;
    // re-picking the current one changes nothing
    pub(super) fn onboarding_select_language(&mut self, language: LanguageSetting) {
        let Some(recommended) = recommended_model(&self.catalog, language) else {
            return;
        };
        let Some(state) = &mut self.ui.onboarding else {
            return;
        };
        if state.wizard.select_language(language.code()) {
            self.apply_setting(SettingChange::Language(language));
            self.select_setup_model(recommended);
        }
    }

    fn select_setup_model(&mut self, model: ModelId) {
        self.pending.clear();
        if self
            .loads
            .waiting_for()
            .is_some_and(|waiting| waiting != model)
        {
            self.loads.clear_wait();
            self.loading_target = None;
        }
        self.override_model = None;
        self.end_declined();
        self.apply_setting(SettingChange::SelectedModel(model));
    }

    pub(super) fn onboarding_use_clipboard(&mut self) {
        let Some(state) = &mut self.ui.onboarding else {
            return;
        };
        let mode = state.wizard.use_clipboard_instead();
        self.apply_setting(SettingChange::OutputMode(mode));
    }

    // ONB-7: saves and re-registers at once; presets needing missing
    // Typing Access are disabled, and a preset the platform does not offer
    // is not one it can register
    pub(super) fn onboarding_select_hotkey(&mut self, preset: HotkeyPreset) {
        if !self.ports.platform.hotkey_presets.contains(&preset) {
            return;
        }
        let shortcut = preset.shortcut();
        if shortcut.needs_accessibility(self.ports.platform) && !self.permissions.accessibility {
            return;
        }
        self.set_hotkey(&shortcut);
        self.read_globe_key();
    }

    pub(super) fn onboarding_view(&self) -> Option<OnboardingView> {
        let state = self.ui.onboarding.as_ref()?;
        let display = self.settings.hotkey.display(self.ports.platform.key_names);
        let env = self.onboarding_env(&display);
        Some(onboarding_view(OnboardingInputs {
            wizard: &state.wizard,
            model_unavailable: if self.model_ready() {
                None
            } else if self.load_in_flight() {
                Some("Preparing your speech model…")
            } else {
                Some("Speech model unavailable. Finish setup to retry.")
            },
            catalog: &self.catalog,
            env: &env,
            platform: self.ports.platform,
            language_query: &state.query,
            show_all_languages: state.show_all_languages,
            download: self.downloads.get(self.settings.selected_model.as_str()),
            activation: self.settings.activation_mode,
            shortcut: &self.settings.hotkey,
            globe: self.hotkeys.globe,
            history_enabled: self.settings.history_enabled,
            retention: self.settings.history_retention,
            output_mode: self.settings.output_mode,
        }))
    }
}
