//! A passive X11 grab would swallow the entire Alt chord, including the
//! character an AltGr user intended to type. Observe edges with XI2 instead.
//! Only the configured key and a "chorded" signal leave this module.

use std::time::Duration;

use onda_app::HotkeyEvent;
use onda_domain::hotkey::{KeyCode, ModifierFlagsChange, ModifierKey, Shortcut};
use tokio::sync::watch;
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xinput::{ConnectionExt as _, Device, EventMask, XIEventMask};
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

use super::{HeldKeys, Message, send};

pub(super) fn edge(events: &async_channel::Sender<Message>, held: &HeldKeys, pressed: bool) {
    held.update(pressed);
    send(
        events,
        Message::Hotkey(HotkeyEvent::ModifierFlags(ModifierFlagsChange {
            key: ModifierKey::AltRight.into(),
            family_flag_set: pressed,
            side_flag_set: pressed,
        })),
    );
}

pub(super) fn listen(
    connection: &RustConnection,
    root: u32,
    keycode: u8,
    changes: &watch::Receiver<Option<Shortcut>>,
    events: &async_channel::Sender<Message>,
    held: &HeldKeys,
) -> anyhow::Result<()> {
    connection.xinput_xi_query_version(2, 0)?.reply()?;
    connection
        .xinput_xi_select_events(
            root,
            &[EventMask {
                deviceid: Device::ALL_MASTER.into(),
                mask: vec![XIEventMask::RAW_KEY_PRESS | XIEventMask::RAW_KEY_RELEASE],
            }],
        )?
        .check()?;
    send(events, Message::ShortcutStatus("Right Alt".into()));
    let mut down = false;
    while !changes.has_changed().unwrap_or(true) {
        while let Some(event) = connection.poll_for_event()? {
            let pressed = match event {
                Event::XinputRawKeyPress(key) if key.detail == u32::from(keycode) => true,
                Event::XinputRawKeyRelease(key) if key.detail == u32::from(keycode) => false,
                Event::XinputRawKeyPress(_) if down => {
                    send(
                        events,
                        Message::Hotkey(HotkeyEvent::KeyDown(KeyCode::UNIDENTIFIED)),
                    );
                    continue;
                }
                _ => continue,
            };
            if pressed == down {
                continue;
            }
            if pressed {
                // A modifier or ordinary key already held makes this a chord.
                let mut keys = connection.query_keymap()?.reply()?.keys;
                keys[usize::from(keycode / 8)] &= !(1 << (keycode % 8));
                if keys.iter().any(|byte| *byte != 0) {
                    continue;
                }
            }
            down = pressed;
            edge(events, held, pressed);
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    Ok(())
}
