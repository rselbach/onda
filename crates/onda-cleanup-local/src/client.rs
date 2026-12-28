//! Subprocess client for `onda-cleanup-helper`.
//!
//! Spawns the helper lazily on first cleanup request, reuses it while active,
//! unloads it after [`DEFAULT_IDLE_UNLOAD`] of inactivity, and kills it
//! immediately on timeout, cancellation (dropped future), or explicit unload.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use onda_domain::cleanup::{CleanupError, on_device_content};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

use crate::protocol::{HelperRequest, HelperResponse};

/// Executable name of the local cleanup helper binary.
pub const HELPER_BINARY_NAME: &str = "onda-cleanup-helper";

/// Environment variable overriding the helper binary path (tests / dev).
pub const HELPER_ENV_VAR: &str = "ONDA_CLEANUP_HELPER";

/// Hard timeout for one local cleanup request (covers cold load + CPU decode).
pub const LOCAL_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Time after the last request before the idle helper is terminated to free RAM.
pub const DEFAULT_IDLE_UNLOAD: Duration = Duration::from_secs(180);

/// Maximum response line length accepted from the helper (4 MiB).
const MAX_RESPONSE_LINE_BYTES: usize = 4 * 1024 * 1024;

/// Maximum stderr bytes read from a crashed helper for diagnostics.
const MAX_STDERR_BYTES: usize = 1024;

/// Resolves the path to `onda-cleanup-helper`.
///
/// Order: `ONDA_CLEANUP_HELPER` env var → macOS bundle `../Helpers/` → Linux
/// private `../lib/onda/` → sibling beside `current_exe()` (Cargo `target/`).
pub fn resolve_helper_path() -> Option<PathBuf> {
    if let Some(env_path) = std::env::var_os(HELPER_ENV_VAR).filter(|v| !v.is_empty()) {
        let path = PathBuf::from(env_path);
        if path.is_file() {
            return Some(path);
        }
    }
    let exe = std::env::current_exe().ok()?;
    let exe_dir = exe.parent()?;
    let candidates = [
        exe_dir.join("../Helpers").join(HELPER_BINARY_NAME),
        exe_dir.join("../lib/onda").join(HELPER_BINARY_NAME),
        exe_dir.join(HELPER_BINARY_NAME),
    ];
    candidates.into_iter().find(|path| path.is_file())
}

struct RunningHelper {
    model_path: PathBuf,
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    stderr: ChildStderr,
    last_used: Instant,
}

impl RunningHelper {
    fn terminate(&mut self) {
        let _ = self.child.start_kill();
    }
}

/// Manages the lifecycle of `onda-cleanup-helper`. Cheap to clone.
#[derive(Clone)]
pub struct LocalCleanupClient {
    inner: Arc<Inner>,
}

struct Inner {
    helper_override: Option<PathBuf>,
    idle_unload: Duration,
    timeout: Duration,
    state: Mutex<Option<RunningHelper>>,
    reaper: Mutex<Option<JoinHandle<()>>>,
}

impl Default for LocalCleanupClient {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalCleanupClient {
    /// Creates a client using [`resolve_helper_path`], [`DEFAULT_IDLE_UNLOAD`],
    /// and [`LOCAL_REQUEST_TIMEOUT`].
    pub fn new() -> Self {
        Self::with_config(None, DEFAULT_IDLE_UNLOAD, LOCAL_REQUEST_TIMEOUT)
    }

