//! Client-managed global hotkeys over the `xx-hotkey-v1` Wayland protocol.
//!
//! Compositors that advertise `xx_hotkey_manager_v1` (such as Hyprland 0.57+)
//! bind the trigger directly, report conflicts and revocations, and deliver
//! press and release events without requiring manual compositor configuration.
//! Compositors without `xx_hotkey_manager_v1` fall back to the GlobalShortcuts
//! portal in the parent module.

pub(super) mod hold;

use std::ffi::CString;
use std::io;
use std::sync::{Arc, Mutex, mpsc};

use onda_app::HotkeyEvent;
use onda_domain::hotkey::{KeyCode, KeyNames, Modifier, Shortcut};
use rustix::event::{PollFd, PollFlags, poll};
use tokio::sync::watch;
use wayland_client::Connection;
use wayland_client::backend::protocol::{
    AllowNull, Argument, ArgumentType, Interface, Message, MessageDesc,
};
use wayland_client::backend::{Backend, ObjectData, ObjectId, WaylandError};
use wayland_client::protocol::__interfaces::WL_SEAT_INTERFACE;

use super::{HeldKeys, Taken, xkb_key_name, xkb_keysym};
use crate::linux::{Message as ShellMessage, send};

// `xx_hotkey_manager_v1.modifiers` bitflags from xx-hotkey-v1.xml.
const MOD_SHIFT: u32 = 1;
const MOD_CTRL: u32 = 2;
const MOD_ALT: u32 = 4;
const MOD_SUPER: u32 = 8;

// `xx_hotkey_v1.deny_reason` values from xx-hotkey-v1.xml.
const DENY_ALREADY_BOUND: u32 = 0;

// Request and event opcodes for `wl_display`, `wl_registry`,
// `xx_hotkey_manager_v1`, and `xx_hotkey_v1`.
const DISPLAY_GET_REGISTRY: u16 = 1;
const REGISTRY_BIND: u16 = 0;
const REGISTRY_EVENT_GLOBAL: u16 = 0;

const MANAGER_DESTROY: u16 = 0;
const MANAGER_SET_APP_ID: u16 = 1;
const MANAGER_CREATE_HOTKEY: u16 = 2;

const HOTKEY_DESTROY: u16 = 0;
const HOTKEY_SET_DESCRIPTION: u16 = 1;
const HOTKEY_SET_KEY_TRIGGER: u16 = 3;
const HOTKEY_COMMIT: u16 = 5;

const HOTKEY_EVENT_BOUND: u16 = 0;
const HOTKEY_EVENT_DENIED: u16 = 1;
const HOTKEY_EVENT_REVOKED: u16 = 2;
const HOTKEY_EVENT_TRIGGERED: u16 = 3;
const HOTKEY_EVENT_RELEASED: u16 = 4;

static XX_HOTKEY_MANAGER_V1_INTERFACE: Interface = Interface {
    name: "xx_hotkey_manager_v1",
    version: 1,
    requests: &[
        MessageDesc {
            name: "destroy",
            signature: &[],
            since: 1,
            is_destructor: true,
            child_interface: None,
            arg_interfaces: &[],
        },
        MessageDesc {
            name: "set_app_id",
            signature: &[ArgumentType::Str(AllowNull::No)],
            since: 1,
            is_destructor: false,
            child_interface: None,
            arg_interfaces: &[],
        },
        MessageDesc {
            name: "create_hotkey",
            signature: &[ArgumentType::NewId],
            since: 1,
            is_destructor: false,
            child_interface: Some(&XX_HOTKEY_V1_INTERFACE),
            arg_interfaces: &[],
        },
    ],
    events: &[],
    c_ptr: None,
};

static XX_HOTKEY_V1_INTERFACE: Interface = Interface {
    name: "xx_hotkey_v1",
    version: 1,
    requests: &[
        MessageDesc {
            name: "destroy",
            signature: &[],
            since: 1,
            is_destructor: true,
            child_interface: None,
            arg_interfaces: &[],
        },
        MessageDesc {
            name: "set_description",
            signature: &[ArgumentType::Str(AllowNull::No)],
            since: 1,
            is_destructor: false,
            child_interface: None,
            arg_interfaces: &[],
        },
        MessageDesc {
            name: "set_seat",
            signature: &[ArgumentType::Object(AllowNull::Yes)],
            since: 1,
            is_destructor: false,
            child_interface: None,
            arg_interfaces: &[&WL_SEAT_INTERFACE],
        },
        MessageDesc {
            name: "set_key_trigger",
            signature: &[ArgumentType::Uint, ArgumentType::Uint],
            since: 1,
            is_destructor: false,
            child_interface: None,
            arg_interfaces: &[],
        },
        MessageDesc {
            name: "set_button_trigger",
            signature: &[ArgumentType::Uint, ArgumentType::Uint],
            since: 1,
            is_destructor: false,
            child_interface: None,
            arg_interfaces: &[],
        },
        MessageDesc {
            name: "commit",
            signature: &[],
            since: 1,
            is_destructor: false,
            child_interface: None,
            arg_interfaces: &[],
        },
    ],
    events: &[
        MessageDesc {
            name: "bound",
            signature: &[],
            since: 1,
            is_destructor: false,
            child_interface: None,
            arg_interfaces: &[],
        },
        MessageDesc {
            name: "denied",
            signature: &[ArgumentType::Uint, ArgumentType::Str(AllowNull::No)],
            since: 1,
            is_destructor: false,
            child_interface: None,
            arg_interfaces: &[],
        },
        MessageDesc {
            name: "revoked",
            signature: &[ArgumentType::Str(AllowNull::No)],
            since: 1,
            is_destructor: false,
            child_interface: None,
            arg_interfaces: &[],
        },
        MessageDesc {
            name: "triggered",
            signature: &[ArgumentType::Uint, ArgumentType::Uint],
            since: 1,
            is_destructor: false,
            child_interface: None,
            arg_interfaces: &[],
        },
        MessageDesc {
            name: "released",
            signature: &[ArgumentType::Uint, ArgumentType::Uint],
            since: 1,
            is_destructor: false,
            child_interface: None,
            arg_interfaces: &[],
        },
    ],
    c_ptr: None,
};

