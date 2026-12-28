//! Linux wrapper over `onda_host::desktop::DesktopHandle`.
use super::{Message, send};
use onda_host::desktop::DesktopHandle;

pub struct Desktop(DesktopHandle);

impl Desktop {
    pub fn start(incoming: async_channel::Sender<Message>) -> Option<Self> {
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
