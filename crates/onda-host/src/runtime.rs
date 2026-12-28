//! Shared composition root wiring portable Onda crates for any desktop host.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use onda_adapters::{
    CloudCleanup, DataPaths, DownloadListener, EngineFactory, History, LocalCleanup,
    LocalDownloadListener, Microphone, Models, SettingsAdapter, forward_audio_events,
    forward_download_events, forward_local_download_events,
};
use onda_app::ports::{
    Files, HotkeySource, LoginItem, MediaControl, Notifier, OnDeviceModel, Permissions, Power,
    SoundPlayer, TextOutput, Updater,
};
use onda_app::seams::{DownloadUpdate, SettingsSource};
use onda_app::{App, EventSink, Ports};
use onda_asr::ModelManifest;
use onda_audio::{AudioCapture, AudioDeviceEvents, DeviceSelection, PollingDeviceEvents};
use onda_cleanup::CleanupClient;
use onda_cleanup_local::CleanupModelId;
use onda_domain::models::{Catalog, ModelId};
use onda_domain::platform::Platform;
use onda_history::{HistoryHooks, HistoryStore};
use onda_models::ModelManager;
use onda_settings::Settings;
use tokio::runtime::Handle;

/// Host-supplied platform ports passed into [`compose_app`].
pub struct PlatformPorts {
    /// Text delivery and target inspection.
    pub text_output: Arc<dyn TextOutput>,
    /// OS privacy permissions.
    pub permissions: Arc<dyn Permissions>,
    /// Optional now-playing media control.
    pub media: Option<Arc<dyn MediaControl>>,
    /// Sound cue playback.
    pub sounds: Arc<dyn SoundPlayer>,
    /// Idle-sleep prevention.
    pub power: Arc<dyn Power>,
    /// Global shortcut and cancel-key source.
    pub hotkeys: Arc<dyn HotkeySource>,
    /// System notifications.
    pub notifier: Arc<dyn Notifier>,
    /// Login-item / autostart registry.
    pub login_item: Arc<dyn LoginItem>,
    /// Updater implementation.
    pub updater: Arc<dyn Updater>,
    /// File reveal/open services.
    pub files: Arc<dyn Files>,
    /// Optional on-device cleanup model.
    pub on_device: Option<Arc<dyn OnDeviceModel>>,
    /// Credential store backing cleanup API keys.
    pub secrets: Arc<dyn onda_app::seams::SecretSource>,
    /// History store hooks (change notification, backup exclusion).
    pub history_hooks: Box<dyn HistoryHooks>,
    /// Event sink receiving core view models.
    pub event_sink: Arc<dyn EventSink>,
}

/// Shared handles created while wiring the core before constructing OS ports.
pub struct ComposeContext<'a> {
    /// Data directory layout.
    pub paths: &'a DataPaths,
    /// Persisted settings store.
    pub settings: &'a Arc<Settings>,
    /// Settings seam exposed to the core.
    pub settings_source: &'a Arc<dyn SettingsSource>,
    /// Weak reference filled with the running [`App`] immediately after start.
    pub app: Weak<Mutex<Option<App>>>,
    /// Shared microphone handle.
    pub microphone: &'a Arc<Microphone>,
    /// Tokio runtime handle owning the session actor.
    pub runtime: &'a Handle,
}

/// Parameters for [`compose_app`].
pub struct ComposeParams<M, E, P, D, L, B> {
    /// Root data directory (`ONDA_DATA_DIR` or platform default).
    pub data_dir: PathBuf,
    /// OS locale language code, if known.
    pub os_language: Option<String>,
    /// Platform descriptor controlling copy and defaults.
    pub platform: Platform,
    /// Model catalog for this platform.
    pub catalog: Catalog,
    /// User-visible application version.
    pub app_version: String,
    /// Tokio runtime handle running the session actor and async services.
    pub runtime: Handle,
    /// Polling cadence for input device list/default changes.
    pub device_poll_interval: Duration,
    /// Manifest lookup for downloadable speech models.
    pub manifest: M,
    /// Optional hook invoked right after creating the models manager (e.g. backup exclusion).
    pub prepare_models_dir: B,
    /// Factory constructing speech engines for the given settings source.
    pub engine_factory: E,
    /// Listener receiving model download events.
    pub on_download: D,
    /// Listener notified when input devices change.
    pub on_devices_changed: L,
    /// Builder returning the OS-specific ports.
    pub build_ports: P,
}

