//! macOS `NSApplicationDelegate`, event bridge, native prompts, and core startup.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::thread;
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertStyle, NSAlertThirdButtonReturn, NSApplication,
    NSApplicationActivationPolicy, NSApplicationDelegate, NSApplicationDidBecomeActiveNotification,
    NSApplicationTerminateReply, NSEvent, NSEventModifierFlags, NSEventType, NSScreen,
    NSScrollView, NSSecureTextField, NSSquareStatusItemLength, NSStatusBar, NSStatusItem,
    NSTextView, NSWorkspace,
};
use objc2_foundation::{
    NSLocale, NSNotification, NSNotificationCenter, NSObject, NSObjectProtocol, NSPoint,
    NSProcessInfo, NSRect, NSSize, NSString, NSURL,
};
use onda_adapters::Keychain;
use onda_app::ports::{Permissions, SystemSpeech};
use onda_app::system_speech::SystemSpeechEngine;
use onda_app::views::{OnboardingContent, SettingsStepGuideView};
use onda_app::{App, Event, EventSink};
use onda_asr::SpeechEngine;
use onda_asr_coreml::CoreMlEngine;
use onda_asr_coreml::manifest::manifest;
use onda_domain::messages::{START_FAILURE_BUTTON, START_FAILURE_TITLE};
use onda_domain::models::{Catalog, ModelId};
use onda_domain::non_dictation_ui::DownloadOverlayView;
use onda_domain::platform::Platform;
use onda_domain::privacy_naming::PrivacyNaming;
use onda_domain::types::MicrophonePermission;
use onda_history::HistoryHooks;
use onda_host::desktop::DesktopBridge;
use onda_host::runtime::{
    ComposeParams, ComposedApp, PlatformPorts, app_device_listener, app_download_listener,
    compose_app, with_app_weak,
};
use onda_host::sounds::Sounds;
use onda_settings::KeychainSecretStore;
use tokio::runtime::Runtime;

use super::guide::{SettingsSnapshot, StepGuideController};
use super::hotkeys::{GlobalHotkeys, HotkeyBridge, RecorderKeyMonitor};
use super::media::MacMediaControl;
use super::output_mute;
use super::ports::{
    self, MacFiles, MacLoginItem, MacNotifier, MacPermissions, MacPower, MacUpdater,
};
use super::status_menu::{StatusMenu, make_app_menu};
use super::swift_bridges::{MacSystemSpeech, OnDeviceCleanup};
use super::sys;
use super::text_output::MacTextOutput;
use super::tray;

const DEVICE_POLL_INTERVAL: Duration = Duration::from_millis(500);

thread_local! {
    static STATE: RefCell<Option<AppState>> = const { RefCell::new(None) };
}

struct AppState {
    mtm: MainThreadMarker,
    snapshots: VecDeque<Vec<u8>>,
    core: Option<ComposedApp>,
    runtime: Option<Runtime>,
    hotkeys: Option<Box<GlobalHotkeys>>,
    hotkey_bridge: Option<Arc<HotkeyBridge>>,
    recorder: Option<RecorderKeyMonitor>,
    status_item: Option<Retained<NSStatusItem>>,
    status_menu: Option<Box<StatusMenu>>,
    _delegate: Option<Retained<OndaAppDelegate>>,
    active_observer: Option<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
    guide: StepGuideController,
    steps: Option<SettingsStepGuideView>,
    panel_visible: bool,
}