pub(super) enum Outcome {
    /// The compositor does not advertise `xx_hotkey_manager_v1`; try the portal.
    Unsupported,
    /// The shortcut ran until `changes` updated or closed.
    Done,
}

#[derive(Debug, PartialEq, Eq)]
enum Signal {
    Bound,
    Denied { reason: u32, message: String },
    Revoked { message: String },
    Triggered,
    Released,
    RightAlt(bool),
    Chord,
    Reloaded,
}

struct RegistryData {
    manager_global: Mutex<Option<u32>>,
}

impl ObjectData for RegistryData {
    fn event(
        self: Arc<Self>,
        _backend: &Backend,
        msg: Message<ObjectId, std::os::fd::OwnedFd>,
    ) -> Option<Arc<dyn ObjectData>> {
        if msg.opcode == REGISTRY_EVENT_GLOBAL
            && let [
                Argument::Uint(name),
                Argument::Str(Some(interface)),
                Argument::Uint(version),
            ] = msg.args.as_slice()
            && interface.to_bytes() == XX_HOTKEY_MANAGER_V1_INTERFACE.name.as_bytes()
            && *version >= 1
        {
            let mut slot = self
                .manager_global
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if slot.is_none() {
                *slot = Some(*name);
            }
        }
        None
    }

    fn destroyed(&self, _object_id: ObjectId) {}
}

struct NoopData;

impl ObjectData for NoopData {
    fn event(
        self: Arc<Self>,
        _backend: &Backend,
        _msg: Message<ObjectId, std::os::fd::OwnedFd>,
    ) -> Option<Arc<dyn ObjectData>> {
        None
    }

    fn destroyed(&self, _object_id: ObjectId) {}
}

struct HotkeyData(mpsc::Sender<Signal>);

impl ObjectData for HotkeyData {
    fn event(
        self: Arc<Self>,
        _backend: &Backend,
        msg: Message<ObjectId, std::os::fd::OwnedFd>,
    ) -> Option<Arc<dyn ObjectData>> {
        let signal = match msg.opcode {
            HOTKEY_EVENT_BOUND => Some(Signal::Bound),
            HOTKEY_EVENT_DENIED => match msg.args.as_slice() {
                [Argument::Uint(reason), Argument::Str(message)] => Some(Signal::Denied {
                    reason: *reason,
                    message: decode_string(message.as_deref()),
                }),
                _ => None,
            },
            HOTKEY_EVENT_REVOKED => match msg.args.as_slice() {
                [Argument::Str(message)] => Some(Signal::Revoked {
                    message: decode_string(message.as_deref()),
                }),
                _ => None,
            },
            HOTKEY_EVENT_TRIGGERED => Some(Signal::Triggered),
            HOTKEY_EVENT_RELEASED => Some(Signal::Released),
            _ => None,
        };
        if let Some(signal) = signal {
            let _ = self.0.send(signal);
        }
        None
    }

    fn destroyed(&self, _object_id: ObjectId) {}
}

fn decode_string(value: Option<&CString>) -> String {
    value
        .map(|text| text.to_string_lossy().into_owned())
        .unwrap_or_default()
}

struct BindingGuard {
    connection: Connection,
    manager: ObjectId,
    hotkey: ObjectId,
    watcher: tokio::task::JoinHandle<()>,
}

impl Drop for BindingGuard {
    fn drop(&mut self) {
        self.watcher.abort();
        let backend = self.connection.backend();
        let _ = backend.send_request(
            Message {
                sender_id: self.hotkey.clone(),
                opcode: HOTKEY_DESTROY,
                args: Default::default(),
            },
            None,
            None,
        );
        let _ = backend.send_request(
            Message {
                sender_id: self.manager.clone(),
                opcode: MANAGER_DESTROY,
                args: Default::default(),
            },
            None,
            None,
        );
        let _ = self.connection.flush();
    }
}

pub(super) fn trigger(shortcut: &Shortcut) -> anyhow::Result<(u32, u32)> {
    super::check_shortcut(shortcut)?;
    let keysym = xkb_keysym(shortcut.key().as_str())?;
    let mut modifiers = 0u32;
    for (modifier, bit) in [
        (Modifier::Shift, MOD_SHIFT),
        (Modifier::Control, MOD_CTRL),
        (Modifier::Alt, MOD_ALT),
        (Modifier::Meta, MOD_SUPER),
    ] {
        if shortcut.modifiers().contains(modifier) {
            modifiers |= bit;
        }
    }
    Ok((keysym, modifiers))
}

