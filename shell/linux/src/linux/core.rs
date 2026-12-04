//! Composes portable Onda services with Linux desktop ports.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use onda_adapters::{
    CloudCleanup, DataPaths, DownloadListener, History, Microphone, Models, SettingsAdapter,
    forward_audio_events, forward_download_events,
};
use onda_app::{App, Event, EventSink, Ports};
use onda_audio::{AudioCapture, AudioDeviceEvents, DeviceSelection, PollingDeviceEvents};
use onda_domain::{models::Catalog, platform::Platform};
use onda_history::{HistoryHooks, HistoryStore};
use onda_settings::Settings;

use super::{
    Message,
    hotkeys::{HeldKeys, Hotkeys},
    output::Output,
    send, speech,
    system::{Desktop, Secrets},
};

pub struct Core {
    pub app: App,
    /// What the app saved. The window keeps the paste shortcut here, which
    /// the core does not own, and the real-GUI tests read it back.
    pub settings: Arc<Settings>,
    pub output: Arc<Output>,
    hotkeys: Arc<Hotkeys>,
    pub runtime: tokio::runtime::Runtime,
    _devices: PollingDeviceEvents,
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
        let paths = DataPaths::new(data_dir()?);
        std::fs::create_dir_all(paths.root())?;
        let settings = Arc::new(Settings::open(paths.settings_file()));
        settings.canonicalize()?;
        let platform = if super::output::needs_portal_keyboard() {
            Platform::linux_with_paste_permission()
        } else {
            Platform::linux()
        };
        let catalog = Catalog::gguf();
        let language = std::env::var("LANG")
            .ok()
            .and_then(|locale| locale.split(['_', '.', '-']).next().map(str::to_owned));
        let source = Arc::new(SettingsAdapter::new(
            settings.clone(),
            catalog.clone(),
            language,
            platform.default_shortcut,
        ));
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        let (manager, downloads) =
            onda_models::ModelManager::new(paths.models_dir(), speech::manifest)?;
        let download_events = events.clone();
        let listener: DownloadListener =
            Arc::new(move |update| send(&download_events, Message::Download(update)));
        forward_download_events(runtime.handle(), downloads, listener.clone());
        let models = Models::new(
            manager,
            catalog.clone(),
            Box::new(speech::engine),
            runtime.handle().clone(),
            listener,
        );
        let (capture, audio_events) =
            AudioCapture::new(DeviceSelection::from_setting(&settings.input_device_uid()))?;
        let mut devices = PollingDeviceEvents::new(Duration::from_secs(2));
        let device_events = events.clone();
        devices.subscribe(
            capture
                .device_change_sink()
                .with_listener(Arc::new(move |_| {
                    send(&device_events, Message::DevicesChanged)
                })),
        );
        let held = Arc::new(HeldKeys::default());
        let needs_portal = platform.typing_permission.is_some();
        let output = Arc::new(Output::new(
            runtime.handle().clone(),
            events.clone(),
            paths.root(),
            needs_portal,
            held.clone(),
            settings.clone(),
        ));
        let desktop = Arc::new(Desktop {
            events: events.clone(),
            output: output.clone(),
        });
        let hotkeys = Arc::new(Hotkeys::new(runtime.handle(), events.clone(), held));
        let updater = super::updates::Updates::new(paths.root(), events.clone(), runtime.handle())?;
        let app = App::start_on(
            runtime.handle(),
            Ports {
                text_output: output.clone(),
                permissions: desktop.clone(),
                media: Some(super::media::start(paths.root())),
                sounds: Arc::new(super::sounds::start()),
                power: desktop.clone(),
                hotkeys: hotkeys.clone(),
                notifier: desktop.clone(),
                login_item: desktop.clone(),
                updater: Arc::new(updater),
                files: desktop,
                audio: Arc::new(Microphone::new(capture)),
                models: Arc::new(models),
                catalog,
                history: Arc::new(History::new(
                    Arc::new(HistoryStore::new(
                        paths.history_dir(),
                        Hooks(events.clone()),
                    )),
                    settings.clone(),
                )),
                cleanup: Arc::new(CloudCleanup::new(
                    onda_cleanup::CleanupClient::new()?,
                    None,
                    platform.computer_term,
                )),
                secrets: Arc::new(Secrets {
                    application: super::application_id(),
                }),
                settings: source,
                platform,
                app_version: env!("ONDA_VERSION").into(),
            },
            Arc::new(Sink(events)),
        );
        forward_audio_events(audio_events, app.audio_signals());
        Ok(Self {
            app,
            settings,
            output,
            hotkeys,
            runtime,
            _devices: devices,
        })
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
