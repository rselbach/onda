//! Lean `gio::Application` host connecting the shared core, tray, and Blood desktop.

use std::cell::RefCell;
use std::rc::Rc;

use gio::prelude::*;
use onda_app::Event;
use onda_domain::hotkey::{HeldModifiers, ModifierKey, RecorderEvent};

use super::{Message, core::Core, desktop::Desktop, tray::Command};

enum SleepInhibitor {
    Portal(String),
    Logind(gio::UnixFDList),
}

pub struct Host {
    pub core: Core,
    application: gio::Application,
    desktop: Desktop,
    tray: Option<super::tray::TrayHandle>,
    status: RefCell<String>,
    inhibit: RefCell<Option<SleepInhibitor>>,
}

impl Host {
    pub fn new(application: &gio::Application) -> anyhow::Result<Rc<Self>> {
        let (events, incoming) = async_channel::unbounded();
        let tray = super::tray::start(events.clone());
        let core = Core::new(events.clone())?;
        let desktop = Desktop::start(events)
            .ok_or_else(|| anyhow::anyhow!("Could not start Onda desktop UI"))?;
        let wayland = super::process::wayland();
        let (has_layer_shell, has_xdg_decoration) = if wayland {
            let mut layer_shell = false;
            let mut xdg_decoration = false;
            super::process::wayland_globals_match(|globals| {
                layer_shell = globals
                    .iter()
                    .any(|global| global.interface == "zwlr_layer_shell_v1" && global.version >= 1);
                xdg_decoration = globals.iter().any(|global| {
                    global.interface == "zxdg_decoration_manager_v1" && global.version >= 1
                });
                true
            });
            (layer_shell, xdg_decoration)
        } else {
            (true, true)
        };
        let using_xwayland_ui = wayland && !has_xdg_decoration && super::process::x11_available();
        let meter_supported =
            floating_overlay_supported(wayland, has_layer_shell, using_xwayland_ui);
        let window_decorations =
            window_decorations_available(wayland, has_xdg_decoration, using_xwayland_ui);
        if wayland && !has_layer_shell {
            if using_xwayland_ui {
                tracing::info!(
                    "Wayland compositor does not advertise zwlr_layer_shell_v1; using XWayland for floating overlay"
                );
            } else {
                tracing::info!(
                    "floating overlay disabled: Wayland compositor does not advertise zwlr_layer_shell_v1"
                );
            }
        }
        if wayland && !has_xdg_decoration {
            if using_xwayland_ui {
                tracing::info!(
                    "Wayland compositor does not advertise zxdg_decoration_manager_v1; using XWayland for window decorations"
                );
            } else {
                tracing::info!(
                    "Wayland compositor does not advertise zxdg_decoration_manager_v1 and XWayland is unavailable; showing in-window close controls"
                );
            }
        }
        desktop.setting("MeterSupported", meter_supported);
        desktop.setting("WindowDecorations", window_decorations);
        let this = Rc::new(Self {
            core,
            application: application.clone(),
            desktop,
            tray,
            status: RefCell::new(String::new()),
            inhibit: RefCell::new(None),
        });
        let weak = Rc::downgrade(&this);
        glib::spawn_future_local(async move {
            while let Ok(message) = incoming.recv().await {
                let Some(this) = weak.upgrade() else {
                    break;
                };
                this.event(message);
            }
        });
        this.core.with_app(|app| app.ui_ready());
        Ok(this)
    }

    pub fn present(&self) {
        self.core.with_app(|app| app.present());
    }

    pub fn status(&self) -> String {
        self.status.borrow().clone()
    }

    fn terminal_setting(&self) {
        self.desktop.setting(
            "TerminalPaste",
            self.core.settings.terminal_paste_shortcut(),
        );
    }

