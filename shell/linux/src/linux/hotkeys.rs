//! Wayland `xx-hotkey-v1` or portal shortcuts, X11 grabs elsewhere, and
//! command fallback. On X11 a session also claims Escape, which cancels it.

mod escape;
pub mod keys;
mod wayland;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
use futures_util::StreamExt;
use onda_app::{HotkeyEvent, ports::HotkeySource};
use onda_domain::hotkey::{GlobeKeyAction, Modifier, ModifierSet, STATUS_NOT_GRANTED, Shortcut};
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

impl std::fmt::Display for Taken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0.as_deref().filter(|detail| !detail.is_empty()) {
            Some(detail) => f.write_str(detail),
            None => f.write_str("another application already uses it"),
        }
    }
}

impl std::error::Error for Taken {}

pub struct Hotkeys {
    sender: Mutex<Option<watch::Sender<Option<Shortcut>>>>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
    events: async_channel::Sender<Message>,
    // held from a session's start to its end, on X11 only
    escape: Mutex<Option<escape::Claim>>,
}

impl Hotkeys {
    pub fn new(
        runtime: &tokio::runtime::Handle,
        events: async_channel::Sender<Message>,
        held: Arc<HeldKeys>,
    ) -> Self {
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
                        wayland_or_portal(&worker_runtime, shortcut, changes, &worker_events, &held)
                    } else {
                        x11(shortcut, changes, &worker_events, &held)
                    }
                },
            );
        });
        Self {
            sender: Mutex::new(Some(sender)),
            worker: Mutex::new(Some(worker)),
            events,
            escape: Mutex::default(),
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
                    send(
                        events,
                        Message::ShortcutUnavailable(
                            format!(
                                "Global shortcut unavailable: {error}. Bind onda --toggle in your desktop keyboard settings."
                            ),
                            match error.is::<Taken>() {
                                true => NO_STATUS,
                                false => STATUS_NOT_GRANTED,
                            },
                        ),
                    );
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

fn xkb_key_name(code: &str) -> anyhow::Result<String> {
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
) -> anyhow::Result<()> {
    match wayland::run(runtime, shortcut, changes, events, held)? {
        wayland::Outcome::Done => Ok(()),
        wayland::Outcome::Unsupported => runtime.block_on(portal(shortcut, changes, events, held)),
    }
}

pub fn trigger(shortcut: &Shortcut) -> anyhow::Result<String> {
    anyhow::ensure!(
        !shortcut.is_lone_modifier(),
        "choose a key with Ctrl, Alt or Super"
    );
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
        let parent = super::portal::DialogParent::ask(events).await;
        let bound = tokio::select! {
            result = portal.bind_shortcuts(&session, &shortcuts, parent.as_ref().map(|parent| &parent.window), Default::default()) => result?.response()?,
            _ = changes.changed() => return Ok(()),
        };
        drop(parent);
        let describe = |shortcuts: &[ashpd::desktop::global_shortcuts::Shortcut]| {
            let description = shortcuts
                .iter()
                .find(|shortcut| shortcut.id() == shortcut_id)
                .map(|shortcut| shortcut.trigger_description())
                .filter(|value| !value.is_empty())
                .unwrap_or("Assign Onda’s shortcut in desktop keyboard settings");
            send(events, Message::ShortcutStatus(description.into()));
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

    anyhow::ensure!(
        !shortcut.is_lone_modifier(),
        "modifier-only shortcuts are unavailable"
    );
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

    use super::{HeldKeys, keys, run_worker, trigger, xkb_key_name, xkb_keysym};

    #[test]
    fn every_preset_linux_offers_has_a_trigger() {
        let got: Vec<String> = Platform::linux()
            .hotkey_presets
            .iter()
            .map(|preset| trigger(&preset.shortcut()).expect("a combo the desktop can bind"))
            .collect();
        assert_eq!(got, ["CTRL+ALT+space", "ALT+LOGO+space", "CTRL+LOGO+space"]);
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
    fn expired_held_state_clears_instead_of_locking_out_paste() {
        let past = Instant::now()
            .checked_sub(Duration::from_secs(3))
            .unwrap_or_else(Instant::now);
        let held = HeldKeys(Mutex::new(Some((true, past))));
        held.settle().expect("stale held state should clear");
        let guard = held.0.lock().unwrap_or_else(|e| e.into_inner());
        assert!(matches!(*guard, Some((false, _))));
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
}
