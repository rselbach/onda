//! Clipboard delivery and consented Wayland keyboard injection.

use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use ashpd::PortalError;
use ashpd::desktop::{
    PersistMode, ResponseError, Session,
    remote_desktop::{DeviceType, KeyState, RemoteDesktop, SelectDevicesOptions},
};
use onda_app::ports::{CopyOutcome, Delivery, FieldText, InsertOutcome, Target, TextOutput};
use onda_settings::Settings;
use tokio::sync::OwnedMutexGuard;

use super::{Message, clipboard::Paste, field, hotkeys::HeldKeys, process, target};

pub fn needs_portal_keyboard() -> bool {
    process::wayland()
        && !(process::available("wtype")
            && process::wayland_globals_match(|globals| {
                globals
                    .iter()
                    .any(|g| g.interface == "zwp_virtual_keyboard_manager_v1")
            }))
}

pub struct Output {
    runtime: tokio::runtime::Handle,
    events: async_channel::Sender<Message>,
    token: PathBuf,
    needs_portal: bool,
    portal: Arc<tokio::sync::Mutex<Option<Grant>>>,
    active_grant: Arc<AtomicBool>,
    requesting: AtomicBool,
    serial: Mutex<()>,
    settings: Arc<Settings>,
    pub held: Arc<HeldKeys>,
}

struct Grant {
    portal: RemoteDesktop,
    session: Session<RemoteDesktop>,
    used: std::time::Instant,
    restorable: bool,
}

impl Output {
    pub fn new(
        runtime: tokio::runtime::Handle,
        events: async_channel::Sender<Message>,
        root: &std::path::Path,
        needs_portal: bool,
        held: Arc<HeldKeys>,
        settings: Arc<Settings>,
    ) -> Self {
        Self {
            runtime,
            events,
            token: root.join("remote-desktop-token"),
            needs_portal,
            portal: Arc::default(),
            active_grant: Arc::default(),
            requesting: AtomicBool::default(),
            serial: Mutex::new(()),
            settings,
            held,
        }
    }

    pub fn keyboard_access_granted(&self) -> bool {
        !self.needs_portal
            || self.active_grant.load(Ordering::Acquire)
            || has_saved_token(&self.token)
    }

    pub fn request_keyboard_access(&self) -> bool {
        if !self.needs_portal {
            return true;
        }
        if self
            .requesting
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return self.keyboard_access_granted();
        }
        struct Reset<'a>(&'a AtomicBool);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let _reset = Reset(&self.requesting);

        if let Err(error) = self.runtime.block_on(grant(
            self.portal.clone(),
            self.active_grant.clone(),
            self.token.clone(),
            Some(self.events.clone()),
        )) {
            tracing::warn!(%error, "paste access request did not complete");
        }
        self.keyboard_access_granted()
    }

    // Everything that waits comes before the commit: the held shortcut
    // keys and, without a virtual keyboard, the RemoteDesktop consent
    // prompt. None when the delivery was cancelled during the prompt.
    fn keyboard(&self, delivery: &Delivery) -> Option<anyhow::Result<Keyboard>> {
        if let Err(error) = self.held.settle() {
            return Some(Err(error));
        }
        if !process::wayland() {
            return Some(Ok(Keyboard::X11));
        }
        if !self.needs_portal {
            return Some(Ok(Keyboard::Wtype));
        }
        unless_cancelled(
            &self.runtime,
            grant(
                self.portal.clone(),
                self.active_grant.clone(),
                self.token.clone(),
                None,
            ),
            delivery,
        )
        .map(|opened| opened.map(|(grant, fresh)| Keyboard::Portal { grant, fresh }))
    }

    fn press(&self, keyboard: Keyboard, shift: bool, paste: &Paste<'_>) -> anyhow::Result<bool> {
        let ready = || {
            paste
                .ready_to_paste()
                .inspect_err(
                    |error| tracing::debug!(%error, "clipboard could not be checked before paste"),
                )
                .unwrap_or(false)
        };
        let mut grant = match keyboard {
            Keyboard::X11 => return paste.paste_on_x11(shift),
            Keyboard::Wtype => {
                if !ready() {
                    return Ok(false);
                }
                let keys = wtype_arguments(shift);
                let args: Vec<&str> = keys.iter().map(String::as_str).collect();
                process::run("wtype", &args, &[])?;
                return Ok(true);
            }
            Keyboard::Portal { grant, fresh } => {
                if fresh {
                    // Wait briefly for the consent dialog to hand focus back to the target.
                    std::thread::sleep(Duration::from_millis(250));
                }
                if !ready() {
                    return Ok(false);
                }
                grant
            }
        };
        self.runtime.block_on(async {
            let current = grant
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("keyboard session missing"))?;
            current.used = std::time::Instant::now();
            let mut keys = vec![0xffe3];
            if shift {
                keys.push(0xffe1);
            }
            keys.push(0x76);
            let result = async {
                for key in &keys {
                    current
                        .portal
                        .notify_keyboard_keysym(
                            &current.session,
                            *key,
                            KeyState::Pressed,
                            Default::default(),
                        )
                        .await?;
                }
                Ok::<_, ashpd::Error>(())
            }
            .await;
            // Always attempt balanced releases, even when a press failed.
            let mut release_error = None;
            for key in keys.iter().rev() {
                if let Err(error) = current
                    .portal
                    .notify_keyboard_keysym(
                        &current.session,
                        *key,
                        KeyState::Released,
                        Default::default(),
                    )
                    .await
                {
                    release_error = Some(error);
                }
            }
            if (result.is_err() || release_error.is_some())
                && let Some(current) = grant.take()
            {
                self.active_grant.store(false, Ordering::Release);
                if let Err(error) = current.session.close().await {
                    tracing::debug!(%error);
                }
            }
            result?;
            if let Some(error) = release_error {
                return Err(error.into());
            }
            Ok(true)
        })
    }
}