impl AppState {
    fn enqueue(&mut self, data: Vec<u8>) {
        if self.snapshots.is_empty()
            && let Some(wake) = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
                NSEventType::ApplicationDefined,
                NSPoint::new(0.0, 0.0),
                NSEventModifierFlags::empty(),
                0.0,
                0,
                None,
                0,
                0,
                0,
            )
        {
            NSApplication::sharedApplication(self.mtm).postEvent_atStart(&wake, false);
        }
        self.snapshots.push_back(data);
    }

    fn next_snapshot(&mut self) -> Option<Vec<u8>> {
        self.snapshots.pop_front()
    }

    fn app_weak(&self) -> Option<Weak<Mutex<Option<App>>>> {
        self.core.as_ref().map(|c| Arc::downgrade(&c.app))
    }

    fn with_app(&self, f: impl FnOnce(&App)) {
        if let Some(core) = &self.core {
            core.with_app(f);
        }
    }

    fn start(&mut self) -> Result<(), String> {
        let data_dir = data_directory();
        let mute_record = data_dir.join(output_mute::RECORD_NAME);
        output_mute::restore(&mute_record);

        let permissions = Arc::new(MacPermissions);
        tracing::info!(
            mic = ?permissions.microphone(),
            accessibility = %permissions.log_summary(),
            "permissions at launch"
        );
        let isolated = std::env::var_os("ONDA_DATA_DIR").is_some_and(|v| !v.is_empty());
        let os_language = Some(NSLocale::currentLocale().languageCode().to_string());
        let version = app_version();
        let os = NSProcessInfo::processInfo().operatingSystemVersion();
        let naming = privacy_naming(os.majorVersion, os.minorVersion);
        let platform = Platform::macos(naming);
        let system_speech: Arc<dyn SystemSpeech> = Arc::new(MacSystemSpeech);
        let catalog = Catalog::new(Some(system_speech.info()));
        let hotkey_bridge = Arc::new(HotkeyBridge::new());
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("onda-core")
            .enable_all()
            .build()
            .map_err(|error| error.to_string())?;
        let rt_handle = runtime.handle().clone();
        let speech_for_factory = system_speech.clone();
        let bridge_for_ports = hotkey_bridge.clone();
        let permissions_for_ports = permissions.clone();
        let version_for_updater = version.clone();
        let composed = compose_app(ComposeParams {
            data_dir: data_dir.clone(),
            os_language,
            platform,
            catalog,
            app_version: version,
            runtime: rt_handle,
            device_poll_interval: DEVICE_POLL_INTERVAL,
            manifest,
            prepare_models_dir: MacFiles::exclude_from_backup,
            engine_factory: move |settings_source: Arc<dyn onda_app::seams::SettingsSource>| {
                Box::new(move |model: ModelId, dir: &Path| match model {
                    ModelId::SystemSpeech => Some(Box::new(SystemSpeechEngine::new(
                        speech_for_factory.clone(),
                        settings_source.clone(),
                    )) as Box<dyn SpeechEngine>),
                    _ => {
                        CoreMlEngine::new(model, dir).map(|e| Box::new(e) as Box<dyn SpeechEngine>)
                    }
                }) as onda_adapters::EngineFactory
            },
            on_download: app_download_listener,
            on_devices_changed: app_device_listener,
            build_ports: move |ctx: onda_host::runtime::ComposeContext<'_>| {
                Ok(PlatformPorts {
                    text_output: Arc::new(MacTextOutput),
                    permissions: permissions_for_ports,
                    media: MacMediaControl::new(mute_record)
                        .map(|m| Arc::new(m) as Arc<dyn onda_app::ports::MediaControl>),
                    sounds: Arc::new(Sounds::start()),
                    power: Arc::new(MacPower::default()),
                    hotkeys: bridge_for_ports,
                    notifier: Arc::new(MacNotifier::new()),
                    login_item: Arc::new(MacLoginItem),
                    updater: Arc::new(MacUpdater::start(
                        isolated,
                        ctx.app,
                        ctx.paths.root(),
                        &version_for_updater,
                        ctx.runtime,
                    )),
                    files: Arc::new(MacFiles),
                    on_device: Some(Arc::new(OnDeviceCleanup)),
                    secrets: Arc::new(Keychain::new(KeychainSecretStore::new())),
                    history_hooks: Box::new(MacHistoryHooks),
                    event_sink: Arc::new(AppEventSink),
                })
            },
        })
        .map_err(|error| error.to_string())?;
        let app_weak = Arc::downgrade(&composed.app);
        let mic_for_prepare = composed.microphone.clone();
        let app_for_prepare = composed.app.clone();
        let mut hotkeys = Box::new(GlobalHotkeys::new(app_weak.clone()));
        GlobalHotkeys::set_active(&mut *hotkeys);
        hotkeys.start();

        let ns_app = NSApplication::sharedApplication(self.mtm);
        ns_app.setMainMenu(Some(&make_app_menu(self.mtm, app_weak.clone())));
        let status_menu = StatusMenu::new(self.mtm, app_weak.clone());
        let status_item = self.status_item.get_or_insert_with(|| {
            NSStatusBar::systemStatusBar().statusItemWithLength(NSSquareStatusItemLength)
        });
        status_item.setMenu(Some(&status_menu.menu));
        self.status_menu = Some(status_menu);
        self.recorder = Some(RecorderKeyMonitor::new(app_weak.clone()));
        self.hotkeys = Some(hotkeys);
        self.hotkey_bridge = Some(hotkey_bridge);
        self.core = Some(composed);
        self.runtime = Some(runtime);

        tracing::info!(data_dir = %data_dir.display(), "Onda started");

        let active_weak = app_weak.clone();
        let block = RcBlock::new(move |_note: NonNull<NSNotification>| {
            with_app_weak(&active_weak, App::app_became_active);
        });
        let observer = unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(NSApplicationDidBecomeActiveNotification),
                None,
                None,
                &block,
            )
        };
        self.active_observer = Some(observer);

        sys::dispatch_main(move || {
            with_app_weak(&app_weak, App::ui_ready);
            let _ = thread::Builder::new()
                .name("onda-audio-prepare".to_owned())
                .spawn(move || {
                    let granted = permissions.microphone() == MicrophonePermission::Granted;
                    let alive = app_for_prepare
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .is_some();
                    if granted && alive {
                        mic_for_prepare.capture().prepare();
                    }
                });
        });
        Ok(())
    }

    fn command(
        &mut self,
        action: &str,
        id: &str,
        value: &str,
    ) -> Result<(), (MainThreadMarker, String)> {
        match action {
            "start" => {
                let ns_app = NSApplication::sharedApplication(self.mtm);
                let delegate = self
                    ._delegate
                    .get_or_insert_with(|| OndaAppDelegate::new(self.mtm));
                let delegate_proto: &ProtocolObject<dyn NSApplicationDelegate> =
                    ProtocolObject::from_ref(&**delegate);
                ns_app.setDelegate(Some(delegate_proto));
                ns_app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
                if let Err(err) = self.start() {
                    return Err((self.mtm, err));
                }
            }
            "raise" => {
                let title = id.to_owned();
                sys::dispatch_main(move || {
                    let Some(mtm) = MainThreadMarker::new() else {
                        return;
                    };
                    let ns_app = NSApplication::sharedApplication(mtm);
                    #[allow(deprecated)]
                    ns_app.activateIgnoringOtherApps(true);
                    for win in ns_app.windows() {
                        if win.title().to_string() == title {
                            win.makeKeyAndOrderFront(None);
                            break;
                        }
                    }
                });
            }
            "url" => {
                if let Some(url) = NSURL::URLWithString(&NSString::from_str(id))
                    && url.scheme().is_some_and(|s| s.to_string() == "https")
                {
                    let _ = NSWorkspace::sharedWorkspace().openURL(&url);
                }
            }
            "guide_step" => {
                if let Ok(index) = id.parse::<u64>() {
                    self.guide.select_step(index, enqueue_from_main);
                }
            }
            "guide_back" => {
                self.guide.restore(self.mtm, enqueue_from_main);
                self.with_app(App::app_became_active);
            }
            _ => {
                self.with_app(|app| {
                    let _ = app.desktop_command(action, id, value);
                });
                if matches!(action, "permission" | "step")
                    && id == "OpenAccessibilitySettings"
                    && let Some(guide) = self.steps.clone()
                {
                    let parent = NSApplication::sharedApplication(self.mtm).keyWindow();
                    self.guide
                        .begin(self.mtm, guide, parent, Arc::new(enqueue_from_main));
                }
            }
        }
        Ok(())
    }

    fn handle_event(&mut self, event: Event) {
        match event {
            Event::TrayChanged(view) => {
                if let Some(button) = self
                    .status_item
                    .as_ref()
                    .and_then(|item| item.button(self.mtm))
                {
                    let image = tray::make_tray_image(view.icon, &view.accessibility_label);
                    button.setImage(image.as_deref());
                    let red = objc2_app_kit::NSColor::systemRedColor();
                    button.setContentTintColor(view.red_tint.then_some(&red));
                    let label = NSString::from_str(&view.accessibility_label);
                    button.setToolTip(Some(&label));
                    unsafe {
                        let _: () = msg_send![&*button, setAccessibilityLabel: &*label];
                    }
                }
            }
            Event::MenuChanged(menu) => {
                if let Some(status_menu) = &mut self.status_menu {
                    status_menu.render(*menu);
                }
            }
            Event::OverlayChanged(state) => self.position_meter(state.visible),
            Event::DownloadOverlayChanged(state) => {
                self.position_meter(matches!(state, DownloadOverlayView::Shown { .. }));
            }
            Event::GeneralChanged(page) => {
                self.steps = page
                    .accessibility
                    .and_then(|p| p.fix)
                    .and_then(|f| f.guide)
                    .and_then(|g| g.step_guide);
            }
            Event::GettingStartedChanged(page) => {
                self.steps = page
                    .steps
                    .into_iter()
                    .find_map(|s| s.button.and_then(|b| b.guide).and_then(|g| g.step_guide));
            }
            Event::OnboardingChanged(page) => {
                if let OnboardingContent::Permissions { typing_access, .. } = page.content {
                    self.steps = typing_access
                        .button
                        .and_then(|b| b.guide)
                        .and_then(|g| g.step_guide);
                }
            }
            Event::HotkeyChanged(hotkey) => {
                if let Some(recorder) = &mut self.recorder {
                    recorder.set_listening(hotkey.listening);
                }
            }
            Event::AppPresenceChanged { regular } => {
                let ns_app = NSApplication::sharedApplication(self.mtm);
                let was_accessory =
                    ns_app.activationPolicy() != NSApplicationActivationPolicy::Regular;
                ns_app.setActivationPolicy(if regular {
                    NSApplicationActivationPolicy::Regular
                } else {
                    NSApplicationActivationPolicy::Accessory
                });
                if regular && was_accessory && ns_app.windows().into_iter().any(|w| w.isVisible()) {
                    #[allow(deprecated)]
                    ns_app.activateIgnoringOtherApps(true);
                }
            }
            Event::ActivateApp => {
                #[allow(deprecated)]
                NSApplication::sharedApplication(self.mtm).activateIgnoringOtherApps(true);
            }
            _ => {}
        }
    }

    fn position_meter(&mut self, visible: bool) {
        let was_visible = self.panel_visible;
        self.panel_visible = visible;
        if !visible || was_visible {
            return;
        }
        let mouse = NSEvent::mouseLocation();
        let screens = NSScreen::screens(self.mtm);
        let screen = screens
            .into_iter()
            .find(|s| {
                let f = s.frame();
                mouse.x >= f.origin.x
                    && mouse.x <= f.origin.x + f.size.width
                    && mouse.y >= f.origin.y
                    && mouse.y <= f.origin.y + f.size.height
            })
            .or_else(|| NSScreen::mainScreen(self.mtm));
        let Some(screen) = screen else {
            return;
        };
        let frame = screen.visibleFrame();
        let payload = serde_json::json!({
            "kind": "Screen",
            "x": frame.origin.x + frame.size.width / 2.0 - 210.0,
            "y": frame.origin.y + 32.0,
        });
        self.enqueue(payload.to_string().into_bytes());
    }

    fn stop(&mut self) {
        self.guide.end_without_restore();
        if let Some(observer) = self.active_observer.take() {
            unsafe {
                let obj = &*Retained::as_ptr(&observer).cast::<objc2::runtime::AnyObject>();
                NSNotificationCenter::defaultCenter().removeObserver(obj);
            }
        }
        if let Some(bridge) = self.hotkey_bridge.take() {
            bridge.cancel_pending();
        }
        if let Some(mut hotkeys) = self.hotkeys.take() {
            hotkeys.stop();
        }
        GlobalHotkeys::clear_active();
        if let Some(mut recorder) = self.recorder.take() {
            recorder.remove();
        }
        let core = self.core.take();
        let runtime = self.runtime.take();
        if let Some(core) = core {
            let microphone = core.microphone.clone();
            if let Some(app) = core.take_for_shutdown() {
                if let Some(runtime) = runtime {
                    runtime.block_on(app.shutdown_async());
                    runtime.shutdown_timeout(Duration::from_secs(1));
                } else {
                    app.shutdown();
                }
            }
            microphone.shutdown();
        }
        self.status_menu = None;
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    struct OndaAppDelegate;

    unsafe impl NSObjectProtocol for OndaAppDelegate {}

    unsafe impl NSApplicationDelegate for OndaAppDelegate {
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn should_handle_reopen(&self, _sender: &NSApplication, _flag: bool) -> bool {
            STATE.with_borrow_mut(|slot| {
                let Some(state) = slot else { return };
                if !state.guide.restore(state.mtm, enqueue_from_main) {
                    state.with_app(App::open_app);
                }
            });
            false
        }

        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _sender: &NSApplication) -> NSApplicationTerminateReply {
            STATE.with_borrow_mut(|slot| {
                if let Some(state) = slot {
                    state.enqueue(br#"{"kind":"Quit"}"#.to_vec());
                }
            });
            NSApplicationTerminateReply::TerminateCancel
        }
    }
);

