//! Onda's Linux desktop entry point.

#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "linux")]
fn main() -> glib::ExitCode {
    linux::run()
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("The Linux host is available on Linux. Use shell/macos on macOS.");
}
