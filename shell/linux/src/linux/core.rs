//! Composes portable Onda services with Linux desktop ports.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use onda_app::{App, Event, EventSink};
use onda_domain::models::Catalog;
use onda_domain::platform::Platform;
use onda_history::HistoryHooks;
use onda_host::runtime::{ComposeParams, ComposedApp, PlatformPorts, compose_app};
use onda_host::sounds::Sounds;
use onda_settings::Settings;

use super::{
    Message,
    hotkeys::{HeldKeys, Hotkeys},
    output::Output,
    send,
    system::{Desktop, Secrets},
};

pub struct Core {
    /// What the app saved. The window keeps the paste shortcut here, which
    /// the core does not own, and the real-GUI tests read it back.
    pub settings: Arc<Settings>,
    pub output: Arc<Output>,
    pub hotkeys: Arc<Hotkeys>,
    pub runtime: tokio::runtime::Runtime,
    host: ComposedApp,
}

impl Drop for Core {
    fn drop(&mut self) {
        self.hotkeys.shutdown();
    }
}

pub fn data_dir() -> anyhow::Result<PathBuf> {
    if let Some(path) = std::env::var_os("ONDA_DATA_DIR").filter(|value| !value.is_empty()) {
        return Ok(path.into());
    }
    let root = std::env::var_os("XDG_DATA_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(|home| PathBuf::from(home).join(".local/share"))
        })
        .ok_or_else(|| anyhow::anyhow!("No application data directory"))?;
    Ok(root.join("onda"))
}

impl Core {
    pub fn new(events: async_channel::Sender<Message>) -> anyhow::Result<Self> {
        let mut platform = if super::output::needs_portal_keyboard() {
            Platform::linux_with_paste_permission()
        } else {
            Platform::linux()
        };
        platform.right_alt_tap_only = super::process::wayland()
            && super::process::wayland_globals_match(|globals| {
                globals
                    .iter()
                    .any(|g| g.interface == "xx_hotkey_manager_v1")
            })
            && !super::hotkeys::hyprland_hold_available();
        let language = std::env::var("LANG")
            .ok()
            .and_then(|locale| locale.split(['_', '.', '-']).next().map(str::to_owned));
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        let held = Arc::new(HeldKeys::default());
        let needs_portal = platform.typing_permission.is_some();
        let download_events = events.clone();
        let device_events = events.clone();
        let port_events = events.clone();
        let sink_events = events;
        let mut built_output: Option<Arc<Output>> = None;
        let mut built_hotkeys: Option<Arc<Hotkeys>> = None;
        let host = compose_app(ComposeParams {
            data_dir: data_dir()?,
            os_language: language,
            platform,
            catalog: Catalog::new(None),
            app_version: env!("ONDA_VERSION").into(),
            runtime: runtime.handle().clone(),
            device_poll_interval: Duration::from_secs(2),
            manifest: onda_asr_gguf::manifest,
            prepare_models_dir: |_: &Path| {},
            engine_factory: |_| Box::new(onda_asr_gguf::engine) as onda_adapters::EngineFactory,
            on_download: move |_| {
                Arc::new(move |update| send(&download_events, Message::Download(update)))
                    as onda_adapters::DownloadListener
            },
            on_devices_changed: move |_| {
                Arc::new(move |_| send(&device_events, Message::DevicesChanged))
                    as Arc<dyn Fn(onda_audio::DeviceChange) + Send + Sync>
            },
            build_ports: |ctx: onda_host::runtime::ComposeContext<'_>| {
                let output = Arc::new(Output::new(
                    ctx.runtime.clone(),
                    ctx.paths.root(),
                    needs_portal,
                    held.clone(),
                    ctx.settings.clone(),
                ));
                let desktop = Arc::new(Desktop {
                    events: port_events.clone(),
                    output: output.clone(),
                });
                let hotkeys = Arc::new(Hotkeys::new(
                    ctx.runtime,
                    port_events.clone(),
                    held,
                    ctx.settings.first_run_pending(),
                ));
                let updater = super::updates::Updates::new(
                    ctx.paths.root(),
                    port_events.clone(),
                    ctx.runtime,
                )?;
                built_output = Some(output.clone());
                built_hotkeys = Some(hotkeys.clone());
                Ok(PlatformPorts {
                    text_output: output,
                    permissions: desktop.clone(),
                    media: Some(super::media::start(ctx.paths.root())),
                    sounds: Arc::new(Sounds::start()),
                    power: desktop.clone(),
                    hotkeys,
                    notifier: desktop.clone(),
                    login_item: desktop.clone(),
                    updater: Arc::new(updater),
                    files: desktop,
                    on_device: None,
                    secrets: Arc::new(Secrets {
                        application: super::application_id(),
                    }),
                    history_hooks: Box::new(Hooks(port_events)),
                    event_sink: Arc::new(Sink(sink_events)),
                })
            },
        })?;
        let settings = host.settings.clone();
        let output = built_output.ok_or_else(|| anyhow::anyhow!("output port missing"))?;
        let hotkeys = built_hotkeys.ok_or_else(|| anyhow::anyhow!("hotkeys port missing"))?;
        Ok(Self {
            settings,
            output,
            hotkeys,
            runtime,
            host,
        })
    }

    pub fn with_app(&self, command: impl FnOnce(&App)) {
        self.host.with_app(command);
    }

    pub fn shutdown(&self) {
        self.host.shutdown_on(self.runtime.handle());
    }
}

struct Sink(async_channel::Sender<Message>);
impl EventSink for Sink {
    fn emit(&self, event: Event) {
        send(&self.0, Message::Core(event));
    }
}

struct Hooks(async_channel::Sender<Message>);
impl HistoryHooks for Hooks {
    fn history_changed(&self) {
        send(&self.0, Message::Core(Event::HistoryChanged));
    }
    fn exclude_from_backup(&self, _: &Path) -> std::io::Result<()> {
        Ok(())
    }
}
