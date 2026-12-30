//! Linux shell, kept separate from macOS and the platform-neutral core.

mod clipboard;
mod core;
#[allow(unsafe_code)]
mod desktop;
mod field;
mod host;
mod hotkeys;
mod hyprland;
mod media;
mod output;
mod portal;
mod process;
mod system;
mod target;
mod tray;
mod updates;

use std::cell::RefCell;
use std::rc::Rc;

use gio::prelude::*;

const APP_ID: &str = "com.rselbach.onda";

enum Message {
    Desktop([String; 3]),
    DesktopClosed,
    Core(onda_app::Event),
    Hotkey(onda_app::HotkeyEvent),
    Download(onda_app::seams::DownloadUpdate),
    DevicesChanged,
    UpdaterChanged,
    ShortcutStatus(String),
    /// The portal can grant a different binding from the requested keys.
    PortalShortcut(String),
    /// The desktop refused the dictation shortcut; the text says why, and
    /// the status tells the core whether another application holds it.
    ShortcutUnavailable(String, i32),
    Notice(String, String),
    Inhibit(Option<String>),
    Tray(tray::Command),
}

fn send(sender: &async_channel::Sender<Message>, message: Message) {
    if sender.try_send(message).is_err() {
        tracing::debug!("shell event receiver closed");
    }
}

fn application_id() -> String {
    // Scratch runs isolate both application activation and stored credentials.
    match std::env::var_os("ONDA_DATA_DIR").filter(|value| !value.is_empty()) {
        Some(path) => {
            use std::hash::{Hash, Hasher};
            let mut hash = std::hash::DefaultHasher::new();
            path.hash(&mut hash);
            format!("{APP_ID}.scratch.h{:x}", hash.finish())
        }
        None => APP_ID.into(),
    }
}

pub fn run() -> glib::ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "onda=info".into()),
        )
        .init();
    let args: Vec<String> = std::env::args().collect();
    if args.len() == 2 && args[1] == "--version" {
        println!("Onda {}", env!("ONDA_VERSION"));
        return glib::ExitCode::SUCCESS;
    }
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!(
            "Onda — local dictation\n\nonda [--background]\nonda --version\nonda --start | --stop | --toggle | --cancel | --paste-last | --status | --quit\n\nControl commands require a running Onda. ONDA_DATA_DIR selects a separate data directory."
        );
        return glib::ExitCode::SUCCESS;
    }
    let id = application_id();
    let control_only = args.get(1).is_some_and(|arg| {
        matches!(
            arg.as_str(),
            "--start" | "--stop" | "--toggle" | "--cancel" | "--paste-last" | "--status" | "--quit"
        )
    });
    let mut flags = gio::ApplicationFlags::HANDLES_COMMAND_LINE;
    if control_only {
        flags |= gio::ApplicationFlags::IS_LAUNCHER;
    }
    let application = gio::Application::builder()
        .application_id(id)
        .flags(flags)
        .build();
    let state: Rc<RefCell<Option<Rc<host::Host>>>> = Rc::default();
    let holder: Rc<RefCell<Option<gio::ApplicationHoldGuard>>> = Rc::default();
    let command_state = state.clone();
    application.connect_command_line(move |application, command| {
        let arguments = command.arguments();
        let argument = arguments.get(1).and_then(|arg| arg.to_str()).unwrap_or("");
        let control = matches!(
            argument,
            "--start" | "--stop" | "--toggle" | "--cancel" | "--paste-last" | "--status" | "--quit"
        );
        if arguments.len() > 2 || (!argument.is_empty() && argument != "--background" && !control) {
            command.printerr_literal("Unknown arguments; run onda --help.\n");
            return glib::ExitCode::from(2);
        }
        if control && !command.is_remote() {
            command.printerr_literal("Onda is not running. Open Onda first.\n");
            return glib::ExitCode::FAILURE;
        }
        let is_launch = command_state.borrow().is_none();
        if is_launch {
            match host::Host::new(application) {
                Ok(window) => {
                    *holder.borrow_mut() = Some(application.hold());
                    *command_state.borrow_mut() = Some(window);
                }
                Err(error) => {
                    command.printerr_literal(&format!("Could not start Onda: {error:#}\n"));
                    return glib::ExitCode::FAILURE;
                }
            }
        }
        if let Some(window) = command_state.borrow().as_ref() {
            if matches!(argument, "--start" | "--stop" | "--toggle" | "--paste-last") {
                window.core.output.held.update(false);
            }
            match argument {
                "--start" => window.core.with_app(|app| app.start_dictation()),
                "--stop" => window.core.with_app(|app| app.stop_dictation()),
                "--toggle" => window.core.with_app(|app| app.toggle_dictation_from_menu()),
                "--cancel" => window.core.with_app(|app| app.cancel_dictation()),
                "--paste-last" => window.core.with_app(|app| app.deliver_last_transcript()),
                "--quit" => application.quit(),
                "--status" => command.print_literal(&format!("{}\n", window.status())),
                "--background" => {}
                _ if is_launch => {
                    if window.core.settings.main_window_open()
                        && !window.core.settings.first_run_pending()
                    {
                        window.present();
                    }
                }
                _ => window.present(),
            }
        }
        glib::ExitCode::SUCCESS
    });
    application.connect_shutdown(move |_| {
        if let Some(window) = state.borrow_mut().take() {
            window.core.shutdown();
        }
    });
    application.run()
}