/// A composed, running core plus the shared handles hosts retain until shutdown.
pub struct ComposedApp {
    /// Shared slot containing the running [`App`] until shutdown clears it.
    app: Arc<Mutex<Option<App>>>,
    /// Persisted settings store.
    pub settings: Arc<Settings>,
    /// Shared microphone handle.
    pub microphone: Arc<Microphone>,
    devices: PollingDeviceEvents,
}

impl ComposedApp {
    /// Returns a weak handle to the live [`App`] slot for host callbacks.
    pub fn app_weak(&self) -> Weak<Mutex<Option<App>>> {
        Arc::downgrade(&self.app)
    }

    /// Runs `command` against the live [`App`], if shutdown has not begun.
    pub fn with_app(&self, command: impl FnOnce(&App)) {
        with_app(&self.app, command);
    }

    /// Clears the live [`App`] slot and runs its async shutdown on `runtime`.
    pub fn shutdown_on(&self, runtime: &Handle) {
        if let Some(app) = lock(&self.app).take() {
            runtime.block_on(app.shutdown_async());
        }
    }

    /// Stops device polling and returns the running [`App`] for shutdown.
    pub fn take_for_shutdown(mut self) -> Option<App> {
        let _ = &mut self.devices;
        lock(&self.app).take()
    }
}

/// Returns whether the [`App`] in `app` is still live (not yet shut down).
pub fn is_app_alive(app: &Weak<Mutex<Option<App>>>) -> bool {
    app.upgrade().is_some_and(|slot| lock(&slot).is_some())
}

/// Runs `command` on the [`App`] in `app` if still alive.
pub fn with_app_weak(app: &Weak<Mutex<Option<App>>>, command: impl FnOnce(&App)) {
    let Some(app) = app.upgrade() else {
        return;
    };
    with_app(&app, command);
}