impl OndaAppDelegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}

struct MacHistoryHooks;

impl HistoryHooks for MacHistoryHooks {
    fn history_changed(&self) {}

    fn exclude_from_backup(&self, path: &Path) -> std::io::Result<()> {
        MacFiles::exclude_from_backup(path);
        Ok(())
    }
}

struct AppEventSink;

impl EventSink for AppEventSink {
    fn emit(&self, event: Event) {
        let snapshot = event.desktop_snapshot();
        sys::dispatch_main(move || {
            let alert = match event {
                Event::ShowAlert {
                    title,
                    message,
                    button,
                } => {
                    let mtm = STATE.with_borrow(|slot| slot.as_ref().map(|s| s.mtm));
                    mtm.map(|mtm| (mtm, title, message, button))
                }
                other => {
                    STATE.with_borrow_mut(|slot| {
                        let Some(state) = slot else { return };
                        if let Some(data) = snapshot {
                            state.enqueue(data);
                        }
                        state.handle_event(other);
                    });
                    None
                }
            };
            if let Some((mtm, title, message, button)) = alert {
                let modal = NSAlert::new(mtm);
                modal.setAlertStyle(NSAlertStyle::Critical);
                modal.setMessageText(&NSString::from_str(&title));
                modal.setInformativeText(&NSString::from_str(&message));
                modal.addButtonWithTitle(&NSString::from_str(button));
                modal.runModal();
            }
        });
    }
}

