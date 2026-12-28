//! Now-playing control via `mediaremote-adapter`'s Perl helper and CoreAudio
//! output-mute fallback (MEDIA-1, MEDIA-5).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
use objc2_foundation::{NSPoint, NSProcessInfo};
use onda_app::ports::{MediaControl, NowPlaying};
use serde::Deserialize;

use super::{output_mute, sys};

const PERL: &str = "/usr/bin/perl";
const LIBRARY_NAME: &str = "libMediaRemoteAdapter.dylib";
const BUNDLED_SCRIPT: &str = "MediaRemoteAdapter/run.pl";
const BUILT_SUBPATH: &str = "build/mediaremote-adapter";

pub struct MacMediaControl {
    library: PathBuf,
    script: PathBuf,
    mute_record: PathBuf,
}

impl MacMediaControl {
    pub fn new(mute_record: PathBuf) -> Option<Self> {
        let (library, script) = locate_adapter()?;
        Some(Self {
            library,
            script,
            mute_record,
        })
    }

    fn helper(&self, command: &str) -> HelperRun {
        HelperRun::run(
            Path::new(PERL),
            &[
                self.script.to_string_lossy().as_ref(),
                self.library.to_string_lossy().as_ref(),
                command,
            ],
            HelperRun::TIMEOUT,
            HelperRun::KILL_GRACE,
        )
    }

    fn command(&self, name: &str) -> bool {
        let run = self.helper(name);
        if !run.succeeded {
            tracing::warn!(command = name, failure = %run.failure, "media command failed");
        }
        run.succeeded
    }
}

impl MediaControl for MacMediaControl {
    fn now_playing(&self) -> NowPlaying {
        let run = self.helper("get");
        if !run.succeeded {
            return NowPlaying::Failed {
                reason: run.failure,
            };
        }
        let Some(line) = NowPlayingLine::first(&run.output) else {
            return NowPlaying::NoTrack;
        };
        let payload = match serde_json::from_str::<NowPlayingLine>(line) {
            Ok(decoded) => decoded.payload,
            Err(error) => {
                return NowPlaying::Failed {
                    reason: format!("could not decode the now-playing track: {error}"),
                };
            }
        };
        tracing::info!(
            player = payload.bundle_identifier.as_deref().unwrap_or("unknown"),
            is_playing = ?payload.is_playing,
            playback_rate = ?payload.playback_rate,
            "now playing"
        );
        NowPlaying::Track {
            is_playing: payload.is_playing,
            playback_rate: payload.playback_rate,
        }
    }

    fn pause(&self) -> bool {
        self.command("pause")
    }

    fn play(&self) -> bool {
        self.command("play")
    }

    fn play_pause_key(&self) -> bool {
        let posted = post_media_key(sys::NX_KEYTYPE_PLAY, true)
            && post_media_key(sys::NX_KEYTYPE_PLAY, false);
        if !posted {
            tracing::warn!("could not post the play/pause key");
        }
        posted
    }

    fn mute_audible_output(&self) -> Option<u32> {
        output_mute::mute_if_audible(&self.mute_record)
    }

    fn unmute_output(&self, device: u32) -> bool {
        output_mute::unmute(device, &self.mute_record)
    }
}

fn locate_adapter() -> Option<(PathBuf, PathBuf)> {
    let exe = std::env::current_exe().ok()?;
    let bin_dir = exe.parent()?;
    let bundled_lib = bin_dir.join("../Frameworks").join(LIBRARY_NAME);
    let bundled_script = bin_dir.join("../Resources").join(BUNDLED_SCRIPT);
    if bundled_lib.is_file() && bundled_script.is_file() {
        return Some((bundled_lib, bundled_script));
    }
    let dev_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(BUILT_SUBPATH);
    let dev_lib = dev_dir.join(LIBRARY_NAME);
    let dev_script = dev_dir.join("run.pl");
    if dev_lib.is_file() && dev_script.is_file() {
        return Some((dev_lib, dev_script));
    }
    tracing::error!("MediaRemoteAdapter library or script not found; media pause unavailable");
    None
}

