//! Hyprland reports modifier taps only on release over xx-hotkey-v1.
//! Keep its reservation, but take the actual edges from a non-consuming
//! Lua binding. The compositor sends only gesture labels over socket2.

use std::io::{self, BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::OnceLock;

use super::{HyprlandBind, Signal, Taken, conflict};
use crate::linux::hyprland::{request, socket_path};
use onda_domain::hotkey::Shortcut;

pub(crate) fn available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let (Some(socket), Ok(display)) = (socket_path(), std::env::var("WAYLAND_DISPLAY")) else {
            return false;
        };
        // An inherited instance signature can belong to an outer compositor.
        let probe = br#"/repl return hl.bind and hl.on and hl.is_key_down
            and hl.dsp.event and os.getenv("WAYLAND_DISPLAY")"#;
        request(&socket, probe).is_ok_and(|reply| reply == display.as_bytes())
            && socket.with_file_name(".socket2.sock").exists()
    })
}

pub(super) struct Binding {
    socket: PathBuf,
    id: String,
    stream: BufReader<UnixStream>,
    partial: Vec<u8>,
}

impl Binding {
    pub(super) fn install(shortcut: &Shortcut) -> anyhow::Result<Self> {
        let socket = socket_path().ok_or_else(|| anyhow::anyhow!("missing Hyprland socket"))?;
        let stream = UnixStream::connect(socket.with_file_name(".socket2.sock"))?;
        stream.set_nonblocking(true)?;
        // We own the Wayland reservation. Reap any handle left by a crash.
        request(
            &socket,
            b"/eval if onda_right_alt then onda_right_alt.remove() end",
        )?;
        // Hyprland's protocol conflict check can miss a sided modifier
        // represented as a modifier mask instead of a regular key.
        let binds: Vec<HyprlandBind> = serde_json::from_slice(&request(&socket, b"j/binds")?)?;
        if let Some(detail) = conflict(&binds, shortcut) {
            return Err(Taken(Some(format!("\"{detail}\" already uses it"))).into());
        }
        let binding = Self {
            socket,
            id: format!("onda-{}-", uuid::Uuid::new_v4()),
            stream: BufReader::new(stream),
            partial: Vec::new(),
        };
        let script = concat!("/repl ", include_str!("right_alt.lua"))
            .replace("@ID@", &binding.id)
            .replace("@PID@", &std::process::id().to_string());
        let response = request(&binding.socket, script.as_bytes())?;
        anyhow::ensure!(
            response == b"bound",
            "Hyprland refused Right Alt: {}",
            String::from_utf8_lossy(&response)
        );
        Ok(binding)
    }

    pub(super) fn socket(&self) -> &UnixStream {
        self.stream.get_ref()
    }

    pub(super) fn next(&mut self) -> io::Result<Option<Signal>> {
        loop {
            match self.stream.read_until(b'\n', &mut self.partial) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                Err(e) => return Err(e),
                Ok(_) => {}
            }
            let signal = parse(&self.partial, &self.id);
            self.partial.clear();
            if signal.is_some() {
                return Ok(signal);
            }
        }
    }
}

impl Drop for Binding {
    fn drop(&mut self) {
        let remove = format!(
            r#"/eval if onda_right_alt and onda_right_alt.id == "{}" then onda_right_alt.remove() end"#,
            self.id
        );
        if let Err(error) = request(&self.socket, remove.as_bytes()) {
            tracing::warn!(%error, "could not remove Right Alt binding");
        }
    }
}

fn parse(line: &[u8], id: &str) -> Option<Signal> {
    if line == b"configreloaded>>\n" {
        return Some(Signal::Reloaded);
    }
    match line
        .strip_prefix(b"custom>>")?
        .strip_prefix(id.as_bytes())?
    {
        b"down\n" => Some(Signal::RightAlt(true)),
        b"up\n" => Some(Signal::RightAlt(false)),
        b"chord\n" => Some(Signal::Chord),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn socket_handles_split_edges_unrelated_events_reload_and_disconnect() {
        let (stream, mut writer) = UnixStream::pair().unwrap();
        stream.set_nonblocking(true).unwrap();
        let mut binding = Binding {
            socket: PathBuf::new(),
            id: "onda-troy-".into(),
            stream: BufReader::new(stream),
            partial: Vec::new(),
        };
        writer
            .write_all(b"custom>>onda-old-down\ncustom>>onda-troy-do")
            .unwrap();
        assert_eq!(binding.next().unwrap(), None);
        writer
            .write_all(b"wn\ncustom>>onda-troy-chord\nconfigreloaded>>\n")
            .unwrap();
        assert_eq!(binding.next().unwrap(), Some(Signal::RightAlt(true)));
        assert_eq!(binding.next().unwrap(), Some(Signal::Chord));
        assert_eq!(binding.next().unwrap(), Some(Signal::Reloaded));
        drop(writer);
        assert_eq!(
            binding.next().unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }
}