/// Runs `command` on the [`App`] in `app` if still alive.
pub fn with_app(app: &Mutex<Option<App>>, command: impl FnOnce(&App)) {
    match lock(app).as_ref() {
        Some(app) => command(app),
        None => tracing::warn!("command after shutdown"),
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct BoxedHooks(Box<dyn HistoryHooks>);

impl HistoryHooks for BoxedHooks {
    fn history_changed(&self) {
        self.0.history_changed();
    }

    fn exclude_from_backup(&self, path: &Path) -> std::io::Result<()> {
        self.0.exclude_from_backup(path)
    }
}

/// Composes the portable Onda crates with host-supplied ports and starts [`App`].
pub fn compose_app<M, E, P, D, L, B>(
    params: ComposeParams<M, E, P, D, L, B>,
) -> anyhow::Result<ComposedApp>
where
    M: Fn(ModelId) -> Option<&'static ModelManifest> + Send + Sync + 'static,
    E: FnOnce(Arc<dyn SettingsSource>) -> EngineFactory,
    P: FnOnce(ComposeContext<'_>) -> anyhow::Result<PlatformPorts>,
    D: FnOnce(Weak<Mutex<Option<App>>>) -> DownloadListener,
    L: FnOnce(Weak<Mutex<Option<App>>>) -> Arc<dyn Fn(onda_audio::DeviceChange) + Send + Sync>,
    B: FnOnce(&Path),
{
    let paths = DataPaths::new(params.data_dir);
    std::fs::create_dir_all(paths.root())?;
    let settings = Arc::new(Settings::open(paths.settings_file()));
    if let Err(error) = settings.canonicalize() {
        tracing::error!(%error, "could not canonicalize settings");
    }
    let settings_source: Arc<dyn SettingsSource> = Arc::new(SettingsAdapter::new(
        settings.clone(),
        params.catalog.clone(),
        params.os_language,
        params.platform.default_shortcut,
    ));
    let app_slot: Arc<Mutex<Option<App>>> = Arc::new(Mutex::new(None));
    let (manager, downloads) = ModelManager::new(paths.models_dir(), params.manifest)?;
    if let Err(error) = manager.create_models_dir() {
        tracing::error!(%error, "could not create the models folder");
    } else {
        (params.prepare_models_dir)(manager.models_dir());
    }
    let download_listener = (params.on_download)(Arc::downgrade(&app_slot));
    let models = Models::new(
        manager,
        params.catalog.clone(),
        (params.engine_factory)(settings_source.clone()),
        params.runtime.clone(),
        download_listener.clone(),
    );
    let selection = DeviceSelection::from_setting(&settings.input_device_uid());
    let (capture, audio_events) = AudioCapture::new(selection)?;
    let mut devices = PollingDeviceEvents::new(params.device_poll_interval);
    let microphone = Arc::new(Microphone::new(capture));

    let ports = (params.build_ports)(ComposeContext {
        paths: &paths,
        settings: &settings,
        settings_source: &settings_source,
        app: Arc::downgrade(&app_slot),
        microphone: &microphone,
        runtime: &params.runtime,
    })?;
    let history = HistoryStore::new(paths.history_dir(), BoxedHooks(ports.history_hooks));
    let cleanup = CleanupClient::new()?;
    let (local_manager, local_downloads) =
        ModelManager::<CleanupModelId>::new(paths.models_dir(), onda_cleanup_local::manifest)?;
    let local_app = Arc::downgrade(&app_slot);
    let local_listener: LocalDownloadListener = Arc::new(move |kind| {
        with_app_weak(&local_app, move |app| app.local_download_event(kind));
    });
    let local_cleanup = Arc::new(LocalCleanup::new(
        local_manager,
        params.runtime.clone(),
        local_listener.clone(),
    ));
    let core_ports = Ports {
        text_output: ports.text_output,
        permissions: ports.permissions,
        media: ports.media,
        sounds: ports.sounds,
        power: ports.power,
        hotkeys: ports.hotkeys,
        notifier: ports.notifier,
        login_item: ports.login_item,
        updater: ports.updater,
        files: ports.files,
        audio: microphone.clone(),
        models: Arc::new(models),
        catalog: params.catalog,
        history: Arc::new(History::new(Arc::new(history), settings.clone())),
        cleanup: Arc::new(CloudCleanup::with_local(
            cleanup,
            ports.on_device,
            Some(local_cleanup),
            params.platform.computer_term,
        )),
        secrets: ports.secrets,
        settings: settings_source,
        platform: params.platform,
        app_version: params.app_version,
    };
    let app = App::start_on(&params.runtime, core_ports, ports.event_sink);
    forward_audio_events(audio_events, app.audio_signals());
    *lock(&app_slot) = Some(app);
    forward_download_events(&params.runtime, downloads, download_listener);
    forward_local_download_events(&params.runtime, local_downloads, local_listener);
    let device_listener = (params.on_devices_changed)(Arc::downgrade(&app_slot));
    devices.subscribe(
        microphone
            .capture()
            .device_change_sink()
            .with_listener(device_listener),
    );
    Ok(ComposedApp {
        app: app_slot,
        settings,
        microphone,
        devices,
    })
}

/// Convenience helper for forwarding download updates via [`App::download_event`].
pub fn app_download_listener(app: Weak<Mutex<Option<App>>>) -> DownloadListener {
    Arc::new(move |update: DownloadUpdate| {
        with_app_weak(&app, move |app| app.download_event(update));
    })
}

/// Convenience helper for forwarding device changes via [`App::input_devices_changed`].
pub fn app_device_listener(
    app: Weak<Mutex<Option<App>>>,
) -> Arc<dyn Fn(onda_audio::DeviceChange) + Send + Sync> {
    Arc::new(move |_| with_app_weak(&app, App::input_devices_changed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_app_alive_reflects_empty_and_dropped_slots() {
        let slot: Arc<Mutex<Option<App>>> = Arc::new(Mutex::new(None));
        let weak = Arc::downgrade(&slot);
        assert!(!is_app_alive(&weak));
        drop(slot);
        assert!(!is_app_alive(&weak));
    }
}