fn post_media_key(key: i32, down: bool) -> bool {
    let state = if down { sys::NX_KEYDOWN } else { sys::NX_KEYUP };
    let data1 = ((key << 16) | (state << 8)) as isize;
    let timestamp = NSProcessInfo::processInfo().systemUptime();
    let Some(event) = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
        NSEventType::SystemDefined,
        NSPoint::new(0.0, 0.0),
        NSEventModifierFlags::empty(),
        timestamp,
        0,
        None,
        sys::NX_SUBTYPE_AUX_CONTROL_BUTTONS,
        data1,
        -1,
    ) else {
        return false;
    };
    let Some(cg_event) = event.CGEvent() else {
        return false;
    };
    let raw = objc2::rc::Retained::as_ptr(&cg_event) as sys::CGEventRef;
    unsafe { sys::CGEventPost(sys::K_CG_HID_EVENT_TAP, raw) };
    true
}

#[derive(Debug, Deserialize)]
struct NowPlayingLine {
    payload: Payload,
}

#[derive(Debug, Deserialize)]
struct Payload {
    #[serde(rename = "isPlaying")]
    is_playing: Option<bool>,
    #[serde(rename = "playbackRate")]
    playback_rate: Option<f64>,
    #[serde(rename = "bundleIdentifier")]
    bundle_identifier: Option<String>,
}

impl NowPlayingLine {
    fn first(output: &[u8]) -> Option<&str> {
        let text = std::str::from_utf8(output).ok()?;
        let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
        (line != "NIL").then_some(line)
    }
}

struct HelperRun {
    output: Vec<u8>,
    failure: String,
    succeeded: bool,
}

impl HelperRun {
    const TIMEOUT: Duration = Duration::from_secs(5);
    const KILL_GRACE: Duration = Duration::from_millis(500);
    const MAX_OUTPUT_BYTES: usize = 4 * 1024 * 1024;

    fn run(executable: &Path, arguments: &[&str], timeout: Duration, kill_grace: Duration) -> Self {
        let mut child = match Command::new(executable)
            .args(arguments)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LANG", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(error) => {
                return Self {
                    output: Vec::new(),
                    failure: error.to_string(),
                    succeeded: false,
                };
            }
        };

        let out_rx = drain_pipe(child.stdout.take());
        let err_rx = drain_pipe(child.stderr.take());
        let (timed_out, status) = wait_with_timeout(&mut child, timeout, kill_grace);
        let output = out_rx.recv().unwrap_or_default();
        let errors = String::from_utf8_lossy(&err_rx.recv().unwrap_or_default())
            .trim()
            .to_owned();

        if timed_out {
            return Self {
                output,
                failure: "helper timed out and was stopped".to_owned(),
                succeeded: false,
            };
        }
        match status.and_then(|s| s.code()) {
            Some(0) => Self {
                output,
                failure: String::new(),
                succeeded: true,
            },
            Some(code) => Self {
                output,
                failure: format!("helper exited with status {code}: {errors}"),
                succeeded: false,
            },
            None => Self {
                output,
                failure: format!("helper terminated: {errors}"),
                succeeded: false,
            },
        }
    }
}

fn drain_pipe<R: Read + Send + 'static>(pipe: Option<R>) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut buffered = Vec::new();
        if let Some(mut reader) = pipe {
            let mut chunk = [0u8; 65_536];
            while let Ok(read) = reader.read(&mut chunk) {
                if read == 0 {
                    break;
                }
                let remaining = HelperRun::MAX_OUTPUT_BYTES.saturating_sub(buffered.len());
                if remaining > 0 {
                    buffered.extend_from_slice(&chunk[..read.min(remaining)]);
                }
            }
        }
        let _ = tx.send(buffered);
    });
    rx
}