pub fn show_step_guide(
    session_id: u64,
    snapshot: Option<SettingsSnapshot>,
    enqueue: &Arc<dyn Fn(Vec<u8>) + Send + Sync>,
) {
    STATE.with_borrow_mut(|slot| {
        let Some(state) = slot else { return };
        state
            .guide
            .show_settled(state.mtm, session_id, snapshot, enqueue);
    });
}

fn enqueue_from_main(data: Vec<u8>) {
    sys::dispatch_main(move || {
        STATE.with_borrow_mut(|slot| {
            if let Some(state) = slot {
                state.enqueue(data);
            }
        });
    });
}

pub fn update_step_guide(
    session_id: u64,
    snapshot: SettingsSnapshot,
    enqueue: &Arc<dyn Fn(Vec<u8>) + Send + Sync>,
) {
    STATE.with_borrow_mut(|slot| {
        let Some(state) = slot else { return };
        state
            .guide
            .apply_snapshot(state.mtm, session_id, snapshot, enqueue);
    });
}

pub fn finish_step_guide_if_session(session_id: u64) {
    STATE.with_borrow_mut(|slot| {
        let Some(state) = slot else { return };
        if state
            .guide
            .finish_if_session(state.mtm, session_id, enqueue_from_main)
        {
            state.with_app(App::app_became_active);
        }
    });
}

