//! Linux wrapper over `onda_host::desktop::DesktopHandle`.
use super::{Message, send};
use gtk::{gio, glib, prelude::ToVariant};
use onda_host::desktop::DesktopHandle;

pub struct Desktop(DesktopHandle);

// Blood 0.0.22 doesn't publish an AT-SPI tree. Use GTK for the whole
// session when the desktop's screen reader is active at startup.
fn screen_reader_enabled() -> Option<bool> {
    gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
        .ok()?
        .call_sync(
            Some("org.a11y.Bus"),
            "/org/a11y/bus",
            "org.freedesktop.DBus.Properties",
            "Get",
            Some(&("org.a11y.Status", "ScreenReaderEnabled").to_variant()),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            200,
            gio::Cancellable::NONE,
        )
        .ok()?
        .get::<(glib::Variant,)>()?
        .0
        .get::<bool>()
}

impl Desktop {
    pub fn start(incoming: async_channel::Sender<Message>) -> Option<Self> {
        if std::env::var("GTK_A11Y").as_deref() == Ok("atspi")
            || screen_reader_enabled() == Some(true)
        {
            tracing::info!("Using GTK windows for AT-SPI");
            return None;
        }
        let cmd_tx = incoming.clone();
        let closed_tx = incoming;
        DesktopHandle::start(
            move |args| send(&cmd_tx, Message::Desktop(args)),
            move || send(&closed_tx, Message::DesktopClosed),
        )
        .map(Self)
    }

    pub fn push(&self, data: Vec<u8>) {
        self.0.push(data);
    }

    pub fn setting(&self, kind: &str, value: impl serde::Serialize) {
        self.0.setting(kind, value);
    }
}
