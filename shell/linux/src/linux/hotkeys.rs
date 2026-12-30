//! Wayland `xx-hotkey-v1` or portal shortcuts, X11 grabs elsewhere, and
//! command fallback. On X11 a session also claims Escape, which cancels it.

mod escape;
pub mod keys;
mod right_alt;
mod wayland;

pub(super) use wayland::hold::available as hyprland_hold_available;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
use futures_util::StreamExt;
use onda_app::{HotkeyEvent, ports::HotkeySource};
use onda_domain::hotkey::{
    GlobeKeyAction, Modifier, ModifierKey, ModifierSet, STATUS_NOT_GRANTED, Shortcut,
};
use tokio::sync::watch;

use super::{Message, send};

#[derive(Default)]
pub struct HeldKeys(Mutex<Option<(bool, Instant)>>);

impl HeldKeys {
    pub fn update(&self, pressed: bool) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some((pressed, Instant::now()));
    }

    pub fn settle(&self) -> anyhow::Result<()> {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let state = *self.0.lock().unwrap_or_else(|e| e.into_inner());
            let wait = state.and_then(|(held, time)| {
                (time
                    + if held {
                        Duration::from_secs(2)
                    } else {
                        Duration::from_millis(250)
                    })
                .checked_duration_since(Instant::now())
            });
            match wait {
                Some(wait) => std::thread::sleep(wait.min(Duration::from_millis(20))),
                None => {
                    if state.is_some_and(|(held, _)| held) {
                        tracing::warn!("shortcut release event was missed; clearing held state");
                        self.update(false);
                    }
                    return Ok(());
                }
            }
            if Instant::now() >= deadline {
                if state.is_some_and(|(held, _)| held) {
                    tracing::warn!("shortcut release event was missed; clearing held state");
                    self.update(false);
                }
                return Ok(());
            }
        }
    }
}

/// The status the core gets when another application may hold the shortcut.
/// The desktop gives no code for a failed registration, and the core's
/// Linux copy shows none.
pub const NO_STATUS: i32 = -1;

/// Another binding or application already holds the shortcut.
#[derive(Debug)]
struct Taken(Option<String>);

impl Taken {
    fn detail(&self) -> Option<&str> {
        self.0.as_deref().filter(|detail| !detail.is_empty())
    }
}

impl std::fmt::Display for Taken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.detail() {
            Some(detail) => f.write_str(detail),
            None => f.write_str("another application already uses it"),
        }
    }
}

impl std::error::Error for Taken {}

pub struct Hotkeys {
    sender: Mutex<Option<watch::Sender<Option<Shortcut>>>>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
    portal_ready: watch::Sender<bool>,
    events: async_channel::Sender<Message>,
    // held from a session's start to its end, on X11 only
    escape: Mutex<Option<escape::Claim>>,
}

impl Hotkeys {
    pub fn new(
        runtime: &tokio::runtime::Handle,
        events: async_channel::Sender<Message>,
        held: Arc<HeldKeys>,
        first_run: bool,
    ) -> Self {
        let (portal_ready, mut ready) = watch::channel(!first_run);
        let (sender, changes) = watch::channel(None);
        let worker_runtime = runtime.clone();
        let worker_events = events.clone();
        let worker = std::thread::spawn(move || {
            run_worker(
                &worker_runtime,
                changes,
                &worker_events,
                &held,
                |shortcut, changes| {
                    if super::process::wayland() {
                        wayland_or_portal(
                            &worker_runtime,
                            shortcut,
                            changes,
                            &worker_events,
                            &held,
                            &mut ready,
                        )
                    } else {
                        x11(shortcut, changes, &worker_events, &held)
                    }
                },
            );
        });
        Self {
            sender: Mutex::new(Some(sender)),
            worker: Mutex::new(Some(worker)),
            portal_ready,
            events,
            escape: Mutex::default(),
        }
    }

    /// A first-run consent dialog opened at launch can be hidden by setup.
    pub fn show_portal_prompt(&self) {
        self.portal_ready.send_replace(true);
    }

    pub fn retry(&self) {
        if let Some(sender) = self
            .sender
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            // Never resurrect a binding while the recorder owns the keyboard.
            sender.send_if_modified(|shortcut| shortcut.is_some());
        }
    }

    /// Closes the hotkey channel, releases any Escape claim, and waits for the
    /// worker thread to finish. Idempotent.
    pub fn shutdown(&self) {
        let (sender, escape) = {
            let mut sender = self.sender.lock().unwrap_or_else(|e| e.into_inner());
            let mut escape = self.escape.lock().unwrap_or_else(|e| e.into_inner());
            (sender.take(), escape.take())
        };
        drop(sender);
        drop(escape);
        let worker = self.worker.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(worker) = worker
            && worker.thread().id() != std::thread::current().id()
        {
            let _ = worker.join();
        }
    }
}

