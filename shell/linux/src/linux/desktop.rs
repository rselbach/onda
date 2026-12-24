//! The Blood window loop runs on a dedicated thread. GTK owns the session
//! bus, Wayland layers, password dialogs and portal services on the main
//! thread. Only owned snapshots and commands cross between the two.
use super::{Message, send};
use gtk::{gio, glib, prelude::ToVariant};
use libloading::Library;
use std::{
    cell::RefCell,
    path::PathBuf,
    sync::{OnceLock, mpsc},
    thread,
};

struct Port {
    events: mpsc::Receiver<Vec<u8>>,
    incoming: async_channel::Sender<Message>,
    ready: Option<mpsc::Sender<()>>,
    pending: Option<Vec<u8>>,
}

thread_local! {
    static PORT: RefCell<Option<Port>> = const { RefCell::new(None) };
}

extern "C" fn exchange(input: *const u8, count: usize, output: *mut u8, capacity: usize) -> u64 {
    PORT.with_borrow_mut(|port| {
        let Some(port) = port else { return 0 };
        if count != 0 {
            // SAFETY: host.c borrows a valid UTF-8 command for this call.
            let bytes = unsafe { std::slice::from_raw_parts(input, count) };
            if let Ok(args) = serde_json::from_slice::<[String; 3]>(bytes) {
                if args[0] == "start" {
                    if let Some(ready) = port.ready.take() {
                        let _ = ready.send(());
                    }
                } else {
                    send(&port.incoming, Message::Desktop(args));
                }
            }
            return 0;
        }
        if port.pending.is_none() {
            port.pending = port.events.try_recv().ok();
        }
        let Some(data) = &port.pending else { return 0 };
        let len = data.len();
        if len <= capacity {
            // SAFETY: The Blood slice is writable for capacity bytes and
            // independent of the channel's allocation. Short reads retry.
            unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), output, len) };
            port.pending = None;
        }
        len as u64
    })
}

fn library_path() -> anyhow::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let dir = exe
        .parent()
        .ok_or_else(|| anyhow::anyhow!("missing binary directory"))?;
    let installed = dir.join("../lib/onda/libOndaDesktop.so");
    if installed.is_file() {
        return Ok(installed);
    }
    Ok(dir.join("libOndaDesktop.so"))
}

fn run(port: Port) -> anyhow::Result<()> {
    // Keep the library loaded for the lifetime of its native thread hooks.
    static LIBRARY: OnceLock<Library> = OnceLock::new();
    let path = library_path()?;
    // SAFETY: The private library built alongside Onda exports the same
    // entry point as on macOS. The callback has static lifetime.
    let library = unsafe { Library::new(path) }?;
    let library = LIBRARY.get_or_init(|| library);
    let run = unsafe { library.get::<extern "C" fn(u64) -> i32>(b"onda_run") }?;
    let trap = unsafe { library.get::<extern "C" fn() -> i32>(b"blood_last_trap_code") }?;
    PORT.set(Some(port));
    let code = run(exchange as *const () as u64);
    let refused = trap();
    PORT.set(None);
    anyhow::ensure!(
        code == 0 && refused == 0,
        "desktop exited with {code}, trap {refused}"
    );
    Ok(())
}

pub struct Desktop {
    outgoing: mpsc::Sender<Vec<u8>>,
    worker: Option<thread::JoinHandle<()>>,
}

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
        let (outgoing, events) = mpsc::channel();
        let (ready, started) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("onda-desktop".into())
            .spawn(move || {
                let port = Port {
                    events,
                    ready: Some(ready),
                    incoming: incoming.clone(),
                    pending: None,
                };
                if let Err(error) = run(port) {
                    tracing::warn!(%error, "Blood desktop unavailable");
                }
                send(&incoming, Message::DesktopClosed);
            })
            .ok()?;
        // Blood reports readiness after opening the first native surface.
        // If Vulkan isn't available, keep the GTK compatibility renderer.
        if started.recv().is_err() {
            let _ = worker.join();
            return None;
        }
        tracing::info!("Blood desktop ready");
        Some(Self {
            outgoing,
            worker: Some(worker),
        })
    }

    pub fn push(&self, data: Vec<u8>) {
        let _ = self.outgoing.send(data);
    }

    pub fn setting(&self, kind: &str, value: impl serde::Serialize) {
        self.push(
            serde_json::json!({"kind":kind, "data":value})
                .to_string()
                .into_bytes(),
        );
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        self.push(br#"{"kind":"Quit"}"#.to_vec());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
