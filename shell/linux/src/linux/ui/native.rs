//! OS integration for the Blood desktop, including secure credential entry
//! and raw hardware key codes that do not travel through a text field.
use super::{Window, recorder};
use adw::prelude::*;
use gtk::{gio, glib};
use onda_app::Event;
use std::rc::Rc;

impl Window {
    pub(super) fn desktop_command(self: &Rc<Self>, [name, id, value]: [String; 3]) {
        match name.as_str() {
            "raise" => self.core.app.app_became_active(),
            "key" => self.edit_key(),
            "edit_text" => self.edit_prompt(&value),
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
            _ => {
                self.core.app.desktop_command(&name, &id, &value);
            }
        }
    }

    fn terminal_setting(&self) {
        if let Some(desktop) = &self.desktop {
            desktop.setting(
                "TerminalPaste",
                self.core.settings.terminal_paste_shortcut(),
            );
        }
    }

    pub(super) fn route(self: &Rc<Self>, event: &Event) -> bool {
        let Some(desktop) = &self.desktop else {
            return false;
        };
        match event {
            // Preserve the native layer-shell surface and the tray. They
            // must work without focus and on compositors that forbid raising.
            Event::OverlayChanged(overlay) => {
                desktop.setting("NativeMeter", overlay);
                return false;
            }
            Event::DownloadOverlayChanged(_)
            | Event::MenuChanged(_)
            | Event::ShowAlert { .. }
            | Event::ActivateApp => return false,
            Event::GeneralChanged(_) => self.terminal_setting(),
            Event::HotkeyChanged(view) => {
                if view.listening && self.capture.borrow().is_none() {
                    let dialog = gtk::Window::builder()
                        .application(&self.application)
                        .title("Record Shortcut")
                        .default_width(400)
                        .build();
                    let controls = recorder::Controls::new();
                    controls.connect(self);
                    controls.widget.set_margin_top(20);
                    controls.widget.set_margin_bottom(20);
                    controls.widget.set_margin_start(20);
                    controls.widget.set_margin_end(20);
                    dialog.set_child(Some(&controls.widget));
                    let weak = Rc::downgrade(self);
                    dialog.connect_close_request(move |_| {
                        if let Some(owner) = weak.upgrade() {
                            owner.core.app.end_hotkey_capture();
                        }
                        glib::Propagation::Proceed
                    });
                    dialog.present();
                    self.capture.replace(Some((dialog, controls)));
                }
                self.recorder.render(self, view);
                if !view.listening
                    && let Some((dialog, _)) = self.capture.take()
                {
                    dialog.destroy();
                }
                if let Some((_, controls)) = self.capture.borrow().as_ref() {
                    controls.render(view);
                }
            }
            _ => {}
        }
        if let Some(bytes) = event.desktop_snapshot() {
            desktop.push(bytes);
        }
        !matches!(event, Event::TrayChanged(_))
    }

    fn edit_prompt(self: &Rc<Self>, text: &str) {
        let window = gtk::Window::builder()
            .application(&self.application)
            .title("Edit prompt")
            .default_width(560)
            .default_height(380)
            .modal(true)
            .build();
        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        let editor = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .left_margin(12)
            .right_margin(12)
            .top_margin(12)
            .bottom_margin(12)
            .build();
        editor.buffer().set_text(text);
        content.append(
            &gtk::ScrolledWindow::builder()
                .child(&editor)
                .vexpand(true)
                .build(),
        );
        let done = gtk::Button::with_label("Done");
        let weak = Rc::downgrade(self);
        let dialog = window.downgrade();
        done.connect_clicked(move |_| {
            if let Some(owner) = weak.upgrade() {
                let buffer = editor.buffer();
                let (start, end) = buffer.bounds();
                owner
                    .core
                    .app
                    .prompt_edited(buffer.text(&start, &end, true).to_string());
            }
            if let Some(window) = dialog.upgrade() {
                window.close();
            }
        });
        content.append(&done);
        window.set_child(Some(&content));
        window.present();
    }

    fn edit_key(self: &Rc<Self>) {
        let dialog = gtk::Window::builder()
            .application(&self.application)
            .title("Provider API key")
            .default_width(420)
            .modal(true)
            .build();
        let content = gtk::Box::new(gtk::Orientation::Vertical, 16);
        content.set_margin_start(16);
        content.set_margin_end(16);
        content.set_margin_top(16);
        content.set_margin_bottom(16);
        let key = gtk::PasswordEntry::builder()
            .activates_default(true)
            .build();
        content.append(&key);
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        for (title, remove) in [
            ("Remove Key", Some(true)),
            ("Cancel", None),
            ("Save", Some(false)),
        ] {
            let button = gtk::Button::with_label(title);
            if remove == Some(false) {
                button.add_css_class("suggested-action");
                dialog.set_default_widget(Some(&button));
            }
            let weak = Rc::downgrade(self);
            let field = key.clone();
            let window = dialog.downgrade();
            button.connect_clicked(move |_| {
                if let Some(remove) = remove
                    && let Some(owner) = weak.upgrade()
                {
                    if !remove && field.text().is_empty() {
                        return;
                    }
                    owner.core.app.api_key_edited(if remove {
                        String::new()
                    } else {
                        field.text().to_string()
                    });
                    owner.core.app.api_key_commit();
                }
                field.set_text("");
                if let Some(window) = window.upgrade() {
                    window.close();
                }
            });
            actions.append(&button);
        }
        content.append(&actions);
        dialog.set_child(Some(&content));
        dialog.present();
    }
}