    fn desktop_command(&self, [name, id, value]: [String; 3]) {
        match name.as_str() {
            "start" => {}
            "raise" => self.core.with_app(|app| app.app_became_active()),
            "url" if id.starts_with("https://") => {
                if let Err(error) =
                    gio::AppInfo::launch_default_for_uri(&id, None::<&gio::AppLaunchContext>)
                {
                    tracing::warn!(%error, "could not open link");
                }
            }
            "terminal" => {
                if let Ok(enabled) = id.parse::<bool>()
                    && let Err(error) = self.core.settings.set_terminal_paste_shortcut(enabled)
                {
                    tracing::warn!(%error, "could not save terminal paste shortcut");
                }
                self.terminal_setting();
            }
            "retry_shortcut" => self.core.hotkeys.retry(),
            "recorder_alt" => {
                let (key, held) = match id.as_str() {
                    "down" => (
                        ModifierKey::AltRight,
                        HeldModifiers::only(ModifierKey::AltRight),
                    ),
                    "up" => (ModifierKey::AltRight, HeldModifiers::NONE),
                    "cancel" => (ModifierKey::AltLeft, HeldModifiers::NONE),
                    _ => return,
                };
                self.core.with_app(|app| {
                    app.recorder_event(RecorderEvent::FlagsChanged {
                        key: key.into(),
                        held,
                    });
                });
            }
            "recorder_key" => {
                if let Some(code) = super::hotkeys::resolve_recorder_key(&id) {
                    self.core.with_app(|app| {
                        let _ = app.desktop_command("recorder_key", &code, &value);
                    });
                }
            }
            _ => {
                self.core.with_app(|app| {
                    let _ = app.desktop_command(&name, &id, &value);
                });
            }
        }
    }

    fn tray(&self, command: Command) {
        match command {
            Command::ToggleWindow => self.core.with_app(|app| app.toggle_main_window()),
            Command::MenuWillOpen => self.core.with_app(|app| app.menu_will_open()),
            Command::FixPermissions => self.core.with_app(|app| app.fix_permissions()),
            Command::ToggleDictation => {
                self.core.output.held.update(false);
                self.core.with_app(|app| app.toggle_dictation_from_menu());
            }
            Command::CancelDictation => self.core.with_app(|app| app.cancel_dictation()),
            Command::DeliverLastTranscript => {
                self.core.with_app(|app| app.deliver_last_transcript());
            }
            Command::DeliverTranscript(text) => {
                self.core.with_app(|app| app.deliver_transcript(text));
            }
            Command::ShowAllHistory => self.core.with_app(|app| app.show_all_history()),
            Command::RetryFailedDictation => {
                self.core.with_app(|app| app.retry_failed_dictation());
            }
            Command::DiscardFailedDictation => {
                self.core.with_app(|app| app.discard_failed_dictation());
            }
            Command::RetryModelLoad => self.core.with_app(|app| app.retry_model_load()),
            Command::RedownloadModel => self.core.with_app(|app| app.redownload_model()),
            Command::SelectLanguage(language) => {
                self.core
                    .with_app(|app| app.select_language_from_menu(language));
            }
            Command::ChooseOtherLanguage => {
                self.core.with_app(|app| app.choose_other_language());
            }
            Command::OpenApp => self.core.with_app(|app| app.open_app()),
            Command::OpenSettings => self.core.with_app(|app| app.open_settings()),
            Command::Update(action) => self.core.with_app(|app| app.update_action(action)),
            Command::Quit => self.application.quit(),
        }
    }