pub(super) fn run(
    runtime: &tokio::runtime::Handle,
    shortcut: &Shortcut,
    changes: &mut watch::Receiver<Option<Shortcut>>,
    events: &async_channel::Sender<ShellMessage>,
    held: &HeldKeys,
) -> anyhow::Result<Outcome> {
    let Ok(connection) = Connection::connect_to_env() else {
        return Ok(Outcome::Unsupported);
    };
    match run_on(runtime, connection, shortcut, changes, events, held) {
        Err(error) => {
            if let Some(taken) = error.downcast_ref::<Taken>() {
                let hyprland_desc = hyprland_conflict_description(shortcut);
                if let Some(detail) = enrich_taken_detail(taken.detail(), hyprland_desc.as_deref())
                {
                    return Err(anyhow::Error::new(Taken(Some(detail))));
                }
            }
            Err(error)
        }
        ok => ok,
    }
}

fn hyprland_modmask(shortcut: &Shortcut) -> u32 {
    let mut mask = 0u32;
    for (modifier, bit) in [
        (Modifier::Shift, 1u32 << 0),
        (Modifier::Control, 1u32 << 2),
        (Modifier::Alt, 1u32 << 3),
        (Modifier::Meta, 1u32 << 6),
    ] {
        if shortcut.modifiers().contains(modifier) {
            mask |= bit;
        }
    }
    mask
}

#[derive(serde::Deserialize)]
struct HyprlandBind {
    modmask: u32,
    key: String,
    #[serde(default)]
    keycode: u32,
    #[serde(default)]
    description: String,
    #[serde(default)]
    submap: String,
    #[serde(default)]
    release: bool,
}

fn parse_hyprland_conflict(json: &[u8], shortcut: &Shortcut) -> Option<String> {
    let binds: Vec<HyprlandBind> = serde_json::from_slice(json).ok()?;
    conflict(&binds, shortcut)
}

fn conflict(binds: &[HyprlandBind], shortcut: &Shortcut) -> Option<String> {
    let want_modmask = hyprland_modmask(shortcut);
    let want_key = xkb_key_name(shortcut.key().as_str()).ok()?;
    let mut release_fallback = None;
    for bind in binds {
        if !bind.submap.is_empty() {
            continue;
        }
        if shortcut.is_lone_modifier()
            && matches!(bind.modmask, 0 | 8)
            && (bind.key.eq_ignore_ascii_case("Alt_R") || bind.keycode == 108)
        {
            let desc = bind.description.trim();
            return Some(
                if desc.is_empty() {
                    "Hyprland binding"
                } else {
                    desc
                }
                .to_owned(),
            );
        }
        if bind.modmask != want_modmask || !bind.key.eq_ignore_ascii_case(&want_key) {
            continue;
        }
        let desc = bind.description.trim();
        if desc.is_empty() {
            continue;
        }
        if !bind.release {
            return Some(desc.to_owned());
        }
        if release_fallback.is_none() {
            release_fallback = Some(desc.to_owned());
        }
    }
    release_fallback
}

fn hyprland_conflict_description(shortcut: &Shortcut) -> Option<String> {
    let running_hyprland =
        std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some_and(|value| !value.is_empty());
    if !running_hyprland || !crate::linux::process::available("hyprctl") {
        return None;
    }
    let output = crate::linux::process::run_for(
        "hyprctl",
        &["binds", "-j"],
        &[],
        std::time::Duration::from_secs(1),
    )
    .ok()?;
    parse_hyprland_conflict(&output, shortcut)
}

fn enrich_taken_detail(compositor: Option<&str>, hyprland_desc: Option<&str>) -> Option<String> {
    let desc = hyprland_desc
        .map(str::trim)
        .filter(|text| !text.is_empty())?;
    if compositor.is_some_and(|detail| detail.contains(desc)) {
        return None;
    }
    Some(format!("\"{desc}\" already uses it"))
}