// Runs `opening` in its own task and waits for it unless the delivery is
// cancelled first. A cancel stops only the wait: a consent prompt the user
// is still answering yields a grant for later.
fn unless_cancelled<T: Send + 'static>(
    runtime: &tokio::runtime::Handle,
    opening: impl Future<Output = anyhow::Result<T>> + Send + 'static,
    delivery: &Delivery,
) -> Option<anyhow::Result<T>> {
    let opening = runtime.spawn(opening);
    runtime.block_on(async {
        tokio::select! {
            opened = opening => Some(
                opened
                    .map_err(anyhow::Error::from)
                    .and_then(|opened| opened),
            ),
            () = delivery.cancelled() => None,
        }
    })
}

enum Keyboard {
    X11,
    Wtype,
    Portal {
        grant: OwnedMutexGuard<Option<Grant>>,
        fresh: bool,
    },
}

fn has_saved_token(path: &Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|token| !token.trim().is_empty())
}

fn clear_saved_token(path: &Path) {
    if let Err(error) = std::fs::remove_file(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::debug!(%error, "could not remove stale keyboard grant");
    }
}

fn is_portal_refusal(error: &ashpd::Error) -> bool {
    matches!(
        error,
        ashpd::Error::Response(ResponseError::Cancelled)
            | ashpd::Error::Portal(PortalError::Cancelled(_) | PortalError::NotAllowed(_))
    )
}

// The keyboard grant, opening one when none is held. The guard keeps the
// idle closer away until the keys are sent.
async fn grant(
    portal: Arc<tokio::sync::Mutex<Option<Grant>>>,
    active_grant: Arc<AtomicBool>,
    token: PathBuf,
    events: Option<async_channel::Sender<Message>>,
) -> anyhow::Result<(OwnedMutexGuard<Option<Grant>>, bool)> {
    let mut grant = portal.clone().lock_owned().await;
    let fresh = grant.is_none();
    if fresh {
        *grant = Some(open_grant(&token, events.as_ref()).await?);
        active_grant.store(true, Ordering::Release);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(15)).await;
                let mut grant = portal.lock().await;
                let Some(current) = grant.as_ref() else {
                    active_grant.store(false, Ordering::Release);
                    break;
                };
                if !current.restorable {
                    break;
                }
                if current.used.elapsed() >= Duration::from_secs(15) {
                    if let Some(current) = grant.take() {
                        active_grant.store(false, Ordering::Release);
                        if let Err(error) = current.session.close().await {
                            tracing::debug!(%error);
                        }
                    }
                    break;
                }
            }
        });
    }
    Ok((grant, fresh))
}

