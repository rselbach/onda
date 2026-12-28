//! Shared Blood desktop library loader and JSON exchange bridge.
//!
//! Both platforms load the compiled `OndaDesktop` shared library once for the
//! lifetime of the process and exchange owned UTF-8 JSON snapshots and
//! `[action, id, value]` commands through `onda_exchange`.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::{OnceLock, mpsc};
use std::thread;

use anyhow::Context;
use libloading::Library;

/// Safe Rust side of the synchronous `onda_exchange` callback.
pub trait DesktopBridge {
    /// Returns the next queued snapshot payload, if any.
    fn next_snapshot(&mut self) -> Option<Vec<u8>>;
    /// Handles a `[action, id, value]` command emitted by Blood.
    fn on_command(&mut self, args: [String; 3]);
}

struct ActivePort {
    bridge: Box<dyn DesktopBridge>,
    pending: Option<Vec<u8>>,
}

thread_local! {
    static PORT: RefCell<Option<ActivePort>> = const { RefCell::new(None) };
}

extern "C" fn exchange(input: *const u8, count: usize, output: *mut u8, capacity: usize) -> u64 {
    PORT.with_borrow_mut(|slot| {
        let Some(port) = slot else { return 0 };
        if count != 0 {
            // SAFETY: desktop/host.c borrows a valid input buffer for the duration of this call.
            let bytes = unsafe { std::slice::from_raw_parts(input, count) };
            if let Ok(args) = serde_json::from_slice::<[String; 3]>(bytes) {
                port.bridge.on_command(args);
            }
            return 0;
        }
        if port.pending.is_none() {
            port.pending = port.bridge.next_snapshot();
        }
        let Some(data) = &port.pending else { return 0 };
        let len = data.len();
        if len <= capacity {
            // SAFETY: The Blood slice is writable for `capacity` bytes and disjoint from `data`.
            // Short reads leave `port.pending` populated so Blood retries with a larger buffer.
            unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), output, len) };
            port.pending = None;
        }
        len as u64
    })
}

/// Locates `libOndaDesktop.{dylib,so}` relative to the running executable.
pub fn library_path() -> anyhow::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let dir = exe
        .parent()
        .ok_or_else(|| anyhow::anyhow!("missing binary directory"))?;
    let name = format!(
        "{}OndaDesktop.{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_EXTENSION
    );
    let candidates = [
        dir.join("../Frameworks").join(&name),
        dir.join("../lib/onda").join(&name),
        dir.join(&name),
    ];
    if let Some(found) = candidates.iter().find(|path| path.is_file()) {
        return Ok(found.clone());
    }
    anyhow::bail!("could not locate {name} relative to {}", dir.display())
}

/// Loads `OndaDesktop` once and runs `onda_run` on the current thread.
pub fn run_on_current_thread(bridge: Box<dyn DesktopBridge>) -> anyhow::Result<()> {
    // Keep the library mapped for the lifetime of its native thread hooks.
    static LIBRARY: OnceLock<Library> = OnceLock::new();
    let path = library_path()?;
    // SAFETY: The private library built alongside Onda exports `onda_run` and
    // `blood_last_trap_code`. The `exchange` callback has static lifetime.
    let library = unsafe { Library::new(&path) }
        .with_context(|| format!("could not load {}", path.display()))?;
    let library = LIBRARY.get_or_init(|| library);
    let run = unsafe { library.get::<extern "C" fn(u64) -> i32>(b"onda_run") }?;
    let trap = unsafe { library.get::<extern "C" fn() -> i32>(b"blood_last_trap_code") }?;

    PORT.set(Some(ActivePort {
        bridge,
        pending: None,
    }));
    struct ResetPort;
    impl Drop for ResetPort {
        fn drop(&mut self) {
            PORT.set(None);
        }
    }
    let _reset = ResetPort;

    let code = run(exchange as *const () as u64);
    let refused = trap();
    anyhow::ensure!(
        code == 0 && refused == 0,
        "desktop exited with {code}, trap {refused}"
    );
    Ok(())
}

struct WorkerBridge<F> {
    events: mpsc::Receiver<Vec<u8>>,
    ready: Option<mpsc::Sender<()>>,
    on_command: F,
}

impl<F> DesktopBridge for WorkerBridge<F>
where
    F: FnMut([String; 3]),
{
    fn next_snapshot(&mut self) -> Option<Vec<u8>> {
        self.events.try_recv().ok()
    }

    fn on_command(&mut self, args: [String; 3]) {
        if args[0] == "start" {
            if let Some(ready) = self.ready.take() {
                let _ = ready.send(());
            }
        } else {
            (self.on_command)(args);
        }
    }
}

/// Handle to a Blood desktop running on a dedicated worker thread.
pub struct DesktopHandle {
    outgoing: mpsc::Sender<Vec<u8>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl DesktopHandle {
    /// Spawns `onda_run` on a background thread and waits until Blood emits `"start"`.
    pub fn start(
        on_command: impl FnMut([String; 3]) + Send + 'static,
        on_closed: impl FnOnce() + Send + 'static,
    ) -> Option<Self> {
        let (outgoing, events) = mpsc::channel();
        let (ready, started) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("onda-desktop".into())
            .spawn(move || {
                let bridge = WorkerBridge {
                    events,
                    ready: Some(ready),
                    on_command,
                };
                if let Err(error) = run_on_current_thread(Box::new(bridge)) {
                    tracing::warn!(%error, "Blood desktop unavailable");
                }
                on_closed();
            })
            .ok()?;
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

    /// Queues an already-encoded JSON snapshot for Blood.
    pub fn push(&self, data: Vec<u8>) {
        let _ = self.outgoing.send(data);
    }

    /// Queues a `{"kind": kind, "data": value}` message for Blood.
    pub fn setting(&self, kind: &str, value: impl serde::Serialize) {
        self.push(
            serde_json::json!({"kind": kind, "data": value})
                .to_string()
                .into_bytes(),
        );
    }
}

impl Drop for DesktopHandle {
    fn drop(&mut self) {
        self.push(br#"{"kind":"Quit"}"#.to_vec());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