fn run_on(
    runtime: &tokio::runtime::Handle,
    connection: Connection,
    shortcut: &Shortcut,
    changes: &mut watch::Receiver<Option<Shortcut>>,
    events: &async_channel::Sender<ShellMessage>,
    held: &HeldKeys,
) -> anyhow::Result<Outcome> {
    let backend = connection.backend();
    let registry_data = Arc::new(RegistryData {
        manager_global: Mutex::new(None),
    });
    let registry = backend.send_request(
        Message {
            sender_id: backend.display_id(),
            opcode: DISPLAY_GET_REGISTRY,
            args: [Argument::NewId(ObjectId::null())].into_iter().collect(),
        },
        Some(registry_data.clone()),
        None,
    )?;
    if connection.roundtrip().is_err() {
        return Ok(Outcome::Unsupported);
    }
    let manager_global = *registry_data
        .manager_global
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(global_name) = manager_global else {
        return Ok(Outcome::Unsupported);
    };
    if changes.has_changed().unwrap_or(true) {
        return Ok(Outcome::Done);
    }

    let (keysym, modifiers) = trigger(shortcut)?;

    let manager = backend.send_request(
        Message {
            sender_id: registry,
            opcode: REGISTRY_BIND,
            args: [
                Argument::Uint(global_name),
                Argument::Str(Some(Box::new(CString::new(
                    XX_HOTKEY_MANAGER_V1_INTERFACE.name,
                )?))),
                Argument::Uint(1),
                Argument::NewId(ObjectId::null()),
            ]
            .into_iter()
            .collect(),
        },
        Some(Arc::new(NoopData)),
        Some((&XX_HOTKEY_MANAGER_V1_INTERFACE, 1)),
    )?;
    backend.send_request(
        Message {
            sender_id: manager.clone(),
            opcode: MANAGER_SET_APP_ID,
            args: [Argument::Str(Some(Box::new(CString::new(
                crate::linux::APP_ID,
            )?)))]
            .into_iter()
            .collect(),
        },
        None,
        None,
    )?;
    let (signal_tx, signal_rx) = mpsc::channel();
    let hotkey = backend.send_request(
        Message {
            sender_id: manager.clone(),
            opcode: MANAGER_CREATE_HOTKEY,
            args: [Argument::NewId(ObjectId::null())].into_iter().collect(),
        },
        Some(Arc::new(HotkeyData(signal_tx))),
        Some((&XX_HOTKEY_V1_INTERFACE, 1)),
    )?;

    let (wake_rx, wake_tx) = io::pipe()?;
    let mut watch_changes = changes.clone();
    let watcher = runtime.spawn(async move {
        let _ = watch_changes.changed().await;
        drop(wake_tx);
    });
    let _guard = BindingGuard {
        connection: connection.clone(),
        manager,
        hotkey: hotkey.clone(),
        watcher,
    };

    backend.send_request(
        Message {
            sender_id: hotkey.clone(),
            opcode: HOTKEY_SET_DESCRIPTION,
            args: [Argument::Str(Some(Box::new(CString::new(
                "Dictate with Onda",
            )?)))]
            .into_iter()
            .collect(),
        },
        None,
        None,
    )?;
    backend.send_request(
        Message {
            sender_id: hotkey.clone(),
            opcode: HOTKEY_SET_KEY_TRIGGER,
            args: [Argument::Uint(keysym), Argument::Uint(modifiers)]
                .into_iter()
                .collect(),
        },
        None,
        None,
    )?;
    backend.send_request(
        Message {
            sender_id: hotkey,
            opcode: HOTKEY_COMMIT,
            args: Default::default(),
        },
        None,
        None,
    )?;
    let _ = connection.flush();

    let mut binding = None;
    match next_signal(&connection, &wake_rx, &signal_rx, changes, None)? {
        None => return Ok(Outcome::Done),
        Some(Signal::Bound) => {
            if shortcut.is_lone_modifier() && hold::available() {
                binding = Some(hold::Binding::install(shortcut)?);
            }
            send(
                events,
                ShellMessage::ShortcutStatus(shortcut.display(&KeyNames::LINUX)),
            );
        }
        Some(Signal::Denied { reason, message }) => {
            if reason == DENY_ALREADY_BOUND {
                return Err(anyhow::Error::new(Taken(
                    (!message.is_empty()).then_some(message),
                )));
            }
            anyhow::bail!(
                "{}",
                if message.is_empty() {
                    "the desktop refused the shortcut"
                } else {
                    &message
                }
            );
        }
        Some(Signal::Revoked { message }) => {
            anyhow::bail!(
                "{}",
                if message.is_empty() {
                    "desktop revoked the shortcut"
                } else {
                    &message
                }
            );
        }
        Some(_) => {
            anyhow::bail!("unexpected hotkey event before binding succeeded");
        }
    }

    deliver(events, held, binding.is_some(), || {
        next_signal(&connection, &wake_rx, &signal_rx, changes, binding.as_mut())
    })
}

fn deliver(
    events: &async_channel::Sender<ShellMessage>,
    held: &HeldKeys,
    have_edges: bool,
    mut next: impl FnMut() -> anyhow::Result<Option<Signal>>,
) -> anyhow::Result<Outcome> {
    let mut down = false;
    loop {
        let signal = next();
        if down
            && matches!(
                signal,
                Err(_)
                    | Ok(Some(
                        Signal::Chord | Signal::Reloaded | Signal::Revoked { .. }
                    ))
            )
        {
            send(
                events,
                ShellMessage::Hotkey(HotkeyEvent::KeyDown(KeyCode::UNIDENTIFIED)),
            );
            super::right_alt::edge(events, held, false);
            down = false;
        }
        match signal {
            // A config reload destroys the Lua state. The worker will
            // re-register the unchanged shortcut and check for conflicts.
            Ok(None | Some(Signal::Reloaded)) => return Ok(Outcome::Done),
            Ok(Some(Signal::RightAlt(pressed))) => {
                if pressed != down {
                    down = pressed;
                    super::right_alt::edge(events, held, pressed);
                }
            }
            Ok(Some(Signal::Chord)) => {}
            // Never deliver a second gesture from the tap on release.
            Ok(Some(Signal::Triggered | Signal::Released)) if have_edges => {}
            Ok(Some(Signal::Triggered)) => {
                held.update(true);
                send(events, ShellMessage::Hotkey(HotkeyEvent::ComboDown));
            }
            Ok(Some(Signal::Released)) => {
                held.update(false);
                send(events, ShellMessage::Hotkey(HotkeyEvent::ComboUp));
            }
            Ok(Some(Signal::Revoked { message })) => {
                held.update(false);
                send(events, ShellMessage::Hotkey(HotkeyEvent::Cancel));
                anyhow::bail!(
                    "{}",
                    if message.is_empty() {
                        "desktop revoked the shortcut"
                    } else {
                        &message
                    }
                );
            }
            Ok(Some(Signal::Bound | Signal::Denied { .. })) => {}
            Err(error) => {
                held.update(false);
                send(events, ShellMessage::Hotkey(HotkeyEvent::Cancel));
                return Err(error);
            }
        }
    }
}