async fn open_grant(
    path: &Path,
    events: Option<&async_channel::Sender<Message>>,
) -> anyhow::Result<Grant> {
    let portal = RemoteDesktop::with_connection(super::portal::connection().await?).await?;
    let session = portal.create_session(Default::default()).await?;
    let start = tokio::time::timeout(Duration::from_secs(120), async {
        let token = std::fs::read_to_string(path)
            .ok()
            .filter(|value| !value.trim().is_empty());
        let mut options =
            SelectDevicesOptions::default().set_devices(Some(DeviceType::Keyboard.into()));
        if portal.version() >= 2 {
            options = options
                .set_persist_mode(PersistMode::ExplicitlyRevoked)
                .set_restore_token(token.as_deref());
        }
        portal.select_devices(&session, options).await?.response()?;
        let parent = match events {
            Some(events) => super::portal::DialogParent::ask(events).await,
            None => None,
        };
        let started = portal
            .start(
                &session,
                parent.as_ref().map(|parent| &parent.window),
                Default::default(),
            )
            .await;
        drop(parent);
        let devices = match started.and_then(|request| request.response()) {
            Ok(devices) => devices,
            Err(error) => {
                if is_portal_refusal(&error) {
                    clear_saved_token(path);
                }
                return Err(error.into());
            }
        };
        if !devices.devices().contains(DeviceType::Keyboard) {
            clear_saved_token(path);
            anyhow::bail!("keyboard access was not granted");
        }
        let mut restorable = false;
        if let Some(token) = devices.restore_token() {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let staged = path.with_extension("next");
            let save = (|| -> std::io::Result<()> {
                let mut file = std::fs::OpenOptions::new()
                    .create(true)
                    .truncate(true)
                    .write(true)
                    .mode(0o600)
                    .open(&staged)?;
                file.write_all(token.as_bytes())?;
                file.sync_all()?;
                std::fs::rename(staged, path)
            })();
            match save {
                Ok(()) => restorable = true,
                Err(error) => tracing::warn!(%error, "could not save keyboard grant"),
            }
        }
        Ok::<_, anyhow::Error>(restorable)
    })
    .await
    .map_err(anyhow::Error::from)
    .and_then(|res| res);
    match start {
        Ok(restorable) => Ok(Grant {
            portal,
            session,
            used: std::time::Instant::now(),
            restorable,
        }),
        Err(error) => {
            if let Err(close) = session.close().await {
                tracing::debug!(%close);
            }
            Err(error)
        }
    }
}

impl TextOutput for Output {
    fn focused_target(&self) -> Option<Target> {
        if process::wayland() {
            return None;
        }
        target::focused().unwrap_or_else(|error| {
            tracing::debug!(%error, "focused application unreadable");
            None
        })
    }
    fn field_text(&self, target: Option<&Target>) -> Option<FieldText> {
        field::read(target.map(|target| target.process_id))
    }
    fn insert(&self, text: &str, target: Option<&Target>, delivery: &Delivery) -> InsertOutcome {
        let Some(keyboard) = self.keyboard(delivery) else {
            return InsertOutcome::Cancelled;
        };
        let _serial = self.serial.lock().unwrap_or_else(|e| e.into_inner());
        let keyboard = match keyboard {
            Ok(keyboard) => keyboard,
            Err(error) => {
                if !delivery.commit() {
                    return InsertOutcome::Cancelled;
                }
                if let Err(copy_error) = super::clipboard::copy_text(text) {
                    tracing::warn!(error = %copy_error, "clipboard write failed");
                    return InsertOutcome::CopyFailed;
                }
                if target.is_some_and(target::left) {
                    return InsertOutcome::TargetLeft;
                }
                tracing::warn!(%error, "automatic paste failed; transcript remains on clipboard");
                return InsertOutcome::PasteFailed;
            }
        };
        let mut paste = Paste::prepare(text);
        if !delivery.commit() {
            return InsertOutcome::Cancelled;
        }
        if let Err(error) = paste.copy_for_paste() {
            tracing::warn!(%error, "clipboard write failed");
            return InsertOutcome::CopyFailed;
        }
        // the paste lands in whatever has the focus now, and the transcript
        // is already on the clipboard for the user to paste where they went
        if target.is_some_and(target::left) {
            return InsertOutcome::TargetLeft;
        }
        match self.press(keyboard, self.settings.terminal_paste_shortcut(), &paste) {
            Ok(true) => {
                if paste.can_restore() {
                    std::thread::sleep(Duration::from_millis(500));
                    if let Err(error) = paste.restore_if_unchanged() {
                        tracing::debug!(%error, "clipboard restoration unavailable");
                    }
                }
                InsertOutcome::Inserted
            }
            Ok(false) => InsertOutcome::PasteInterrupted,
            Err(error) => {
                tracing::warn!(%error, "automatic paste failed; transcript remains on clipboard");
                InsertOutcome::PasteFailed
            }
        }
    }
    fn copy(&self, text: &str, delivery: &Delivery) -> CopyOutcome {
        // an insert holding the lock can wait on a consent prompt for long
        let _serial = self.serial.lock().unwrap_or_else(|e| e.into_inner());
        if !delivery.commit() {
            return CopyOutcome::Cancelled;
        }
        match super::clipboard::copy_text(text) {
            Ok(()) => CopyOutcome::Copied,
            Err(error) => {
                tracing::warn!(%error, "clipboard write failed");
                CopyOutcome::Failed
            }
        }
    }
}

