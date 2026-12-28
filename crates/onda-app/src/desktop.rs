//! Private in-process interface shared by the desktop hosts. No files or
//! sockets carry transcripts. Credential entry is masked in-process and never
//! logged or serialized back from the core.
use crate::{App, Event};
use onda_domain::{
    cleanup::CleanupProvider,
    hotkey::{KeyCode, Modifier, ModifierSet, RecorderEvent},
    languages::LanguageSetting,
    models::ModelId,
};
use serde::de::value::{Error, StrDeserializer};
use uuid::Uuid;

impl Event {
    /// Whole snapshots, in delivery order. The native tray has its own menu.
    pub fn desktop_snapshot(&self) -> Option<Vec<u8>> {
        if matches!(
            self,
            Self::MenuChanged(_)
                | Self::HistoryChanged
                | Self::AppPresenceChanged { .. }
                | Self::ActivateApp
        ) {
            return None;
        }
        serde_json::to_vec(self)
            .map_err(|e| tracing::error!(%e, "desktop snapshot failed"))
            .ok()
    }
}

fn variant<'a, T: serde::Deserialize<'a>>(value: &'a str) -> Option<T> {
    T::deserialize(StrDeserializer::<Error>::new(value)).ok()
}

fn parse_recorder_key(id: &str, value: &str) -> Option<RecorderEvent> {
    let key = KeyCode::parse(id)?;
    let mut modifiers = ModifierSet::EMPTY;
    for name in value.split(',').filter(|s| !s.is_empty()) {
        let modifier = match name {
            "Control" => Modifier::Control,
            "Alt" => Modifier::Alt,
            "Shift" => Modifier::Shift,
            "Meta" => Modifier::Meta,
            _ => return None,
        };
        modifiers = modifiers.with(modifier);
    }
    Some(RecorderEvent::KeyDown { key, modifiers })
}

impl App {
    /// Route an action from the Blood application. Reject invalid identifiers
    /// and never log arguments, which can contain private text.
    pub fn desktop_command(&self, action: &str, id: &str, value: &str) -> Option<()> {
        let model = || ModelId::parse(id);
        let entry = || Uuid::parse_str(id).ok();
        let language = || LanguageSetting::parse(id);
        let provider = || CleanupProvider::from_id(id);
        let flag = || id.parse::<bool>().ok();
        match action {
            "open" => self.main_window_appeared(),
            "close" => self.main_window_closed(),
            "enter" => self.page_appeared(variant(id)?),
            "leave" => self.page_disappeared(variant(id)?),
            "toggle" => self.toggle_dictation_from_menu(),
            "cancel" => self.cancel_dictation(),
            "hide" => self.dismiss_download_overlay(),
            "setup" => self.run_setup_again(),
            "step" => self.setup_action(variant(id)?),
            "permission" => self.fix_permission(variant(id)?),
            "input" => self.select_input_device(id),
            "output" => self.set_output_mode(variant(id)?),
            "media" => self.set_pause_media(flag()?),
            "sounds" => self.set_sounds(flag()?),
            "login" => self.set_launch_at_login(flag()?),
            "login_items" => self.open_login_items(),
            "automatic_updates" => self.set_automatic_update_checks(flag()?),
            "update" => self.update_action(variant(id)?),
            "activation" => self.set_activation_mode(variant(id)?),
            "reset" => self.reset_hotkey(),
            "capture" => self.toggle_hotkey_capture(),
            "end_capture" => self.end_hotkey_capture(),
            "keyboard" => self.open_keyboard_settings(),
            "language" => self.select_language(language()?),
            "select" => self.select_model(model()?),
            "download" => self.download_and_use(model()?),
            "stop_download" => self.cancel_download(model()?),
            "remove" => self.request_delete_model(model()?),
            "confirm_model" => self.confirm_speech_alert(id.parse().ok()?),
            "dismiss_model" => self.dismiss_speech_alert(id.parse().ok()?),
            "retry_model" => self.retry_model_load(),
            "cleanup" => self.set_cleanup_enabled(flag()?),
            "providers" => self.open_providers_dialog(),
            "done" => self.close_providers_dialog(),
            "provider" => self.select_dialog_provider(provider()?),
            "model" => self.select_cleanup_model(provider()?, value),
            "refresh" => self.refresh_cleanup_models(),
            "edit_prompt" => self.open_prompt_editor(),
            "prompt" => self.prompt_edited(value),
            "restore_prompt" => self.restore_default_prompt(),
            "cancel_prompt" => self.cancel_prompt_editor(),
            "save_prompt" => self.save_prompt(),
            "api_key" => {
                self.api_key_edited(value);
                self.api_key_commit();
            }
            "recorder_key" => {
                let _ = self.recorder_event(parse_recorder_key(id, value)?);
            }
            "test" => self.test_cleanup(),
            "dismiss_test" => self.dismiss_cleanup_test_error(),
            "download_local" => self.download_local_model(),
            "cancel_local_download" => self.cancel_local_download(),
            "delete_local_model" => self.request_delete_local_model(),
            "confirm_delete_local_model" => self.confirm_delete_local_model(),
            "cancel_delete_local_model" => self.cancel_delete_local_model(),
            "add" => self.add_replacement_rule(),
            "triggers" => self.set_replacement_triggers(id, value),
            "replacement" => self.set_replacement_text(id, value),
            "delete_rule" => self.delete_replacement_rule(id),
            "history" => self.set_history_enabled(flag()?),
            "retention" => self.set_history_retention(variant(id)?),
            "audio" => self.set_history_keeps_audio(flag()?),
            "search" => self.search_history(value),
            "Copy" => self.copy_history_entry(entry()?),
            "CopyOriginal" => self.copy_history_original(entry()?),
            "PlayRecording" => self.play_history_recording(entry()?),
            "ShowRecording" => self.show_history_recording(entry()?),
            "Delete" => self.delete_history_entry(entry()?),
            "clear" => self.request_clear_history(),
            "confirm_history" => self.confirm_history_dialog(),
            "cancel_history" => self.cancel_history_dialog(),
            "dismiss_history" => self.dismiss_history_error(),
            "next" => self.onboarding_continue(),
            "back" => self.onboarding_back(),
            "abandon" => self.onboarding_closed(),
            "choose_language" => self.onboarding_select_language(language()?),
            "find_language" => self.onboarding_search_languages(value),
            "all_languages" => self.onboarding_toggle_all_languages(),
            "clipboard" => self.onboarding_use_clipboard(),
            "preset" => self.onboarding_select_hotkey(variant(id)?),
            "notice" => self.update_notice_choice(variant(id)?),
            _ => return None,
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_recorder_key_handles_combos_escape_and_invalid_inputs() {
        assert_eq!(
            parse_recorder_key("Space", "Control,Alt"),
            Some(RecorderEvent::KeyDown {
                key: KeyCode::parse("Space").unwrap(),
                modifiers: ModifierSet::EMPTY
                    .with(Modifier::Control)
                    .with(Modifier::Alt),
            })
        );
        assert_eq!(
            parse_recorder_key("Escape", ""),
            Some(RecorderEvent::KeyDown {
                key: KeyCode::parse("Escape").unwrap(),
                modifiers: ModifierSet::EMPTY,
            })
        );
        assert_eq!(parse_recorder_key("", "Control"), None);
        assert_eq!(parse_recorder_key("Space", "Bogus"), None);
    }
}