fn run_worker(
    runtime: &tokio::runtime::Handle,
    mut changes: watch::Receiver<Option<Shortcut>>,
    events: &async_channel::Sender<Message>,
    held: &HeldKeys,
    mut run_shortcut: impl FnMut(
        &Shortcut,
        &mut watch::Receiver<Option<Shortcut>>,
    ) -> anyhow::Result<()>,
) {
    loop {
        if changes.is_closed() {
            break;
        }
        let current = changes.borrow_and_update().clone();
        if let Some(shortcut) = current {
            let result = run_shortcut(&shortcut, &mut changes);
            held.update(false);
            if changes.is_closed() {
                break;
            }
            match result {
                Ok(()) => continue,
                // the core already asked for another shortcut, and
                // would read this failure as that one's
                Err(error) if changes.has_changed().unwrap_or(true) => {
                    tracing::debug!(%error, "a replaced global shortcut failed");
                    continue;
                }
                Err(error) => {
                    tracing::warn!(%error, "the global shortcut is unavailable");
                    let (reason, status) = if error.is::<Taken>() {
                        (format!("Shortcut unavailable because {error}."), NO_STATUS)
                    } else {
                        (
                            "The desktop didn’t grant the shortcut. Retry or bind onda --toggle in keyboard settings.".into(),
                            STATUS_NOT_GRANTED,
                        )
                    };
                    send(events, Message::ShortcutUnavailable(reason, status));
                }
            }
        }
        if runtime.block_on(changes.changed()).is_err() {
            break;
        }
    }
}

impl Drop for Hotkeys {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl HotkeySource for Hotkeys {
    // Hands the shortcut to the worker and returns before the desktop has
    // answered, because the portal may wait on a dialog. A refusal reaches
    // the core later as `Message::ShortcutUnavailable`.
    fn register(&self, shortcut: &Shortcut) -> Result<(), i32> {
        self.sender
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .ok_or(NO_STATUS)?
            .send(Some(shortcut.clone()))
            .map_err(|_| NO_STATUS)
    }
    fn unregister(&self) {
        if let Some(sender) = self
            .sender
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            sender.send_replace(None);
        }
    }
    fn reenable_stream(&self) {}
    fn register_cancel(&self, modifiers: &[ModifierSet]) -> Result<(), String> {
        // a portal shortcut is bound for the whole desktop session, so
        // claiming Escape there would take it from every application for good
        if super::process::wayland() {
            return Ok(());
        }
        {
            let sender = self.sender.lock().unwrap_or_else(|e| e.into_inner());
            let escape = self.escape.lock().unwrap_or_else(|e| e.into_inner());
            if sender.is_none() || escape.is_some() {
                return Ok(());
            }
        }
        let events = self.events.clone();
        let claim = escape::Claim::new(modifiers, move || {
            send(&events, Message::Hotkey(HotkeyEvent::Cancel));
        })
        .map_err(|error| error.to_string())?;
        let sender = self.sender.lock().unwrap_or_else(|e| e.into_inner());
        let mut escape = self.escape.lock().unwrap_or_else(|e| e.into_inner());
        if sender.is_some() && escape.is_none() {
            *escape = Some(claim);
        }
        Ok(())
    }
    fn unregister_cancel(&self) {
        self.escape.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
    fn globe_key_action(&self) -> GlobeKeyAction {
        GlobeKeyAction::Unknown
    }
    fn open_keyboard_settings(&self) {
        if open_hyprland_bindings() {
            return;
        }
        const TOOLS: &[(&str, &[&str])] = &[
            ("gnome-control-center", &["keyboard"]),
            ("systemsettings", &["kcm_keys"]),
            ("xfce4-keyboard-settings", &[]),
            ("cinnamon-settings", &["keyboard"]),
        ];
        for (program, args) in TOOLS {
            if !super::process::available(program) {
                continue;
            }
            if let Err(error) = super::process::launch(program, args) {
                tracing::warn!(%error, program, "could not open desktop keyboard settings");
            }
            return;
        }
        tracing::warn!("no supported desktop keyboard settings tool was found");
    }
}

fn config_home() -> Option<std::path::PathBuf> {
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
        return Some(std::path::PathBuf::from(dir));
    }
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(|home| std::path::PathBuf::from(home).join(".config"))
}

