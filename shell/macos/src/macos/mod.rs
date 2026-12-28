//! macOS desktop host entry point and native system integrations.

mod app;
mod guide;
mod hotkeys;
mod logging;
mod media;
mod output_mute;
mod ports;
mod status_menu;
mod swift_bridges;
mod sys;
mod text_output;
mod tray;

/// Initializes logging and runs the Blood desktop on the main thread.
pub fn run() {
    logging::init();
    let result = onda_host::desktop::run_on_current_thread(Box::new(app::HostBridge::new()));
    app::stop();
    if let Err(error) = result {
        tracing::error!(%error, "Blood desktop stopped");
        std::process::exit(2);
    }
}