// Adapted from Hex's paste_keys; see licenses/hex.txt.
fn wtype_arguments(shift: bool) -> Vec<String> {
    // Allow a newly advertised keyboard to reach the focused GTK client.
    let mut args = vec!["-s".into(), "100".into()];
    // wtype assigns evdev codes in first-use order. Align V with KEY_V (47)
    // so compositor bindings see Ctrl+V rather than Ctrl+Escape. Releases of
    // never-pressed Unicode symbols populate the keymap without typing text.
    for index in 0..46 {
        args.push("-p".into());
        args.push(format!("U{:04X}", 0x2460 + index));
    }
    args.extend(["-M", "ctrl"].map(String::from));
    if shift {
        args.extend(["-M", "shift"].map(String::from));
    }
    args.extend(["-k", "v"].map(String::from));
    if shift {
        args.extend(["-m", "shift"].map(String::from));
    }
    // GTK 3 skips the last keycode during reverse lookup; leave V before it.
    args.extend(["-m", "ctrl", "-p", "VoidSymbol"].map(String::from));
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    // DICT-19: the consent prompt comes before the commit; cancelling ends
    // the wait at once, and the answer still lands for the next delivery
    fn a_cancel_ends_the_consent_wait_and_keeps_the_grant() {
        let runtime = tokio::runtime::Runtime::new().expect("test runtime");
        let portal = Arc::new(tokio::sync::Mutex::new(None));
        let (answer, answered) = tokio::sync::oneshot::channel();
        let (started, starting) = tokio::sync::oneshot::channel();
        let opening = {
            let portal = portal.clone();
            async move {
                let mut grant = portal.lock_owned().await;
                started.send(()).expect("consent wait started");
                *grant = Some(answered.await?);
                Ok::<_, anyhow::Error>(grant)
            }
        };
        let delivery = Delivery::new();
        let waiting = std::thread::spawn({
            let runtime = runtime.handle().clone();
            let delivery = delivery.clone();
            move || unless_cancelled(&runtime, opening, &delivery).is_none()
        });
        runtime.block_on(starting).expect("consent wait started");
        delivery.cancel();
        assert!(waiting.join().expect("waiting thread"), "the wait ended");

        assert!(answer.send("Troy Barnes consents").is_ok());
        let kept = runtime.block_on(async { *portal.lock().await });
        assert_eq!(kept, Some("Troy Barnes consents"));
    }

    #[test]
    // DICT-19: a copy queued behind an insert that waits on consent commits
    // only once it holds the lock, so a cancel meanwhile copies nothing
    fn a_copy_cancelled_while_queued_copies_nothing() {
        let runtime = tokio::runtime::Runtime::new().expect("test runtime");
        let (events, _) = async_channel::unbounded();
        let output = Arc::new(Output::new(
            runtime.handle().clone(),
            events,
            Path::new("/nonexistent/greendale"),
            false,
            Arc::default(),
            Arc::new(Settings::open("/nonexistent/greendale/settings.json")),
        ));
        let inserting = output.serial.lock().expect("serial lock");
        let delivery = Delivery::new();
        let copying = std::thread::spawn({
            let output = output.clone();
            let delivery = delivery.clone();
            move || output.copy("Troy Barnes", &delivery)
        });
        delivery.cancel();
        drop(inserting);
        assert_eq!(
            copying.join().expect("copying thread"),
            CopyOutcome::Cancelled
        );
    }

    #[test]
    #[ignore = "uses the private Wayland clipboard"]
    fn wayland_changed_clipboard_stops_the_portal_paste() {
        assert!(process::wayland());
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (events, _) = async_channel::unbounded();
        let output = Output::new(
            runtime.handle().clone(),
            events,
            Path::new("/nonexistent/greendale"),
            true,
            Arc::default(),
            Arc::new(Settings::open("/nonexistent/greendale/settings.json")),
        );
        let mut paste = Paste::prepare("Troy Barnes");
        paste.copy_for_paste().unwrap();
        assert!(paste.ready_to_paste().unwrap());
        super::super::clipboard::copy_text("Greendale").unwrap();

        let grant = runtime.block_on(output.portal.clone().lock_owned());
        assert!(
            !output
                .press(
                    Keyboard::Portal {
                        grant,
                        fresh: false,
                    },
                    false,
                    &paste,
                )
                .unwrap()
        );
    }

    #[test]
    fn paste_keymap_matches_the_compositor_and_gtk() {
        for shift in [false, true] {
            let args = wtype_arguments(shift);
            let keys: Vec<&str> = args
                .as_chunks::<2>()
                .0
                .iter()
                .filter(|pair| matches!(pair[0].as_str(), "-p" | "-k"))
                .map(|pair| pair[1].as_str())
                .collect();
            assert_eq!(keys[46], "v");
            assert_eq!(keys.last(), Some(&"VoidSymbol"));
            assert_eq!(keys.iter().filter(|key| **key == "v").count(), 1);
        }
    }

    #[test]
    fn keyboard_access_granted_tracks_portal_requirement_token_and_active_grant() {
        let temp = tempfile::tempdir().expect("temp dir");
        let runtime = tokio::runtime::Runtime::new().expect("test runtime");
        let (events, _) = async_channel::unbounded();

        let no_portal = Output::new(
            runtime.handle().clone(),
            events.clone(),
            temp.path(),
            false,
            Arc::default(),
            Arc::new(Settings::open(temp.path().join("settings.json"))),
        );
        assert!(no_portal.keyboard_access_granted());

        let portal = Output::new(
            runtime.handle().clone(),
            events,
            temp.path(),
            true,
            Arc::default(),
            Arc::new(Settings::open(temp.path().join("settings.json"))),
        );
        assert!(!portal.keyboard_access_granted());

        std::fs::write(&portal.token, "   \n").expect("write blank token");
        assert!(!portal.keyboard_access_granted());

        portal.active_grant.store(true, Ordering::Release);
        assert!(portal.keyboard_access_granted());
        portal.active_grant.store(false, Ordering::Release);
        assert!(!portal.keyboard_access_granted());

        std::fs::write(&portal.token, "greendale-restore-token").expect("write token");
        assert!(portal.keyboard_access_granted());

        clear_saved_token(&portal.token);
        assert!(!portal.keyboard_access_granted());
    }

    #[test]
    fn portal_refusal_detects_cancellation_and_disallowed() {
        assert!(is_portal_refusal(&ashpd::Error::Response(
            ResponseError::Cancelled
        )));
        assert!(is_portal_refusal(&ashpd::Error::Portal(
            PortalError::Cancelled("cancelled".into())
        )));
        assert!(is_portal_refusal(&ashpd::Error::Portal(
            PortalError::NotAllowed("denied".into())
        )));
        assert!(!is_portal_refusal(&ashpd::Error::Response(
            ResponseError::Other
        )));
        assert!(!is_portal_refusal(&ashpd::Error::NoResponse));
    }
}