    fn inhibit(&self, reason: Option<&str>) {
        match self.inhibit.borrow_mut().take() {
            Some(SleepInhibitor::Portal(handle)) => {
                if let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
                    && let Err(error) = bus.call_sync(
                        Some("org.freedesktop.portal.Desktop"),
                        &handle,
                        "org.freedesktop.portal.Request",
                        "Close",
                        None,
                        None,
                        gio::DBusCallFlags::NO_AUTO_START,
                        200,
                        gio::Cancellable::NONE,
                    )
                {
                    tracing::debug!(%error, "could not release portal sleep inhibit");
                }
            }
            Some(SleepInhibitor::Logind(fds)) => drop(fds),
            None => {}
        }
        let Some(reason) = reason else {
            return;
        };
        if let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) {
            let options = glib::VariantDict::new(None);
            options.insert("reason", reason);
            // XDP_INHIBIT_FLAG_SUSPEND (4) | XDP_INHIBIT_FLAG_IDLE (8)
            match bus.call_sync(
                Some("org.freedesktop.portal.Desktop"),
                "/org/freedesktop/portal/desktop",
                "org.freedesktop.portal.Inhibit",
                "Inhibit",
                Some(&("", 4u32 | 8u32, options).to_variant()),
                None,
                gio::DBusCallFlags::NO_AUTO_START,
                200,
                gio::Cancellable::NONE,
            ) {
                Ok(reply)
                    if reply.n_children() > 0
                        && let Some(handle) = reply.child_value(0).str().map(str::to_owned) =>
                {
                    *self.inhibit.borrow_mut() = Some(SleepInhibitor::Portal(handle));
                    return;
                }
                Ok(_) => tracing::debug!("portal inhibit reply did not include a request handle"),
                Err(error) => tracing::debug!(%error, "could not inhibit via portal"),
            }
        }
        let Ok(system) = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE) else {
            return;
        };
        match system.call_with_unix_fd_list_sync(
            Some("org.freedesktop.login1"),
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
            "Inhibit",
            Some(&("sleep:idle", "Onda", reason, "block").to_variant()),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            200,
            gio::UnixFDList::NONE,
            gio::Cancellable::NONE,
        ) {
            Ok((_, Some(fds))) if fds.length() > 0 => {
                *self.inhibit.borrow_mut() = Some(SleepInhibitor::Logind(fds));
            }
            Ok(_) => tracing::debug!("logind inhibit reply did not include a lock fd"),
            Err(error) => tracing::debug!(%error, "could not inhibit via logind"),
        }
    }

    fn send_notification(&self, title: &str, body: &str) {
        let notification = gio::Notification::new(title);
        notification.set_body(Some(body));
        self.application
            .send_notification(Some("dictation"), &notification);
    }

    fn event(&self, message: Message) {
        match message {
            Message::Desktop(args) => self.desktop_command(args),
            Message::DesktopClosed => self.application.quit(),
            Message::Tray(command) => self.tray(command),
            Message::Hotkey(event) => self.core.with_app(|app| app.on_hotkey_event(event)),
            Message::Download(update) => self.core.with_app(|app| app.download_event(update)),
            Message::DevicesChanged => self.core.with_app(|app| app.input_devices_changed()),
            Message::UpdaterChanged => self.core.with_app(|app| app.updater_changed()),
            Message::ShortcutStatus(status) => self.desktop.setting("ShortcutStatus", status),
            Message::PortalShortcut(status) => self.desktop.setting("PortalShortcut", status),
            Message::ShortcutUnavailable(reason, status) => {
                self.desktop.setting("ShortcutUnavailable", reason);
                self.core
                    .with_app(|app| app.hotkey_registration_failed(status));
            }
            Message::Notice(title, body) => self.send_notification(&title, &body),
            Message::Inhibit(reason) => self.inhibit(reason.as_deref()),
            Message::Core(event) => {
                match &event {
                    Event::TrayChanged(view) => {
                        self.status.replace(view.accessibility_label.clone());
                    }
                    Event::GeneralChanged(_) => self.terminal_setting(),
                    Event::OnboardingChanged(view)
                        if view.step == onda_domain::onboarding::OnboardingStep::Hotkey =>
                    {
                        self.core.hotkeys.show_portal_prompt();
                    }
                    Event::HotkeyPageChanged(_) => self.core.hotkeys.show_portal_prompt(),
                    _ => {}
                }
                if let Some(bytes) = event.desktop_snapshot() {
                    self.desktop.push(bytes);
                }
                match event {
                    Event::TrayChanged(view) => {
                        if let Some(tray) = &self.tray {
                            tray.set_view(view);
                        }
                    }
                    Event::MenuChanged(menu) => {
                        if let Some(tray) = &self.tray {
                            tray.set_menu(*menu);
                        }
                    }
                    Event::ShowAlert { title, message, .. } => {
                        self.send_notification(&title, &message);
                    }
                    _ => {}
                }
            }
        }
    }
}

fn floating_overlay_supported(
    wayland: bool,
    has_layer_shell: bool,
    using_xwayland_ui: bool,
) -> bool {
    !wayland || has_layer_shell || using_xwayland_ui
}

fn window_decorations_available(
    wayland: bool,
    has_xdg_decoration: bool,
    using_xwayland_ui: bool,
) -> bool {
    !wayland || has_xdg_decoration || using_xwayland_ui
}

#[cfg(test)]
mod tests {
    use super::{floating_overlay_supported, window_decorations_available};

    #[test]
    fn floating_overlay_requires_layer_shell_or_xwayland_on_wayland() {
        assert!(floating_overlay_supported(false, false, false));
        assert!(floating_overlay_supported(true, true, false));
        assert!(floating_overlay_supported(true, false, true));
        assert!(!floating_overlay_supported(true, false, false));
    }

    #[test]
    fn window_decorations_require_ssd_or_xwayland_on_wayland() {
        assert!(window_decorations_available(false, false, false));
        assert!(window_decorations_available(true, true, false));
        assert!(window_decorations_available(true, false, true));
        assert!(!window_decorations_available(true, false, false));
    }
}