fn hyprland_bindings_path(config_home: &std::path::Path) -> Option<std::path::PathBuf> {
    let hypr = config_home.join("hypr");
    for file in ["bindings.lua", "hyprland.conf"] {
        let candidate = hypr.join(file);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn open_hyprland_bindings() -> bool {
    use gio::prelude::FileExt as _;

    let running_hyprland =
        std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some_and(|value| !value.is_empty());
    if !running_hyprland {
        return false;
    }
    if let Some(path) = config_home().and_then(|dir| hyprland_bindings_path(&dir)) {
        if super::process::available("omarchy-launch-editor")
            && let Some(path_str) = path.to_str()
        {
            if let Err(error) = super::process::launch("omarchy-launch-editor", &[path_str]) {
                tracing::warn!(%error, path = path_str, "could not open Hyprland bindings in editor");
            } else {
                return true;
            }
        }
        let uri = gio::File::for_path(&path).uri();
        if let Err(error) = super::process::open_uri(&uri) {
            tracing::warn!(%error, %uri, "could not open Hyprland bindings file");
        } else {
            return true;
        }
    }
    if super::process::available("omarchy-menu-keybindings") {
        if let Err(error) = super::process::launch("omarchy-menu-keybindings", &[]) {
            tracing::warn!(%error, "could not open Omarchy keybindings menu");
        } else {
            return true;
        }
    }
    false
}

/// Resolves a recorder identifier sent by the Blood desktop to a physical W3C
/// `KeyboardEvent.code`. `Char:<scalar>` entries are resolved against the
/// active X11 keymap on X11 so non-US layouts bind the pressed physical key.
pub fn resolve_recorder_key(id: &str) -> Option<String> {
    let Some(raw) = id.strip_prefix("Char:") else {
        return Some(id.to_owned());
    };
    let ch: u32 = raw.parse().ok()?;
    if ch < 32 || ch == 127 {
        return None;
    }
    if !super::process::wayland() {
        resolve_x11_char_to_w3c(ch)
            .or_else(|| ascii_scalar_to_w3c_code(ch))
            .map(str::to_owned)
    } else {
        ascii_scalar_to_w3c_code(ch).map(str::to_owned)
    }
}

#[allow(unsafe_code)]
fn keysym_to_utf32(keysym: u32) -> u32 {
    unsafe extern "C" {
        fn xkb_keysym_to_utf32(keysym: u32) -> u32;
    }
    // SAFETY: `xkb_keysym_to_utf32` is a pure lookup in `libxkbcommon` that
    // accepts any `u32` keysym and returns `0` for non-character keysyms.
    unsafe { xkb_keysym_to_utf32(keysym) }
}

fn resolve_x11_char_to_w3c(ch: u32) -> Option<&'static str> {
    use x11rb::connection::RequestConnection as _;
    use x11rb::protocol::xkb::{self, ConnectionExt as _};

    let (connection, _) = x11rb::connect(None).ok()?;
    if !connection
        .xkb_use_extension(1, 0)
        .ok()?
        .reply()
        .ok()?
        .supported
    {
        return None;
    }
    let device = xkb::ID::USE_CORE_KBD.into();
    let map = connection
        .send_trait_request_with_reply(xkb::GetMapRequest {
            device_spec: device,
            full: xkb::MapPart::KEY_SYMS | xkb::MapPart::MODIFIER_MAP,
            ..Default::default()
        })
        .ok()?
        .reply()
        .ok()?;
    let state = xkb::get_state(&connection, device).ok()?.reply().ok()?;
    resolve_xkb_char_in_map(
        &map.map,
        map.first_key_sym,
        u8::from(state.group),
        ch,
        keysym_to_utf32,
    )
}

fn resolve_xkb_char_in_map(
    map: &x11rb::protocol::xkb::GetMapMap,
    first_key: x11rb::protocol::xproto::Keycode,
    active_group: u8,
    ch: u32,
    keysym_to_utf32: impl Fn(u32) -> u32,
) -> Option<&'static str> {
    let target = char::from_u32(ch)?;
    let symbols = map.syms_rtrn.as_deref()?;
    let modifiers = map.modmap_rtrn.as_deref().unwrap_or_default();
    let max_width = symbols
        .iter()
        .map(|key| usize::from(key.width))
        .max()
        .unwrap_or(0);
    for level in 0..max_width {
        for (offset, key) in symbols.iter().enumerate() {
            let Ok(offset_u8) = u8::try_from(offset) else {
                continue;
            };
            let Some(keycode) = first_key.checked_add(offset_u8) else {
                continue;
            };
            if modifiers.iter().any(|m| m.keycode == keycode) {
                continue;
            }
            let group_count = usize::from(key.group_info & 0x0f);
            if group_count == 0 {
                continue;
            }
            let group = if usize::from(active_group) < group_count {
                usize::from(active_group)
            } else {
                match key.group_info & 0xc0 {
                    0x40 => group_count - 1,
                    0x80 => {
                        let redirect = usize::from((key.group_info >> 4) & 0x03);
                        if redirect < group_count { redirect } else { 0 }
                    }
                    _ => usize::from(active_group) % group_count,
                }
            };
            let width = usize::from(key.width);
            if level >= width {
                continue;
            }
            if key.syms.get(group * width + level).is_some_and(|&sym| {
                let sym_ch = keysym_to_utf32(sym);
                sym_ch != 0
                    && char::from_u32(sym_ch)
                        .is_some_and(|c| c == target || c.to_lowercase().eq(target.to_lowercase()))
            }) && let Some(code) = keys::code(u32::from(keycode))
            {
                return Some(code);
            }
        }
    }
    None
}

fn ascii_scalar_to_w3c_code(ch: u32) -> Option<&'static str> {
    let byte = u8::try_from(ch).ok()?;
    let code = match byte {
        b'a'..=b'z' | b'A'..=b'Z' => {
            let upper = byte.to_ascii_uppercase();
            return keys::codes().find(|name| {
                name.len() == 4 && name.starts_with("Key") && name.as_bytes()[3] == upper
            });
        }
        b'0'..=b'9' => {
            return keys::codes().find(|name| {
                name.len() == 6 && name.starts_with("Digit") && name.as_bytes()[5] == byte
            });
        }
        b'!' => "Digit1",
        b'@' => "Digit2",
        b'#' => "Digit3",
        b'$' => "Digit4",
        b'%' => "Digit5",
        b'^' => "Digit6",
        b'&' => "Digit7",
        b'*' => "Digit8",
        b'(' => "Digit9",
        b')' => "Digit0",
        b'-' | b'_' => "Minus",
        b'=' | b'+' => "Equal",
        b'[' | b'{' => "BracketLeft",
        b']' | b'}' => "BracketRight",
        b'\\' | b'|' => "Backslash",
        b';' | b':' => "Semicolon",
        b'\'' | b'"' => "Quote",
        b'`' | b'~' => "Backquote",
        b',' | b'<' => "Comma",
        b'.' | b'>' => "Period",
        b'/' | b'?' => "Slash",
        _ => return None,
    };
    Some(code)
}