    /// Creates a client with explicit helper path, idle-unload, and timeout.
    pub fn with_config(
        helper_override: Option<PathBuf>,
        idle_unload: Duration,
        timeout: Duration,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                helper_override,
                idle_unload,
                timeout,
                state: Mutex::new(None),
                reaper: Mutex::new(None),
            }),
        }
    }

    /// Sends one cleanup request against `model_path`.
    ///
    /// Dropping the returned future kills the in-flight helper so cancellation
    /// never leaves a background decode burning CPU or GPU.
    pub async fn clean(
        &self,
        model_path: &Path,
        transcript: &str,
        app_name: Option<&str>,
    ) -> Result<String, CleanupError> {
        let mut guard = self.inner.state.lock().await;
        // Take ownership out of the mutex while the request runs. If this
        // future is dropped mid-request (cancellation), `kill_on_drop(true)`
        // kills the child immediately without poisoning or blocking the lock.
        let mut helper = match guard.take() {
            Some(existing) if existing.model_path == model_path => existing,
            Some(stale) => {
                drop(stale);
                self.spawn_helper(model_path)?
            }
            None => self.spawn_helper(model_path)?,
        };

        let request = HelperRequest {
            transcript: transcript.to_owned(),
            app_name: app_name.map(str::to_owned),
            timeout_ms: u64::try_from(self.inner.timeout.as_millis()).unwrap_or(u64::MAX),
        };
        let line = serde_json::to_string(&request)
            .map_err(|error| CleanupError::Transport(error.to_string()))?;

        let started = Instant::now();
        let exchange = async {
            helper
                .stdin
                .write_all(line.as_bytes())
                .await
                .map_err(|error| {
                    CleanupError::Transport(format!("Helper write failed: {error}"))
                })?;
            helper.stdin.write_all(b"\n").await.map_err(|error| {
                CleanupError::Transport(format!("Helper write failed: {error}"))
            })?;
            helper.stdin.flush().await.map_err(|error| {
                CleanupError::Transport(format!("Helper flush failed: {error}"))
            })?;
            read_bounded_line(&mut helper.stdout, MAX_RESPONSE_LINE_BYTES).await
        };

        let raw_line = match tokio::time::timeout(self.inner.timeout, exchange).await {
            Ok(Ok(line)) => line,
            Ok(Err(error)) => {
                // Helper died or broke protocol; capture any stderr reason before dropping kills it.
                let detail = read_stderr_tail(&mut helper.stderr).await;
                let error = match detail {
                    Some(stderr) => CleanupError::Transport(format!("{error} ({stderr})")),
                    None => error,
                };
                tracing::warn!(%error, "local cleanup helper failed");
                return Err(error);
            }
            Err(_) => {
                tracing::warn!(
                    timeout_ms = self.inner.timeout.as_millis() as u64,
                    "local cleanup helper timed out"
                );
                return Err(CleanupError::Transport("The request timed out.".to_owned()));
            }
        };

        let response: HelperResponse =
            serde_json::from_str(&raw_line).map_err(|_| CleanupError::Malformed)?;

        helper.last_used = Instant::now();
        *guard = Some(helper);
        drop(guard);
        self.schedule_reaper().await;

        let latency_ms = started.elapsed().as_millis() as u64;
        if response.ok {
            let text = response.text.ok_or(CleanupError::Malformed)?;
            tracing::info!(latency_ms, "local cleanup finished");
            Ok(on_device_content(&text))
        } else {
            let message = response
                .error
                .unwrap_or_else(|| "Local cleanup failed.".to_owned());
            tracing::warn!(latency_ms, %message, "local cleanup returned error");
            Err(CleanupError::Transport(message))
        }
    }

    /// Terminates any running helper process and frees its memory immediately.
    pub async fn unload(&self) {
        let mut guard = self.inner.state.lock().await;
        if let Some(mut helper) = guard.take() {
            helper.terminate();
            let _ = helper.child.wait().await;
        }
        if let Some(reaper) = self.inner.reaper.lock().await.take() {
            reaper.abort();
        }
    }

    fn spawn_helper(&self, model_path: &Path) -> Result<RunningHelper, CleanupError> {
        let helper_path = self
            .inner
            .helper_override
            .clone()
            .or_else(resolve_helper_path)
            .ok_or_else(|| {
                CleanupError::Transport("Local cleanup helper is not installed.".to_owned())
            })?;
        let mut cmd = Command::new(&helper_path);
        cmd.arg("--model")
            .arg(model_path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd.spawn().map_err(|error| {
            CleanupError::Transport(format!("Could not start local cleanup helper: {error}"))
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| CleanupError::Transport("Helper stdin unavailable.".to_owned()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| CleanupError::Transport("Helper stdout unavailable.".to_owned()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| CleanupError::Transport("Helper stderr unavailable.".to_owned()))?;
        tracing::info!(helper = %helper_path.display(), "spawned local cleanup helper");
        Ok(RunningHelper {
            model_path: model_path.to_path_buf(),
            child,
            stdin,
            stdout: BufReader::new(stdout),
            stderr,
            last_used: Instant::now(),
        })
    }

    async fn schedule_reaper(&self) {
        let mut slot = self.inner.reaper.lock().await;
        if let Some(existing) = slot.as_ref()
            && !existing.is_finished()
        {
            return;
        }
        let inner = Arc::clone(&self.inner);
        *slot = Some(tokio::spawn(async move {
            loop {
                tokio::time::sleep(inner.idle_unload / 2).await;
                let mut guard = inner.state.lock().await;
                match guard.as_ref() {
                    Some(helper) if helper.last_used.elapsed() >= inner.idle_unload => {
                        tracing::info!("unloading idle local cleanup helper");
                        if let Some(mut helper) = guard.take() {
                            helper.terminate();
                            let _ = helper.child.wait().await;
                        }
                        break;
                    }
                    Some(_) => {}
                    None => break,
                }
            }
        }));
    }
}

async fn read_stderr_tail(stderr: &mut ChildStderr) -> Option<String> {
    let mut buf = Vec::new();
    let _ = tokio::time::timeout(
        Duration::from_millis(200),
        stderr.take(MAX_STDERR_BYTES as u64).read_to_end(&mut buf),
    )
    .await;
    let text = String::from_utf8_lossy(&buf);
    let last_line = text
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    Some(last_line.to_owned())
}

async fn read_bounded_line(
    reader: &mut BufReader<ChildStdout>,
    cap: usize,
) -> Result<String, CleanupError> {
    let mut buf = Vec::new();
    loop {
        let available = reader
            .fill_buf()
            .await
            .map_err(|error| CleanupError::Transport(format!("Helper read failed: {error}")))?;
        if available.is_empty() {
            if buf.is_empty() {
                return Err(CleanupError::Transport(
                    "Local cleanup helper exited unexpectedly.".to_owned(),
                ));
            }
            break;
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            if buf.len() + pos > cap {
                return Err(CleanupError::Transport(
                    "Local cleanup response exceeded size limit.".to_owned(),
                ));
            }
            buf.extend_from_slice(&available[..pos]);
            reader.consume(pos + 1);
            break;
        }
        if buf.len() + available.len() > cap {
            return Err(CleanupError::Transport(
                "Local cleanup response exceeded size limit.".to_owned(),
            ));
        }
        buf.extend_from_slice(available);
        let len = available.len();
        reader.consume(len);
    }
    String::from_utf8(buf).map_err(|_| CleanupError::Malformed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serializes tests that write and immediately exec temporary shell scripts
    /// to prevent Linux `ETXTBSY` when another thread forks while a script FD
    /// is still open for writing.
    #[cfg(unix)]
    static SCRIPT_EXEC_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[cfg(unix)]
    #[tokio::test]
    async fn client_exchanges_json_and_unloads_cleanly() {
        use std::os::unix::fs::PermissionsExt;

        let _guard = SCRIPT_EXEC_LOCK.lock().await;
        let dir = tempfile::tempdir().expect("temp dir");
        let helper = dir.path().join("fake-helper");
        let script = r#"#!/bin/sh
while IFS= read -r line; do
  printf '{"ok":true,"text":"Hi Troy."}\n'
done
"#;
        std::fs::write(&helper, script).expect("write helper");
        let mut perms = std::fs::metadata(&helper).expect("meta").permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&helper, perms).expect("chmod");

        let model = dir.path().join("model.gguf");
        std::fs::write(&model, b"fake").expect("write model");

        let client = LocalCleanupClient::with_config(
            Some(helper),
            Duration::from_secs(60),
            Duration::from_secs(5),
        );
        let got = client.clean(&model, "um hi troy", Some("Notes")).await;
        assert_eq!(got, Ok("Hi Troy.".to_owned()));
        client.unload().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn client_times_out_and_recovers_on_next_request() {
        use std::os::unix::fs::PermissionsExt;

        let _guard = SCRIPT_EXEC_LOCK.lock().await;
        let dir = tempfile::tempdir().expect("temp dir");
        let helper = dir.path().join("slow-helper");
        let script = r#"#!/bin/sh
read -r line
sleep 5
"#;
        std::fs::write(&helper, script).expect("write helper");
        let mut perms = std::fs::metadata(&helper).expect("meta").permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&helper, perms).expect("chmod");

        let model = dir.path().join("model.gguf");
        std::fs::write(&model, b"fake").expect("write model");

        let client = LocalCleanupClient::with_config(
            Some(helper),
            Duration::from_secs(60),
            Duration::from_millis(150),
        );
        let err = client.clean(&model, "hi", None).await;
        assert_eq!(
            err,
            Err(CleanupError::Transport("The request timed out.".to_owned()))
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn client_surfaces_stderr_when_helper_exits_unexpectedly() {
        use std::os::unix::fs::PermissionsExt;

        let _guard = SCRIPT_EXEC_LOCK.lock().await;
        let dir = tempfile::tempdir().expect("temp dir");
        let helper = dir.path().join("failing-helper");
        let script = "#!/bin/sh\necho 'failed to load model: test reason' >&2\nexit 1\n";
        std::fs::write(&helper, script).expect("write helper");
        let mut perms = std::fs::metadata(&helper).expect("meta").permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&helper, perms).expect("chmod");

        let model = dir.path().join("model.gguf");
        std::fs::write(&model, b"fake").expect("write model");

        let client = LocalCleanupClient::with_config(
            Some(helper),
            Duration::from_secs(60),
            Duration::from_secs(5),
        );
        let err = client.clean(&model, "hi", None).await;
        let Err(CleanupError::Transport(message)) = err else {
            panic!("expected transport error, got {err:?}");
        };
        assert!(
            message.contains("failed to load model: test reason"),
            "unexpected error: {message}"
        );
    }
}