/// Bridge handed to `onda_host::desktop::run_on_current_thread`.
pub struct HostBridge;

impl HostBridge {
    pub fn new() -> Self {
        let mtm = MainThreadMarker::new().expect("Onda macOS host must start on main thread");
        STATE.set(Some(AppState {
            mtm,
            snapshots: VecDeque::new(),
            core: None,
            runtime: None,
            hotkeys: None,
            hotkey_bridge: None,
            recorder: None,
            status_item: None,
            status_menu: None,
            _delegate: None,
            active_observer: None,
            guide: StepGuideController::default(),
            steps: None,
            panel_visible: false,
        }));
        Self
    }
}

impl DesktopBridge for HostBridge {
    fn next_snapshot(&mut self) -> Option<Vec<u8>> {
        STATE.with_borrow_mut(|slot| slot.as_mut()?.next_snapshot())
    }

    fn on_command(&mut self, args: [String; 3]) {
        // Modal alerts spin a nested run loop that can re-enter STATE via dispatch_main
        // or delegate callbacks, so release the RefCell borrow before calling runModal().
        match args[0].as_str() {
            "key" => {
                let ctx = STATE.with_borrow(|slot| {
                    let state = slot.as_ref()?;
                    Some((state.mtm, state.app_weak()?))
                });
                if let Some((mtm, app_weak)) = ctx {
                    edit_key(mtm, app_weak);
                }
            }
            "edit_text" => {
                let ctx = STATE.with_borrow(|slot| {
                    let state = slot.as_ref()?;
                    Some((state.mtm, state.app_weak()?))
                });
                if let Some((mtm, app_weak)) = ctx {
                    edit_prompt(mtm, app_weak, &args[2]);
                }
            }
            _ => {
                let launch_err = STATE.with_borrow_mut(|slot| {
                    let state = slot.as_mut()?;
                    state.command(&args[0], &args[1], &args[2]).err()
                });
                if let Some((mtm, err)) = launch_err {
                    fail_to_launch(mtm, &err);
                }
            }
        }
    }
}