pub(super) fn xkb_key_name(code: &str) -> anyhow::Result<String> {
    if let Some(letter) = code.strip_prefix("Key")
        && letter.len() == 1
        && letter.bytes().all(|b| b.is_ascii_uppercase())
    {
        return Ok(letter.to_ascii_lowercase());
    }
    if let Some(digit) = code.strip_prefix("Digit")
        && digit.len() == 1
        && digit.bytes().all(|b| b.is_ascii_digit())
    {
        return Ok(digit.to_owned());
    }
    if let Some(digit) = code.strip_prefix("Numpad")
        && digit.len() == 1
        && digit.bytes().all(|b| b.is_ascii_digit())
    {
        return Ok(format!("KP_{digit}"));
    }
    if let Some(num) = code.strip_prefix('F')
        && num.parse::<u8>().is_ok_and(|n| (1..=24).contains(&n))
        && !num.starts_with('0')
    {
        return Ok(code.to_owned());
    }
    let mapped = match code {
        "Space" => "space",
        "Enter" => "Return",
        "Backspace" => "BackSpace",
        "Tab" => "Tab",
        "Escape" => "Escape",
        "Delete" => "Delete",
        "Insert" => "Insert",
        "Home" => "Home",
        "End" => "End",
        "PageUp" => "Page_Up",
        "PageDown" => "Page_Down",
        "ArrowLeft" => "Left",
        "ArrowRight" => "Right",
        "ArrowUp" => "Up",
        "ArrowDown" => "Down",
        "PrintScreen" => "Print",
        "ContextMenu" => "Menu",
        "Pause" => "Pause",
        "CapsLock" => "Caps_Lock",
        "NumLock" => "Num_Lock",
        "ScrollLock" => "Scroll_Lock",
        "Minus" => "minus",
        "Equal" => "equal",
        "BracketLeft" => "bracketleft",
        "BracketRight" => "bracketright",
        "Semicolon" => "semicolon",
        "Quote" => "apostrophe",
        "Backquote" => "grave",
        "Backslash" => "backslash",
        "Comma" => "comma",
        "Period" => "period",
        "Slash" => "slash",
        "IntlBackslash" => "less",
        "IntlRo" => "kana_RO",
        "IntlYen" => "yen",
        "NumpadAdd" => "KP_Add",
        "NumpadSubtract" => "KP_Subtract",
        "NumpadMultiply" => "KP_Multiply",
        "NumpadDivide" => "KP_Divide",
        "NumpadDecimal" => "KP_Decimal",
        "NumpadEnter" => "KP_Enter",
        "NumpadEqual" => "KP_Equal",
        "NumpadComma" => "KP_Separator",
        "ControlLeft" => "Control_L",
        "ControlRight" => "Control_R",
        "ShiftLeft" => "Shift_L",
        "ShiftRight" => "Shift_R",
        "AltLeft" => "Alt_L",
        "AltRight" => "Alt_R",
        "MetaLeft" => "Super_L",
        "MetaRight" => "Super_R",
        other => anyhow::bail!("{other} has no desktop shortcut key name"),
    };
    Ok(mapped.to_owned())
}

pub(super) fn xkb_keysym(code: &str) -> anyhow::Result<u32> {
    if let Some(letter) = code.strip_prefix("Key")
        && letter.len() == 1
        && letter.bytes().all(|b| b.is_ascii_uppercase())
    {
        return Ok(u32::from(letter.as_bytes()[0].to_ascii_lowercase()));
    }
    if let Some(digit) = code.strip_prefix("Digit")
        && digit.len() == 1
        && digit.bytes().all(|b| b.is_ascii_digit())
    {
        return Ok(u32::from(digit.as_bytes()[0]));
    }
    if let Some(digit) = code.strip_prefix("Numpad")
        && digit.len() == 1
        && digit.bytes().all(|b| b.is_ascii_digit())
    {
        return Ok(0xffb0 + u32::from(digit.as_bytes()[0] - b'0'));
    }
    if let Some(num) = code.strip_prefix('F')
        && let Ok(n) = num.parse::<u8>()
        && (1..=24).contains(&n)
        && !num.starts_with('0')
    {
        return Ok(0xffbe + u32::from(n - 1));
    }
    let mapped = match code {
        "Space" => 0x0020,
        "Enter" => 0xff0d,
        "Backspace" => 0xff08,
        "Tab" => 0xff09,
        "Escape" => 0xff1b,
        "Delete" => 0xffff,
        "Insert" => 0xff63,
        "Home" => 0xff50,
        "End" => 0xff57,
        "PageUp" => 0xff55,
        "PageDown" => 0xff56,
        "ArrowLeft" => 0xff51,
        "ArrowRight" => 0xff53,
        "ArrowUp" => 0xff52,
        "ArrowDown" => 0xff54,
        "PrintScreen" => 0xff61,
        "ContextMenu" => 0xff67,
        "Pause" => 0xff13,
        "CapsLock" => 0xffe5,
        "NumLock" => 0xff7f,
        "ScrollLock" => 0xff14,
        "Minus" => 0x002d,
        "Equal" => 0x003d,
        "BracketLeft" => 0x005b,
        "BracketRight" => 0x005d,
        "Semicolon" => 0x003b,
        "Quote" => 0x0027,
        "Backquote" => 0x0060,
        "Backslash" => 0x005c,
        "Comma" => 0x002c,
        "Period" => 0x002e,
        "Slash" => 0x002f,
        "IntlBackslash" => 0x003c,
        "IntlRo" => 0x04db,
        "IntlYen" => 0x00a5,
        "NumpadAdd" => 0xffab,
        "NumpadSubtract" => 0xffad,
        "NumpadMultiply" => 0xffaa,
        "NumpadDivide" => 0xffaf,
        "NumpadDecimal" => 0xffae,
        "NumpadEnter" => 0xff8d,
        "NumpadEqual" => 0xffbd,
        "NumpadComma" => 0xffac,
        "ControlLeft" => 0xffe3,
        "ControlRight" => 0xffe4,
        "ShiftLeft" => 0xffe1,
        "ShiftRight" => 0xffe2,
        "AltLeft" => 0xffe9,
        "AltRight" => 0xffea,
        "MetaLeft" => 0xffeb,
        "MetaRight" => 0xffec,
        other => anyhow::bail!("{other} has no desktop shortcut keysym"),
    };
    Ok(mapped)
}