fn wait_with_timeout(
    child: &mut Child,
    timeout: Duration,
    kill_grace: Duration,
) -> (bool, Option<std::process::ExitStatus>) {
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return (false, Some(status));
        }
        if Instant::now() >= deadline {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    unsafe { sys::kill(child.id() as i32, 15) };
    let kill_deadline = Instant::now() + kill_grace;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return (true, Some(status));
        }
        if Instant::now() >= kill_deadline {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    let _ = child.kill();
    let status = child.wait().ok();
    (true, status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_exits_zero_with_output() {
        let run = HelperRun::run(
            Path::new("/bin/sh"),
            &["-c", "echo Greendale"],
            HelperRun::TIMEOUT,
            HelperRun::KILL_GRACE,
        );
        assert!(run.succeeded);
        assert_eq!(String::from_utf8_lossy(&run.output), "Greendale\n");
    }

    #[test]
    fn failing_helper_reports_status_and_stderr() {
        let run = HelperRun::run(
            Path::new("/bin/sh"),
            &["-c", "echo 'Chang was here' >&2; exit 3"],
            HelperRun::TIMEOUT,
            HelperRun::KILL_GRACE,
        );
        assert!(!run.succeeded);
        assert_eq!(run.failure, "helper exited with status 3: Chang was here");
    }

    #[test]
    fn output_larger_than_pipe_buffer_drains_and_caps() {
        let run = HelperRun::run(
            Path::new("/bin/sh"),
            &["-c", "exec head -c 5000000 /dev/zero"],
            Duration::from_secs(3),
            HelperRun::KILL_GRACE,
        );
        assert!(run.succeeded);
        assert_eq!(run.output.len(), HelperRun::MAX_OUTPUT_BYTES);
    }

    #[test]
    fn stuck_helper_stops_after_timeout() {
        for script in ["exec sleep 10", "trap '' TERM; exec sleep 10"] {
            let started = Instant::now();
            let run = HelperRun::run(
                Path::new("/bin/sh"),
                &["-c", script],
                Duration::from_millis(200),
                Duration::from_millis(200),
            );
            assert!(!run.succeeded);
            assert_eq!(run.failure, "helper timed out and was stopped");
            assert!(started.elapsed() < Duration::from_secs(3));
        }
    }

    #[test]
    fn missing_helper_fails() {
        let run = HelperRun::run(
            Path::new("/nonexistent/greendale"),
            &[],
            HelperRun::TIMEOUT,
            HelperRun::KILL_GRACE,
        );
        assert!(!run.succeeded);
        assert!(!run.failure.is_empty());
    }

    #[test]
    fn helper_runs_with_sanitized_env() {
        let run = HelperRun::run(
            Path::new("/usr/bin/env"),
            &[],
            HelperRun::TIMEOUT,
            HelperRun::KILL_GRACE,
        );
        assert!(run.succeeded);
        let mut vars: Vec<&str> = std::str::from_utf8(&run.output).unwrap().lines().collect();
        vars.sort_unstable();
        assert_eq!(vars, ["LANG=C", "PATH=/usr/bin:/bin"]);
    }

    #[test]
    fn now_playing_line_and_decode() {
        assert_eq!(NowPlayingLine::first(b""), None);
        assert_eq!(NowPlayingLine::first(b"NIL\n"), None);
        assert_eq!(NowPlayingLine::first(b"  NIL  \n"), None);
        assert_eq!(
            NowPlayingLine::first(b"\n   \n{\"payload\":{}}\nmore\n"),
            Some("{\"payload\":{}}")
        );
        let json = br#"{"payload":{"title":"Daybreak","playbackRate":1.0,"bundleIdentifier":"com.apple.Music"}}"#;
        let payload = serde_json::from_slice::<NowPlayingLine>(json)
            .unwrap()
            .payload;
        assert_eq!(payload.is_playing, None);
        assert_eq!(payload.playback_rate, Some(1.0));
        assert_eq!(
            payload.bundle_identifier.as_deref(),
            Some("com.apple.Music")
        );
    }
}