fn next_signal(
    connection: &Connection,
    wake_rx: &io::PipeReader,
    signals: &mpsc::Receiver<Signal>,
    changes: &watch::Receiver<Option<Shortcut>>,
    mut binding: Option<&mut hold::Binding>,
) -> anyhow::Result<Option<Signal>> {
    loop {
        if let Ok(signal) = signals.try_recv() {
            return Ok(Some(signal));
        }
        if changes.has_changed().unwrap_or(true) {
            return Ok(None);
        }
        if let Some(binding) = binding.as_deref_mut()
            && let Some(signal) = binding.next()?
        {
            return Ok(Some(signal));
        }
        let flush_error = match connection.flush() {
            Ok(()) => None,
            Err(WaylandError::Io(err)) if err.kind() == io::ErrorKind::WouldBlock => None,
            Err(err) => Some(err),
        };
        let Some(guard) = connection.prepare_read() else {
            if let Ok(signal) = signals.try_recv() {
                return Ok(Some(signal));
            }
            if let Some(err) = flush_error {
                return Err(err.into());
            }
            std::thread::yield_now();
            continue;
        };
        let mut fds = vec![
            PollFd::new(connection, PollFlags::IN),
            PollFd::new(wake_rx, PollFlags::IN),
        ];
        if let Some(binding) = binding.as_ref() {
            fds.push(PollFd::new(binding.socket(), PollFlags::IN));
        }
        match poll(&mut fds, None) {
            Ok(_) => {}
            Err(err) if err == rustix::io::Errno::INTR => {
                drop(guard);
                continue;
            }
            Err(err) => {
                drop(guard);
                return Err(io::Error::from(err).into());
            }
        }
        let wake_ready = !fds[1].revents().is_empty();
        if wake_ready && changes.has_changed().unwrap_or(true) {
            drop(guard);
            return Ok(None);
        }
        if !fds[0].revents().is_empty() {
            match guard.read() {
                Ok(_) => {}
                Err(WaylandError::Io(err)) if err.kind() == io::ErrorKind::WouldBlock => {}
                Err(err) => {
                    // A compositor may close the connection right after sending
                    // a `denied` or `revoked` event; surface that event first.
                    if let Ok(signal) = signals.try_recv() {
                        return Ok(Some(signal));
                    }
                    return Err(err.into());
                }
            }
        } else {
            drop(guard);
        }
        if let Ok(signal) = signals.try_recv() {
            return Ok(Some(signal));
        }
        if let Some(err) = flush_error {
            return Err(err.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::thread;

    use onda_domain::hotkey::{KeyCode, Modifier, ModifierSet, Shortcut};
    use onda_domain::platform::Platform;

    use super::*;

    fn wl_string(text: &str) -> Vec<u8> {
        let mut bytes = text.as_bytes().to_vec();
        bytes.push(0);
        let len = bytes.len() as u32;
        while !bytes.len().is_multiple_of(4) {
            bytes.push(0);
        }
        let mut out = len.to_ne_bytes().to_vec();
        out.extend_from_slice(&bytes);
        out
    }

    fn wl_msg(object_id: u32, opcode: u16, payload: &[u8]) -> Vec<u8> {
        let size = (8 + payload.len()) as u16;
        let mut out = Vec::with_capacity(usize::from(size));
        out.extend_from_slice(&object_id.to_ne_bytes());
        out.extend_from_slice(&opcode.to_ne_bytes());
        out.extend_from_slice(&size.to_ne_bytes());
        out.extend_from_slice(payload);
        out
    }

    fn read_msg(stream: &mut UnixStream) -> Option<(u32, u16, Vec<u8>)> {
        let mut header = [0u8; 8];
        if stream.read_exact(&mut header).is_err() {
            return None;
        }
        let object_id = u32::from_ne_bytes(header[0..4].try_into().unwrap());
        let opcode = u16::from_ne_bytes(header[4..6].try_into().unwrap());
        let size = u16::from_ne_bytes(header[6..8].try_into().unwrap()) as usize;
        let mut payload = vec![0u8; size.saturating_sub(8)];
        if !payload.is_empty() && stream.read_exact(&mut payload).is_err() {
            return None;
        }
        Some((object_id, opcode, payload))
    }

    fn decode_wl_string(payload: &[u8]) -> String {
        let len = u32::from_ne_bytes(payload[0..4].try_into().unwrap()) as usize;
        String::from_utf8(payload[4..4 + len - 1].to_vec()).unwrap()
    }

    fn test_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap()
    }

    #[test]
    fn every_preset_linux_offers_maps_to_xx_hotkey_trigger() {
        let got: Vec<(u32, u32)> = Platform::linux()
            .hotkey_presets
            .iter()
            .map(|preset| trigger(&preset.shortcut()).expect("valid trigger"))
            .collect();
        assert_eq!(
            got,
            [
                (0x0020, MOD_CTRL | MOD_ALT),
                (0xffea, 0),
                (0x0020, MOD_ALT | MOD_SUPER),
                (0x0020, MOD_CTRL | MOD_SUPER),
            ]
        );
    }

    #[test]
    fn falls_back_when_compositor_lacks_xx_hotkey_manager() {
        let (client_sock, mut server_sock) = UnixStream::pair().unwrap();
        let server = thread::spawn(move || {
            let (obj, op, payload) = read_msg(&mut server_sock).unwrap();
            assert_eq!((obj, op), (1, DISPLAY_GET_REGISTRY));
            let registry_id = u32::from_ne_bytes(payload[0..4].try_into().unwrap());
            let (obj, op, payload) = read_msg(&mut server_sock).unwrap();
            assert_eq!((obj, op), (1, 0)); // wl_display.sync
            let callback_id = u32::from_ne_bytes(payload[0..4].try_into().unwrap());
            let mut global = 1u32.to_ne_bytes().to_vec();
            global.extend_from_slice(&wl_string("wl_compositor"));
            global.extend_from_slice(&6u32.to_ne_bytes());
            server_sock
                .write_all(&wl_msg(registry_id, REGISTRY_EVENT_GLOBAL, &global))
                .unwrap();
            server_sock
                .write_all(&wl_msg(callback_id, 0, &0u32.to_ne_bytes()))
                .unwrap();
        });

        let runtime = test_runtime();
        let (_tx, mut changes) = watch::channel(Some(Shortcut::CONTROL_ALT_SPACE));
        let (events, _rx) = async_channel::unbounded();
        let held = HeldKeys::default();
        let connection = Connection::from_socket(client_sock).unwrap();
        let outcome = run_on(
            runtime.handle(),
            connection,
            &Shortcut::CONTROL_ALT_SPACE,
            &mut changes,
            &events,
            &held,
        )
        .unwrap();
        assert!(matches!(outcome, Outcome::Unsupported));
        server.join().unwrap();
    }

    #[test]
    fn binds_delivers_press_and_release_and_destroys_on_change() {
        let (client_sock, mut server_sock) = UnixStream::pair().unwrap();
        let server = thread::spawn(move || {
            let (_obj, op, payload) = read_msg(&mut server_sock).unwrap();
            assert_eq!(op, DISPLAY_GET_REGISTRY);
            let registry_id = u32::from_ne_bytes(payload[0..4].try_into().unwrap());
            let (_obj, op, payload) = read_msg(&mut server_sock).unwrap();
            assert_eq!(op, 0); // sync
            let callback_id = u32::from_ne_bytes(payload[0..4].try_into().unwrap());

            let mut global = 42u32.to_ne_bytes().to_vec();
            global.extend_from_slice(&wl_string("xx_hotkey_manager_v1"));
            global.extend_from_slice(&1u32.to_ne_bytes());
            server_sock
                .write_all(&wl_msg(registry_id, REGISTRY_EVENT_GLOBAL, &global))
                .unwrap();
            server_sock
                .write_all(&wl_msg(callback_id, 0, &0u32.to_ne_bytes()))
                .unwrap();

            let (obj, op, payload) = read_msg(&mut server_sock).unwrap();
            assert_eq!((obj, op), (registry_id, REGISTRY_BIND));
            let global_name = u32::from_ne_bytes(payload[0..4].try_into().unwrap());
            assert_eq!(global_name, 42);
            let manager_id = u32::from_ne_bytes(payload[payload.len() - 4..].try_into().unwrap());

            let (obj, op, payload) = read_msg(&mut server_sock).unwrap();
            assert_eq!((obj, op), (manager_id, MANAGER_SET_APP_ID));
            assert_eq!(decode_wl_string(&payload), crate::linux::APP_ID);

            let (obj, op, payload) = read_msg(&mut server_sock).unwrap();
            assert_eq!((obj, op), (manager_id, MANAGER_CREATE_HOTKEY));
            let hotkey_id = u32::from_ne_bytes(payload[0..4].try_into().unwrap());

            let (obj, op, payload) = read_msg(&mut server_sock).unwrap();
            assert_eq!((obj, op), (hotkey_id, HOTKEY_SET_DESCRIPTION));
            assert_eq!(decode_wl_string(&payload), "Dictate with Onda");

            let (obj, op, payload) = read_msg(&mut server_sock).unwrap();
            assert_eq!((obj, op), (hotkey_id, HOTKEY_SET_KEY_TRIGGER));
            let keysym = u32::from_ne_bytes(payload[0..4].try_into().unwrap());
            let mods = u32::from_ne_bytes(payload[4..8].try_into().unwrap());
            assert_eq!((keysym, mods), (0x0020, MOD_CTRL | MOD_ALT));

            let (obj, op, _) = read_msg(&mut server_sock).unwrap();
            assert_eq!((obj, op), (hotkey_id, HOTKEY_COMMIT));

            server_sock
                .write_all(&wl_msg(hotkey_id, HOTKEY_EVENT_BOUND, &[]))
                .unwrap();
            let mut input_event = 1u32.to_ne_bytes().to_vec();
            input_event.extend_from_slice(&100u32.to_ne_bytes());
            server_sock
                .write_all(&wl_msg(hotkey_id, HOTKEY_EVENT_TRIGGERED, &input_event))
                .unwrap();
            server_sock
                .write_all(&wl_msg(hotkey_id, HOTKEY_EVENT_RELEASED, &input_event))
                .unwrap();

            let mut destroyed = Vec::new();
            while let Some((obj, op, _)) = read_msg(&mut server_sock) {
                destroyed.push((obj, op));
                if destroyed.len() == 2 {
                    break;
                }
            }
            assert_eq!(
                destroyed,
                [(hotkey_id, HOTKEY_DESTROY), (manager_id, MANAGER_DESTROY)]
            );
        });

        let runtime = test_runtime();
        let (tx, mut changes) = watch::channel(Some(Shortcut::CONTROL_ALT_SPACE));
        let (events, rx) = async_channel::unbounded();
        let held = HeldKeys::default();
        let connection = Connection::from_socket(client_sock).unwrap();

        let observer = thread::spawn(move || {
            match rx.recv_blocking().unwrap() {
                ShellMessage::ShortcutStatus(status) => {
                    assert_eq!(status, "Ctrl+Alt+Space");
                }
                _ => panic!("expected ShortcutStatus"),
            }
            match rx.recv_blocking().unwrap() {
                ShellMessage::Hotkey(HotkeyEvent::ComboDown) => {}
                _ => panic!("expected ComboDown"),
            }
            match rx.recv_blocking().unwrap() {
                ShellMessage::Hotkey(HotkeyEvent::ComboUp) => {}
                _ => panic!("expected ComboUp"),
            }
            tx.send(None).unwrap();
        });

        let outcome = run_on(
            runtime.handle(),
            connection,
            &Shortcut::CONTROL_ALT_SPACE,
            &mut changes,
            &events,
            &held,
        )
        .unwrap();
        assert!(matches!(outcome, Outcome::Done));
        observer.join().unwrap();
        server.join().unwrap();
    }

    #[test]
    fn reports_already_bound_denial_as_taken_with_compositor_detail() {
        let (client_sock, mut server_sock) = UnixStream::pair().unwrap();
        let server = thread::spawn(move || {
            let (_obj, _, payload) = read_msg(&mut server_sock).unwrap();
            let registry_id = u32::from_ne_bytes(payload[0..4].try_into().unwrap());
            let (_obj, _, payload) = read_msg(&mut server_sock).unwrap();
            let callback_id = u32::from_ne_bytes(payload[0..4].try_into().unwrap());
            let mut global = 7u32.to_ne_bytes().to_vec();
            global.extend_from_slice(&wl_string("xx_hotkey_manager_v1"));
            global.extend_from_slice(&1u32.to_ne_bytes());
            server_sock
                .write_all(&wl_msg(registry_id, REGISTRY_EVENT_GLOBAL, &global))
                .unwrap();
            server_sock
                .write_all(&wl_msg(callback_id, 0, &0u32.to_ne_bytes()))
                .unwrap();

            let _bind = read_msg(&mut server_sock).unwrap();
            let _app_id = read_msg(&mut server_sock).unwrap();
            let (_, _, payload) = read_msg(&mut server_sock).unwrap();
            let hotkey_id = u32::from_ne_bytes(payload[0..4].try_into().unwrap());
            let _desc = read_msg(&mut server_sock).unwrap();
            let _trigger = read_msg(&mut server_sock).unwrap();
            let _commit = read_msg(&mut server_sock).unwrap();

            let mut denied = DENY_ALREADY_BOUND.to_ne_bytes().to_vec();
            denied.extend_from_slice(&wl_string(
                "the trigger is reserved by a compositor keybind (Superwhisper: toggle)",
            ));
            server_sock
                .write_all(&wl_msg(hotkey_id, HOTKEY_EVENT_DENIED, &denied))
                .unwrap();
            // Drain client cleanup until disconnect.
            while read_msg(&mut server_sock).is_some() {}
        });

        let runtime = test_runtime();
        let (_tx, mut changes) = watch::channel(Some(Shortcut::CONTROL_ALT_SPACE));
        let (events, _rx) = async_channel::unbounded();
        let held = HeldKeys::default();
        let connection = Connection::from_socket(client_sock).unwrap();
        let error = run_on(
            runtime.handle(),
            connection,
            &Shortcut::CONTROL_ALT_SPACE,
            &mut changes,
            &events,
            &held,
        )
        .err()
        .expect("denied commit must return an error");
        assert!(error.is::<Taken>(), "already_bound must classify as Taken");
        assert_eq!(
            error.to_string(),
            "the trigger is reserved by a compositor keybind (Superwhisper: toggle)"
        );
        server.join().unwrap();
    }

    #[test]
    fn cancels_dictation_and_errors_when_compositor_revokes_hotkey() {
        let (client_sock, mut server_sock) = UnixStream::pair().unwrap();
        let server = thread::spawn(move || {
            let (_obj, _, payload) = read_msg(&mut server_sock).unwrap();
            let registry_id = u32::from_ne_bytes(payload[0..4].try_into().unwrap());
            let (_obj, _, payload) = read_msg(&mut server_sock).unwrap();
            let callback_id = u32::from_ne_bytes(payload[0..4].try_into().unwrap());
            let mut global = 9u32.to_ne_bytes().to_vec();
            global.extend_from_slice(&wl_string("xx_hotkey_manager_v1"));
            global.extend_from_slice(&1u32.to_ne_bytes());
            server_sock
                .write_all(&wl_msg(registry_id, REGISTRY_EVENT_GLOBAL, &global))
                .unwrap();
            server_sock
                .write_all(&wl_msg(callback_id, 0, &0u32.to_ne_bytes()))
                .unwrap();

            let _bind = read_msg(&mut server_sock).unwrap();
            let _app_id = read_msg(&mut server_sock).unwrap();
            let (_, _, payload) = read_msg(&mut server_sock).unwrap();
            let hotkey_id = u32::from_ne_bytes(payload[0..4].try_into().unwrap());
            let _desc = read_msg(&mut server_sock).unwrap();
            let _trigger = read_msg(&mut server_sock).unwrap();
            let _commit = read_msg(&mut server_sock).unwrap();

            server_sock
                .write_all(&wl_msg(hotkey_id, HOTKEY_EVENT_BOUND, &[]))
                .unwrap();
            server_sock
                .write_all(&wl_msg(
                    hotkey_id,
                    HOTKEY_EVENT_REVOKED,
                    &wl_string("the trigger is now reserved by a compositor keybind"),
                ))
                .unwrap();
            // Even if the peer closes immediately after sending revoked,
            // the client must still surface the revocation message.
        });

        let runtime = test_runtime();
        let shortcut = Shortcut::new(
            KeyCode::parse("KeyX").unwrap(),
            ModifierSet::EMPTY
                .with(Modifier::Control)
                .with(Modifier::Alt),
        )
        .unwrap();
        let (_tx, mut changes) = watch::channel(Some(shortcut.clone()));
        let (events, rx) = async_channel::unbounded();
        let held = HeldKeys::default();
        let connection = Connection::from_socket(client_sock).unwrap();
        let error = run_on(
            runtime.handle(),
            connection,
            &shortcut,
            &mut changes,
            &events,
            &held,
        )
        .err()
        .expect("revocation must return an error");
        assert_eq!(
            error.to_string(),
            "the trigger is now reserved by a compositor keybind"
        );
        assert!(matches!(
            rx.try_recv().unwrap(),
            ShellMessage::ShortcutStatus(status) if status == "Ctrl+Alt+X"
        ));
        assert!(matches!(
            rx.try_recv().unwrap(),
            ShellMessage::Hotkey(HotkeyEvent::Cancel)
        ));
        server.join().unwrap();
    }

    #[test]
    fn hyprland_hold_delivers_one_gesture_even_with_a_wayland_tap() {
        let (events, rx) = async_channel::unbounded();
        let held = HeldKeys::default();
        for end in [Signal::RightAlt(false), Signal::Chord, Signal::Reloaded] {
            let cancelled = end != Signal::RightAlt(false);
            let mut signals = [
                Signal::RightAlt(true),
                Signal::RightAlt(true),
                Signal::Triggered,
                Signal::Released,
                end,
            ]
            .into_iter();
            deliver(&events, &held, true, || Ok(signals.next())).unwrap();
            assert!(matches!(rx.try_recv().unwrap(), ShellMessage::Hotkey(
                HotkeyEvent::ModifierFlags(change)) if change.side_flag_set));
            if cancelled {
                assert!(matches!(
                    rx.try_recv().unwrap(),
                    ShellMessage::Hotkey(HotkeyEvent::KeyDown(code)) if code == KeyCode::UNIDENTIFIED
                ));
            }
            assert!(matches!(rx.try_recv().unwrap(), ShellMessage::Hotkey(
                HotkeyEvent::ModifierFlags(change)) if !change.side_flag_set));
            assert!(rx.is_empty());
        }
    }

    #[test]
    fn hyprland_sided_modifier_conflicts_even_without_a_description() {
        let shortcut = Shortcut::lone(onda_domain::hotkey::ModifierKey::AltRight);
        let binds = br#"[
            {"modmask": 12, "key":"Alt_R", "description":"With Control"},
            {"modmask": 8, "key":"Alt_L"},
            {"modmask": 8, "key":"Alt_R", "description":"Start dictation"}
        ]"#;
        assert_eq!(
            parse_hyprland_conflict(binds, &shortcut).as_deref(),
            Some("Start dictation")
        );
        let code = br#"[{"modmask":0, "key":"", "keycode":108}]"#;
        assert!(parse_hyprland_conflict(code, &shortcut).is_some());
    }

    #[test]
    fn parses_hyprland_conflict_description_for_matching_chord() {
        let json = br#"[
            {"modmask": 72, "key": "SPACE", "description": "Apps", "submap": "", "release": false},
            {"modmask": 68, "key": "SPACE", "description": "Background switcher", "submap": "", "release": false},
            {"modmask": 12, "key": "space", "description": "Superwhisper: toggle", "submap": "", "release": false},
            {"modmask": 12, "key": "space", "description": "Submap only", "submap": "resize", "release": false}
        ]"#;
        assert_eq!(
            parse_hyprland_conflict(json, &Shortcut::CONTROL_ALT_SPACE).as_deref(),
            Some("Superwhisper: toggle")
        );
        assert_eq!(
            parse_hyprland_conflict(json, &Shortcut::ALT_SUPER_SPACE).as_deref(),
            Some("Apps")
        );
        assert_eq!(
            parse_hyprland_conflict(json, &Shortcut::CONTROL_SUPER_SPACE).as_deref(),
            Some("Background switcher")
        );
        let unused = Shortcut::new(
            KeyCode::parse("KeyK").unwrap(),
            ModifierSet::EMPTY
                .with(Modifier::Control)
                .with(Modifier::Alt),
        )
        .unwrap();
        assert_eq!(parse_hyprland_conflict(json, &unused), None);
    }

    #[test]
    fn enrich_taken_detail_avoids_duplicating_compositor_description() {
        assert_eq!(
            enrich_taken_detail(Some("trigger already bound"), Some("Apps")).as_deref(),
            Some("\"Apps\" already uses it")
        );
        assert_eq!(
            enrich_taken_detail(
                Some("the trigger is reserved by a compositor keybind (Apps)"),
                Some("Apps")
            ),
            None
        );
        assert_eq!(enrich_taken_detail(None, Some("  ")), None);
    }
}