fn wayland_or_portal(
    runtime: &tokio::runtime::Handle,
    shortcut: &Shortcut,
    changes: &mut watch::Receiver<Option<Shortcut>>,
    events: &async_channel::Sender<Message>,
    held: &HeldKeys,
    ready: &mut watch::Receiver<bool>,
) -> anyhow::Result<()> {
    match wayland::run(runtime, shortcut, changes, events, held)? {
        wayland::Outcome::Done => Ok(()),
        wayland::Outcome::Unsupported => runtime.block_on(async {
            if wait_for_portal(ready, changes).await {
                portal(shortcut, changes, events, held).await?;
            }
            Ok(())
        }),
    }
}

async fn wait_for_portal(
    ready: &mut watch::Receiver<bool>,
    changes: &mut watch::Receiver<Option<Shortcut>>,
) -> bool {
    tokio::select! {
        biased;
        _ = changes.changed() => false,
        result = ready.wait_for(|ready| *ready) => result.is_ok(),
    }
}

fn check_shortcut(shortcut: &Shortcut) -> anyhow::Result<()> {
    anyhow::ensure!(
        matches!(shortcut.lone_modifier(), None | Some(ModifierKey::AltRight)),
        "choose Right Alt or a key with Ctrl, Alt or Super"
    );
    Ok(())
}

pub fn trigger(shortcut: &Shortcut) -> anyhow::Result<String> {
    check_shortcut(shortcut)?;
    let key = xkb_key_name(shortcut.key().as_str())?;
    let mut parts = Vec::new();
    for (modifier, name) in [
        (Modifier::Control, "CTRL"),
        (Modifier::Alt, "ALT"),
        (Modifier::Shift, "SHIFT"),
        (Modifier::Meta, "LOGO"),
    ] {
        if shortcut.modifiers().contains(modifier) {
            parts.push(name.to_owned());
        }
    }
    parts.push(key);
    Ok(parts.join("+"))
}

async fn portal(
    shortcut: &Shortcut,
    changes: &mut watch::Receiver<Option<Shortcut>>,
    events: &async_channel::Sender<Message>,
    held: &HeldKeys,
) -> anyhow::Result<()> {
    let trigger = trigger(shortcut)?;
    let connection = tokio::select! {
        result = super::portal::connection() => result?,
        _ = changes.changed() => return Ok(()),
    };
    let portal = tokio::select! {
        result = GlobalShortcuts::with_connection(connection) => result?,
        _ = changes.changed() => return Ok(()),
    };
    let session = tokio::select! {
        result = portal.create_session(Default::default()) => result?,
        _ = changes.changed() => return Ok(()),
    };
    let session_path: Option<String> = serde_json::to_value(&session)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned));
    let shortcut_id = format!("dictation-{trigger}");
    let result = async {
        let mut signals = portal.receive_all_signals().await?;
        let mut closed = session.receive_closed().await?;
        let shortcuts = [NewShortcut::new(shortcut_id.clone(), "Dictate with Onda").preferred_trigger(trigger.as_str())];
        send(events, Message::PortalShortcut("Waiting for desktop shortcut approval…".into()));
        let bound = tokio::select! {
            result = portal.bind_shortcuts(&session, &shortcuts, None, Default::default()) => result?.response()?,
            _ = changes.changed() => return Ok(()),
        };
        let describe = |shortcuts: &[ashpd::desktop::global_shortcuts::Shortcut]| {
            let description = shortcuts
                .iter()
                .find(|shortcut| shortcut.id() == shortcut_id)
                .map(|shortcut| shortcut.trigger_description())
                .filter(|value| !value.is_empty());
            match description {
                Some(description) => send(events, Message::PortalShortcut(description.into())),
                None => send(events, Message::ShortcutUnavailable(
                    "Assign Onda’s shortcut in desktop keyboard settings.".into(), STATUS_NOT_GRANTED,
                )),
            }
        };
        describe(bound.shortcuts());
        loop {
            tokio::select! {
                _ = changes.changed() => break,
                signal = signals.next() => {
                    let Some(message) = signal else {
                        anyhow::bail!("shortcut connection closed");
                    };
                    match message.header().member().map(|member| member.as_str()) {
                        Some("Activated") => {
                            if let Ok(event) = message
                                .body()
                                .deserialize::<ashpd::desktop::global_shortcuts::Activated>()
                                && session_path
                                    .as_deref()
                                    .is_none_or(|path| path == event.session_handle().as_str())
                                && event.shortcut_id() == shortcut_id
                            {
                                held.update(true);
                                send(events, Message::Hotkey(HotkeyEvent::ComboDown));
                            }
                        }
                        Some("Deactivated") => {
                            if let Ok(event) = message
                                .body()
                                .deserialize::<ashpd::desktop::global_shortcuts::Deactivated>()
                                && session_path
                                    .as_deref()
                                    .is_none_or(|path| path == event.session_handle().as_str())
                                && event.shortcut_id() == shortcut_id
                            {
                                held.update(false);
                                send(events, Message::Hotkey(HotkeyEvent::ComboUp));
                            }
                        }
                        Some("ShortcutsChanged") => {
                            if let Ok(event) = message
                                .body()
                                .deserialize::<ashpd::desktop::global_shortcuts::ShortcutsChanged>()
                                && session_path
                                    .as_deref()
                                    .is_none_or(|path| path == event.session_handle().as_str())
                            {
                                describe(event.shortcuts());
                            }
                        }
                        _ => {}
                    }
                }
                _ = closed.next() => {
                    send(events, Message::Hotkey(HotkeyEvent::Cancel));
                    anyhow::bail!("desktop closed the shortcut session");
                }
            }
        }
        Ok(())
    }.await;
    match tokio::time::timeout(Duration::from_secs(2), session.close()).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::debug!(%error, "closing shortcut session"),
        Err(_) => tracing::debug!("timed out closing shortcut session"),
    }
    result
}