fn edit_prompt(mtm: MainThreadMarker, app_weak: Weak<Mutex<Option<App>>>, text: &str) {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str("Edit prompt"));
    let scroll = NSScrollView::initWithFrame(
        NSScrollView::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(510.0, 290.0)),
    );
    scroll.setHasVerticalScroller(true);
    scroll.setBorderType(objc2_app_kit::NSBorderType::BezelBorder);
    let bounds = scroll.contentView().bounds();
    let editor = NSTextView::initWithFrame(NSTextView::alloc(mtm), bounds);
    editor.setRichText(false);
    editor.setAllowsUndo(true);
    editor.setVerticallyResizable(true);
    editor.setAutoresizingMask(objc2_app_kit::NSAutoresizingMaskOptions::ViewWidthSizable);
    if let Some(container) = unsafe { editor.textContainer() } {
        unsafe {
            let _: () = msg_send![&*container, setWidthTracksTextView: true];
        }
    }
    editor.setString(&NSString::from_str(text));
    scroll.setDocumentView(Some(&editor));
    alert.setAccessoryView(Some(&scroll));
    alert.window().setInitialFirstResponder(Some(&editor));
    alert.addButtonWithTitle(&NSString::from_str("Done"));
    alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    if alert.runModal() == NSAlertFirstButtonReturn {
        let updated = editor.string().to_string();
        with_app_weak(&app_weak, |app| app.prompt_edited(updated));
    }
}

