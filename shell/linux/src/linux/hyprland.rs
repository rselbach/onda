//! Short, bounded requests to the current Hyprland instance.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

const HYPRLAND_IPC_TIMEOUT: Duration = Duration::from_millis(200);

pub(super) fn socket_path() -> Option<PathBuf> {
    let sig = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").filter(|v| !v.is_empty())?;
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty())?;
    Some(
        PathBuf::from(runtime_dir)
            .join("hypr")
            .join(sig)
            .join(".socket.sock"),
    )
}

pub(super) fn request(socket: &Path, command: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(HYPRLAND_IPC_TIMEOUT))?;
    stream.set_write_timeout(Some(HYPRLAND_IPC_TIMEOUT))?;
    stream.write_all(command)?;
    let mut response = Vec::new();
    stream.read_to_end(&mut response)?;
    Ok(response)
}