fn x11(
    shortcut: &Shortcut,
    changes: &mut watch::Receiver<Option<Shortcut>>,
    events: &async_channel::Sender<Message>,
    held: &HeldKeys,
) -> anyhow::Result<()> {
    use x11rb::connection::Connection as _;
    use x11rb::errors::ReplyError;
    use x11rb::protocol::xkb::{self, ConnectionExt as _};
    use x11rb::protocol::xproto::{ConnectionExt as _, GrabMode, ModMask};
    use x11rb::protocol::{ErrorKind, Event};
    use x11rb::wrapper::ConnectionExt as _;

    check_shortcut(shortcut)?;
    let key = shortcut.key().as_str();
    // the key is claimed by its place on the keyboard, which is how the
    // shortcut names it, so the layout does not move the shortcut
    let keycode =
        keys::keycode(key).ok_or_else(|| anyhow::anyhow!("{key} is not a key Onda can claim"))?;
    let mut label = Vec::new();
    for (modifier, name) in [
        (Modifier::Control, "Control"),
        (Modifier::Alt, "Alt"),
        (Modifier::Shift, "Shift"),
        (Modifier::Meta, "Super"),
    ] {
        if shortcut.modifiers().contains(modifier) {
            label.push(name);
        }
    }
    label.push(key);
    let (connection, screen) = x11rb::connect(None)?;
    let root = connection.setup().roots[screen].root;
    wait_for_release(&connection, keycode, changes)?;
    if changes.has_changed().unwrap_or(true) {
        return Ok(());
    }
    if shortcut.is_lone_modifier() {
        return right_alt::listen(&connection, root, keycode, changes, events, held);
    }
    // a held key then repeats as presses alone, with no release between them
    connection.xkb_use_extension(1, 0)?.reply()?;
    connection
        .xkb_per_client_flags(
            xkb::ID::USE_CORE_KBD.into(),
            xkb::PerClientFlag::DETECTABLE_AUTO_REPEAT,
            xkb::PerClientFlag::DETECTABLE_AUTO_REPEAT,
            Default::default(),
            Default::default(),
            Default::default(),
        )?
        .reply()?;
    let keyboard = escape::Keyboard::read(&connection)?;
    let locks = keyboard.locks(&connection)?;
    for mask in escape::masks(&[shortcut.modifiers()], locks) {
        connection
            .grab_key(
                false,
                root,
                ModMask::from(mask),
                keycode,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
            )?
            .check()
            .map_err(|error| match error {
                ReplyError::X11Error(refusal) if refusal.error_kind == ErrorKind::Access => {
                    anyhow::Error::new(Taken(None))
                }
                other => other.into(),
            })?;
    }
    send(events, Message::ShortcutStatus(label.join("+")));
    let mut down = false;
    while !changes.has_changed().unwrap_or(true) {
        while let Some(event) = connection.poll_for_event()? {
            // while the key is down the grab also delivers every other key
            let pressed = match event {
                Event::KeyPress(press) if press.detail == keycode => true,
                Event::KeyRelease(release) if release.detail == keycode => false,
                _ => continue,
            };
            if pressed == down {
                continue;
            }
            down = pressed;
            held.update(pressed);
            send(
                events,
                Message::Hotkey(if pressed {
                    HotkeyEvent::ComboDown
                } else {
                    HotkeyEvent::ComboUp
                }),
            );
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    // closing the connection ends the grab too, but only once the server
    // notices; the next shortcut may want the same key before that
    connection.ungrab_key(keycode, root, ModMask::ANY)?;
    connection.sync()?;
    Ok(())
}

/// Returns once the key is up or the shortcut changed. The shortcut's key
/// is still down when the user has just recorded it, and X11 would deliver
/// its repeats to a new grab as presses, which start a dictation.
fn wait_for_release(
    connection: &x11rb::rust_connection::RustConnection,
    keycode: u8,
    changes: &watch::Receiver<Option<Shortcut>>,
) -> anyhow::Result<()> {
    use x11rb::protocol::xproto::ConnectionExt as _;
    while !changes.has_changed().unwrap_or(true) {
        let down = connection.query_keymap()?.reply()?.keys;
        if down[usize::from(keycode / 8)] & (1 << (keycode % 8)) == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use onda_domain::hotkey::{KeyCode, Modifier, ModifierSet, Shortcut};
    use onda_domain::platform::Platform;

    use super::{
        HeldKeys, ascii_scalar_to_w3c_code, keys, keysym_to_utf32, resolve_xkb_char_in_map,
        run_worker, trigger, xkb_key_name, xkb_keysym,
    };

    #[test]
    fn every_preset_linux_offers_has_a_trigger() {
        let got: Vec<String> = Platform::linux()
            .hotkey_presets
            .iter()
            .map(|preset| trigger(&preset.shortcut()).expect("a combo the desktop can bind"))
            .collect();
        assert_eq!(
            got,
            [
                "CTRL+ALT+space",
                "Alt_R",
                "ALT+LOGO+space",
                "CTRL+LOGO+space"
            ]
        );
    }

    #[test]
    fn linux_backends_reject_other_lone_modifiers() {
        use onda_domain::hotkey::ModifierKey;
        for key in ModifierKey::ALL {
            let shortcut = Shortcut::lone(key);
            let supported = key == ModifierKey::AltRight;
            assert_eq!(trigger(&shortcut).is_ok(), supported, "{key:?}");
            assert_eq!(
                super::wayland::trigger(&shortcut).is_ok(),
                supported,
                "{key:?}"
            );
        }
    }

    #[test]
    fn every_known_w3c_code_maps_to_an_xkb_keysym() {
        for code in keys::codes() {
            assert!(xkb_key_name(code).is_ok(), "{code} missing XKB mapping");
            assert_ne!(
                xkb_keysym(code).unwrap_or_else(|e| panic!("{code} missing XKB keysym: {e}")),
                0,
                "{code} must map to a non-zero XKB keysym"
            );
        }
        assert!(xkb_key_name("Unidentified").is_err());
        assert!(xkb_keysym("Unidentified").is_err());
        assert_eq!(xkb_keysym("KeyA").unwrap(), 0x0061);
        assert_eq!(xkb_keysym("Digit9").unwrap(), 0x0039);
        assert_eq!(xkb_keysym("Space").unwrap(), 0x0020);
        assert_eq!(xkb_keysym("F1").unwrap(), 0xffbe);
        assert_eq!(xkb_keysym("F24").unwrap(), 0xffd5);
        assert_eq!(xkb_keysym("Numpad0").unwrap(), 0xffb0);
        assert_eq!(xkb_keysym("NumpadEnter").unwrap(), 0xff8d);

        let modifiers = ModifierSet::EMPTY.with(Modifier::Control);
        let cases = [
            ("KeyA", "CTRL+a"),
            ("Digit9", "CTRL+9"),
            ("Minus", "CTRL+minus"),
            ("Equal", "CTRL+equal"),
            ("BracketLeft", "CTRL+bracketleft"),
            ("BracketRight", "CTRL+bracketright"),
            ("Semicolon", "CTRL+semicolon"),
            ("Quote", "CTRL+apostrophe"),
            ("Backquote", "CTRL+grave"),
            ("Backslash", "CTRL+backslash"),
            ("Comma", "CTRL+comma"),
            ("Period", "CTRL+period"),
            ("Slash", "CTRL+slash"),
            ("PageUp", "CTRL+Page_Up"),
            ("PageDown", "CTRL+Page_Down"),
            ("PrintScreen", "CTRL+Print"),
            ("ContextMenu", "CTRL+Menu"),
            ("CapsLock", "CTRL+Caps_Lock"),
            ("NumLock", "CTRL+Num_Lock"),
            ("ScrollLock", "CTRL+Scroll_Lock"),
            ("Numpad0", "CTRL+KP_0"),
            ("NumpadAdd", "CTRL+KP_Add"),
            ("NumpadEnter", "CTRL+KP_Enter"),
            ("F24", "CTRL+F24"),
        ];
        for (code, want) in cases {
            let parsed = KeyCode::parse(code).expect("valid code");
            let shortcut = Shortcut::new(parsed, modifiers).expect("valid combo");
            assert_eq!(trigger(&shortcut).expect("mapped trigger"), want, "{code}");
        }
    }

    #[test]
    fn azerty_and_cyrillic_recorder_chars_resolve_to_physical_x11_key_codes() {
        use x11rb::protocol::xkb;

        let key = |syms: Vec<_>| xkb::KeySymMap {
            group_info: 1,
            width: syms.len() as u8,
            syms,
            ..Default::default()
        };
        let mut syms = vec![xkb::KeySymMap::default(); 31];
        // Hardware keycode 11 (evdev 3, Digit2) produces 'é' / '2' on AZERTY.
        syms[0] = key(vec![0x00e9, 0x0032]);
        // Hardware keycode 24 (evdev 16, KeyQ) produces 'a' / 'A' on AZERTY.
        syms[13] = key(vec![0x0061, 0x0041]);
        // Hardware keycode 38 (evdev 30, KeyA) produces 'q' / 'Q' on AZERTY.
        syms[27] = key(vec![0x0071, 0x0051]);
        // Hardware keycode 41 (evdev 33, KeyF) produces Cyrillic 'а' / 'А'.
        syms[30] = key(vec![0x06c1, 0x06e1]);
        let map = xkb::GetMapMap {
            syms_rtrn: Some(syms),
            ..Default::default()
        };
        assert_eq!(
            resolve_xkb_char_in_map(&map, 11, 0, u32::from('a'), keysym_to_utf32),
            Some("KeyQ")
        );
        assert_eq!(
            resolve_xkb_char_in_map(&map, 11, 0, u32::from('A'), keysym_to_utf32),
            Some("KeyQ")
        );
        assert_eq!(
            resolve_xkb_char_in_map(&map, 11, 0, u32::from('q'), keysym_to_utf32),
            Some("KeyA")
        );
        assert_eq!(
            resolve_xkb_char_in_map(&map, 11, 0, u32::from('é'), keysym_to_utf32),
            Some("Digit2")
        );
        assert_eq!(
            resolve_xkb_char_in_map(&map, 11, 0, u32::from('а'), keysym_to_utf32),
            Some("KeyF")
        );
        assert_eq!(
            resolve_xkb_char_in_map(&map, 11, 0, u32::from('А'), keysym_to_utf32),
            Some("KeyF")
        );
        assert_eq!(ascii_scalar_to_w3c_code(u32::from('g')), Some("KeyG"));
        assert_eq!(ascii_scalar_to_w3c_code(u32::from('é')), None);
    }

    #[test]
    fn expired_held_state_clears_instead_of_locking_out_paste() {
        let past = Instant::now()
            .checked_sub(Duration::from_secs(3))
            .unwrap_or_else(Instant::now);
        let held = HeldKeys(Mutex::new(Some((true, past))));
        held.settle().expect("stale held state should clear");
        let guard = held.0.lock().unwrap_or_else(|e| e.into_inner());
        assert!(matches!(*guard, Some((false, _))));
    }

    #[tokio::test]
    async fn portal_waits_for_setup_and_discards_a_replaced_shortcut() {
        let (allow, mut ready) = tokio::sync::watch::channel(false);
        let (tx, mut changes) = tokio::sync::watch::channel(Some(Shortcut::CONTROL_ALT_SPACE));
        {
            let mut waiting = std::pin::pin!(super::wait_for_portal(&mut ready, &mut changes));
            assert!(futures_util::poll!(&mut waiting).is_pending());
            tx.send(Some(Shortcut::ALT_SUPER_SPACE)).unwrap();
            allow.send(true).unwrap();
            assert!(!waiting.await);
        }
        assert!(super::wait_for_portal(&mut ready, &mut changes).await);
        drop(tx);
        assert!(!super::wait_for_portal(&mut ready, &mut changes).await);
    }

    #[test]
    fn retry_requeues_the_current_shortcut_unless_recording() {
        use onda_app::ports::HotkeySource;
        use tokio::sync::watch;

        let (sender, mut changes) = watch::channel(Some(Shortcut::ALT_SUPER_SPACE));
        let hotkeys = super::Hotkeys {
            sender: std::sync::Mutex::new(Some(sender)),
            worker: Default::default(),
            portal_ready: watch::channel(true).0,
            events: async_channel::unbounded().0,
            escape: Default::default(),
        };
        hotkeys.retry();
        assert!(changes.has_changed().unwrap());
        assert_eq!(
            *changes.borrow_and_update(),
            Some(Shortcut::ALT_SUPER_SPACE)
        );
        hotkeys.unregister();
        assert!(changes.borrow_and_update().is_none());
        hotkeys.retry();
        assert!(!changes.has_changed().unwrap());
    }

    #[test]
    fn worker_exits_instead_of_looping_when_channel_closes() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
            mpsc,
        };

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("runtime");
        let presets = Platform::linux().hotkey_presets;
        let first = presets[0].shortcut();
        let second = presets[1].shortcut();

        for portal_style in [false, true] {
            let (sender, changes) = tokio::sync::watch::channel(None);
            let (events, _rx) = async_channel::unbounded();
            let held = HeldKeys::default();
            let (entered_tx, entered_rx) = mpsc::channel();
            let (done_tx, done_rx) = mpsc::channel();
            let invocations = Arc::new(AtomicUsize::new(0));
            let worker_invocations = invocations.clone();
            let worker_runtime = runtime.handle().clone();
            let worker = std::thread::spawn(move || {
                run_worker(
                    &worker_runtime,
                    changes,
                    &events,
                    &held,
                    |shortcut, changes| {
                        worker_invocations.fetch_add(1, Ordering::SeqCst);
                        entered_tx
                            .send(shortcut.clone())
                            .expect("report entered shortcut");
                        if portal_style {
                            worker_runtime.block_on(async {
                                let _ = changes.changed().await;
                            });
                        } else {
                            while !changes.has_changed().unwrap_or(true) {
                                std::thread::sleep(Duration::from_millis(5));
                            }
                        }
                        Ok(())
                    },
                );
                let _ = done_tx.send(());
            });

            sender.send(Some(first.clone())).expect("send first");
            assert_eq!(
                entered_rx
                    .recv_timeout(Duration::from_secs(2))
                    .expect("worker entered first"),
                first
            );

            sender.send(Some(second.clone())).expect("send second");
            assert_eq!(
                entered_rx
                    .recv_timeout(Duration::from_secs(2))
                    .expect("worker entered second"),
                second
            );

            drop(sender);
            done_rx
                .recv_timeout(Duration::from_secs(2))
                .expect("worker should exit promptly when channel closes");
            worker.join().expect("worker should not panic");
            assert_eq!(
                invocations.load(Ordering::SeqCst),
                2,
                "portal_style={portal_style}"
            );
        }
    }

    #[test]
    fn hyprland_bindings_path_prefers_omarchy_lua_over_conf() {
        let dir = tempfile::tempdir().unwrap();
        let hypr = dir.path().join("hypr");
        std::fs::create_dir_all(&hypr).unwrap();
        assert_eq!(super::hyprland_bindings_path(dir.path()), None);

        let conf = hypr.join("hyprland.conf");
        std::fs::write(&conf, "").unwrap();
        assert_eq!(super::hyprland_bindings_path(dir.path()), Some(conf));

        let lua = hypr.join("bindings.lua");
        std::fs::write(&lua, "").unwrap();
        assert_eq!(super::hyprland_bindings_path(dir.path()), Some(lua));
    }
}