fn edit_key(mtm: MainThreadMarker, app_weak: Weak<Mutex<Option<App>>>) {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str("Provider API key"));
    alert.setInformativeText(&NSString::from_str(
        "Save a new key to Keychain or remove the stored key.",
    ));
    let key = NSSecureTextField::initWithFrame(
        NSSecureTextField::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(320.0, 24.0)),
    );
    alert.setAccessoryView(Some(&key));
    alert.window().setInitialFirstResponder(Some(&key));
    alert.addButtonWithTitle(&NSString::from_str("Save"));
    alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    alert.addButtonWithTitle(&NSString::from_str("Remove Key"));
    let result = alert.runModal();
    let value = key.stringValue().to_string();
    if result == NSAlertThirdButtonReturn
        || (result == NSAlertFirstButtonReturn && !value.is_empty())
    {
        let submitted = if result == NSAlertThirdButtonReturn {
            String::new()
        } else {
            value
        };
        with_app_weak(&app_weak, |app| {
            app.api_key_edited(submitted);
            app.api_key_commit();
        });
    }
}

/// Stops hotkeys, observers, and the running core before process exit.
pub fn stop() {
    STATE.with_borrow_mut(|slot| {
        if let Some(mut state) = slot.take() {
            state.stop();
        }
    });
}

fn app_version() -> String {
    ports::bundle_info_string("CFBundleShortVersionString").unwrap_or_else(|| "0.0.0".to_owned())
}

fn data_directory() -> PathBuf {
    if let Some(path) = std::env::var_os("ONDA_DATA_DIR").filter(|p| !p.is_empty()) {
        return PathBuf::from(path);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"));
    home.join("Library/Application Support/Onda")
}

/// macOS 27.0–27.2 renamed Accessibility to "Device Control and Data Access",
/// and macOS 27.3+ renamed it to "System & App Protection Override".
pub fn privacy_naming(major: isize, minor: isize) -> PrivacyNaming {
    if major > 27 || (major == 27 && minor >= 3) {
        PrivacyNaming::SystemAndAppProtectionOverride
    } else if major == 27 {
        PrivacyNaming::DeviceControlAndDataAccess
    } else {
        PrivacyNaming::Accessibility
    }
}

fn fail_to_launch(mtm: MainThreadMarker, error: &str) {
    let alert = NSAlert::new(mtm);
    alert.setAlertStyle(NSAlertStyle::Critical);
    alert.setMessageText(&NSString::from_str(START_FAILURE_TITLE));
    alert.setInformativeText(&NSString::from_str(error));
    alert.addButtonWithTitle(&NSString::from_str(START_FAILURE_BUTTON));
    alert.runModal();
    NSApplication::sharedApplication(mtm).terminate(None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn privacy_naming_follows_macos_version() {
        let cases = [
            (26, 0, PrivacyNaming::Accessibility),
            (26, 5, PrivacyNaming::Accessibility),
            (27, 0, PrivacyNaming::DeviceControlAndDataAccess),
            (27, 2, PrivacyNaming::DeviceControlAndDataAccess),
            (27, 3, PrivacyNaming::SystemAndAppProtectionOverride),
            (27, 4, PrivacyNaming::SystemAndAppProtectionOverride),
            (28, 0, PrivacyNaming::SystemAndAppProtectionOverride),
        ];
        for (major, minor, want) in cases {
            assert_eq!(privacy_naming(major, minor), want, "macOS {major}.{minor}");
        }
    }
}
