//! Global hotkey registration (Carbon + CGEvent tap), W3C keycode mapping,
//! shortcut recorder local monitor, and Globe/Fn preference lookup.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{
    NSApplicationDidResignActiveNotification, NSEvent, NSEventMask, NSEventModifierFlags,
    NSEventType, NSRunningApplication, NSWorkspace,
};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSObjectProtocol, NSThread};
use onda_app::ports::HotkeySource;
use onda_app::{App, HotkeyEvent};
use onda_domain::hotkey::{
    CANCEL_HOTKEY_ID, DICTATION_HOTKEY_ID, GlobeKeyAction, HeldModifiers, HotkeyRoute, KeyCode,
    Modifier, ModifierFlagsChange, ModifierSet, RecorderEvent, Shortcut,
};
use onda_host::runtime::with_app_weak;

use super::{ports, sys};

const SIGNATURE: sys::OSType = 0x4F4E_4441; // "ONDA"
const TAP_FAILURE: i32 = sys::EVENT_NOT_HANDLED_ERR;
const UNIVERSAL_CONTROL_BUNDLE_ID: &str = "com.apple.universalcontrol";

thread_local! {
    static ACTIVE_HOTKEYS: RefCell<Option<*mut GlobalHotkeys>> = const { RefCell::new(None) };
}

/// Manages Carbon combo hotkeys, the lone-modifier CGEvent tap, and cancel Escape keys.
pub struct GlobalHotkeys {
    app: Weak<Mutex<Option<App>>>,
    handler: sys::EventHandlerRef,
    dictation: sys::EventHotKeyRef,
    cancels: Vec<sys::EventHotKeyRef>,
    tap: sys::CFMachPortRef,
    tap_source: sys::CFRunLoopSourceRef,
    last_target: Option<(i32, Option<Retained<NSRunningApplication>>, bool)>,
}

impl GlobalHotkeys {
    pub fn new(app: Weak<Mutex<Option<App>>>) -> Self {
        Self {
            app,
            handler: std::ptr::null_mut(),
            dictation: std::ptr::null_mut(),
            cancels: Vec::new(),
            tap: std::ptr::null_mut(),
            tap_source: std::ptr::null_mut(),
            last_target: None,
        }
    }

    pub fn set_active(ptr: *mut GlobalHotkeys) {
        ACTIVE_HOTKEYS.with(|slot| *slot.borrow_mut() = Some(ptr));
    }

    pub fn clear_active() {
        ACTIVE_HOTKEYS.with(|slot| *slot.borrow_mut() = None);
    }

    pub fn start(&mut self) {
        let installed = self.install_handler();
        if installed != sys::NO_ERR {
            tracing::error!(status = installed, "could not install the hotkey handler");
            with_app_weak(&self.app, |app| app.hotkey_registration_failed(installed));
        }
    }

    pub fn stop(&mut self) {
        self.unregister();
        self.unregister_cancel();
        if !self.handler.is_null() {
            unsafe { sys::RemoveEventHandler(self.handler) };
            self.handler = std::ptr::null_mut();
        }
    }

    pub fn register(&mut self, shortcut: &Shortcut) -> Result<(), i32> {
        self.unregister();
        let status = if shortcut.is_lone_modifier() {
            self.open_tap()
        } else {
            self.register_combo(shortcut)
        };
        if status != sys::NO_ERR {
            tracing::error!(status, "could not register global hotkey");
            return Err(status);
        }
        tracing::info!("registered global hotkey");
        Ok(())
    }

    pub fn unregister(&mut self) {
        if !self.dictation.is_null() {
            unsafe { sys::UnregisterEventHotKey(self.dictation) };
            self.dictation = std::ptr::null_mut();
        }
        self.close_tap();
    }

    pub fn reenable_stream(&mut self) {
        if self.tap.is_null() {
            return;
        }
        unsafe { sys::CGEventTapEnable(self.tap, true) };
        if !unsafe { sys::CGEventTapIsEnabled(self.tap) } {
            self.close_tap();
            tracing::error!("could not re-enable the event tap");
            with_app_weak(&self.app, |app| app.hotkey_registration_failed(TAP_FAILURE));
        }
    }

    pub fn register_cancel(&mut self, modifiers: &[ModifierSet]) {
        if !self.cancels.is_empty() {
            return;
        }
        let id = sys::EventHotKeyID {
            signature: SIGNATURE,
            id: CANCEL_HOTKEY_ID,
        };
        for &set in modifiers {
            let mut hotkey_ref: sys::EventHotKeyRef = std::ptr::null_mut();
            let status = unsafe {
                sys::RegisterEventHotKey(
                    u32::from(sys::KVK_ESCAPE),
                    carbon_modifiers(set),
                    id,
                    sys::GetApplicationEventTarget(),
                    0,
                    &mut hotkey_ref,
                )
            };
            if status != sys::NO_ERR || hotkey_ref.is_null() {
                tracing::error!(status, "could not register Escape cancel hotkey");
                continue;
            }
            self.cancels.push(hotkey_ref);
        }
        tracing::info!(
            variants = self.cancels.len(),
            "registered Escape for the session"
        );
    }

    pub fn unregister_cancel(&mut self) {
        for hotkey_ref in self.cancels.drain(..) {
            unsafe { sys::UnregisterEventHotKey(hotkey_ref) };
        }
    }

    fn register_combo(&mut self, shortcut: &Shortcut) -> sys::OSStatus {
        let Some(key_code) = KeyCodes::virtual_key(shortcut.key().as_str()) else {
            tracing::error!(key = shortcut.key().as_str(), "no macOS virtual key");
            return sys::PARAM_ERR;
        };
        let id = sys::EventHotKeyID {
            signature: SIGNATURE,
            id: DICTATION_HOTKEY_ID,
        };
        let mut hotkey_ref: sys::EventHotKeyRef = std::ptr::null_mut();
        let status = unsafe {
            sys::RegisterEventHotKey(
                key_code,
                carbon_modifiers(shortcut.modifiers()),
                id,
                sys::GetApplicationEventTarget(),
                0,
                &mut hotkey_ref,
            )
        };
        if status == sys::NO_ERR {
            self.dictation = hotkey_ref;
        } else {
            self.dictation = std::ptr::null_mut();
        }
        status
    }

    /// HOT-14: `.defaultTap` requires only Accessibility (`.listenOnly` would
    /// also ask for Input Monitoring). The callback returns every event
    /// unchanged (HOT-15).
    fn open_tap(&mut self) -> sys::OSStatus {
        if !ports::is_accessibility_trusted_for_all_apps() {
            tracing::error!("lone-modifier shortcuts need Accessibility, which is not granted");
            return TAP_FAILURE;
        }
        let mask = sys::K_CG_EVENT_MASK_FLAGS_CHANGED | sys::K_CG_EVENT_MASK_KEY_DOWN;
        let tap = unsafe {
            sys::CGEventTapCreate(
                sys::K_CG_ANNOTATED_SESSION_EVENT_TAP,
                sys::K_CG_TAIL_APPEND_EVENT_TAP,
                sys::K_CG_EVENT_TAP_OPTION_DEFAULT,
                mask,
                tap_callback,
                std::ptr::null_mut(),
            )
        };
        if tap.is_null() {
            tracing::error!("could not create the event tap");
            return TAP_FAILURE;
        }
        let source = unsafe { sys::CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0) };
        if source.is_null() {
            unsafe {
                sys::CGEventTapEnable(tap, false);
                sys::CFMachPortInvalidate(tap);
                sys::CFRelease(tap);
            }
            tracing::error!("could not create the event tap's run-loop source");
            return TAP_FAILURE;
        }
        unsafe {
            sys::CFRunLoopAddSource(sys::CFRunLoopGetMain(), source, sys::kCFRunLoopCommonModes);
            sys::CGEventTapEnable(tap, true);
        }
        self.tap = tap;
        self.tap_source = source;
        sys::NO_ERR
    }

    fn close_tap(&mut self) {
        self.last_target = None;
        if self.tap.is_null() {
            return;
        }
        unsafe {
            sys::CGEventTapEnable(self.tap, false);
            sys::CFMachPortInvalidate(self.tap);
            if !self.tap_source.is_null() {
                sys::CFRunLoopRemoveSource(
                    sys::CFRunLoopGetMain(),
                    self.tap_source,
                    sys::kCFRunLoopCommonModes,
                );
                sys::CFRelease(self.tap_source);
            }
            sys::CFRelease(self.tap);
        }
        self.tap = std::ptr::null_mut();
        self.tap_source = std::ptr::null_mut();
    }

    fn observe(
        &mut self,
        event_type: sys::CGEventType,
        key_code: i64,
        flags: u64,
        target_pid: i32,
    ) {
        let input = match event_type {
            sys::K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT
            | sys::K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT => HotkeyEvent::StreamDisabled {
                status: TAP_FAILURE,
            },
            sys::K_CG_EVENT_FLAGS_CHANGED => {
                let Some(change) = KeyCodes::flags_change(key_code, flags) else {
                    return;
                };
                HotkeyEvent::ModifierFlags(change)
            }
            sys::K_CG_EVENT_KEY_DOWN => {
                let code = KeyCodes::code(key_code)
                    .and_then(KeyCode::parse)
                    .unwrap_or(KeyCode::UNIDENTIFIED);
                HotkeyEvent::KeyDown(code)
            }
            _ => return,
        };
        let targeted_at_uc = match input {
            HotkeyEvent::StreamDisabled { .. } => false,
            _ => self.is_universal_control_target(target_pid),
        };
        if should_forward_to_core(&input, targeted_at_uc) {
            with_app_weak(&self.app, |app| app.on_hotkey_event(input));
        }
    }

    fn is_universal_control_target(&mut self, target_pid: i32) -> bool {
        if target_pid <= 0 {
            return NSWorkspace::sharedWorkspace()
                .frontmostApplication()
                .and_then(|app| app.bundleIdentifier())
                .is_some_and(|id| id.to_string() == UNIVERSAL_CONTROL_BUNDLE_ID);
        }
        if let Some((pid, app, is_uc)) = &self.last_target
            && *pid == target_pid
            && app.as_ref().is_none_or(|a| !a.isTerminated())
        {
            return *is_uc;
        }
        let app = NSRunningApplication::runningApplicationWithProcessIdentifier(target_pid);
        let is_uc = app
            .as_ref()
            .and_then(|a| a.bundleIdentifier())
            .is_some_and(|id| id.to_string() == UNIVERSAL_CONTROL_BUNDLE_ID);
        self.last_target = Some((target_pid, app, is_uc));
        is_uc
    }

    fn install_handler(&mut self) -> sys::OSStatus {
        let specs = [
            sys::EventTypeSpec {
                event_class: sys::K_EVENT_CLASS_KEYBOARD,
                event_kind: sys::K_EVENT_HOT_KEY_PRESSED,
            },
            sys::EventTypeSpec {
                event_class: sys::K_EVENT_CLASS_KEYBOARD,
                event_kind: sys::K_EVENT_HOT_KEY_RELEASED,
            },
        ];
        let mut handler: sys::EventHandlerRef = std::ptr::null_mut();
        let status = unsafe {
            sys::InstallEventHandler(
                sys::GetApplicationEventTarget(),
                carbon_handler,
                specs.len(),
                specs.as_ptr(),
                std::ptr::null_mut(),
                &mut handler,
            )
        };
        if status == sys::NO_ERR {
            self.handler = handler;
        }
        status
    }

    fn deliver(&self, id: u32, pressed: bool) -> bool {
        let input = match HotkeyRoute::route(id, pressed) {
            HotkeyRoute::DictationDown => HotkeyEvent::ComboDown,
            HotkeyRoute::DictationUp => HotkeyEvent::ComboUp,
            HotkeyRoute::Cancel => HotkeyEvent::Cancel,
            HotkeyRoute::Ignore => return false,
        };
        let targeted_at_uc = NSWorkspace::sharedWorkspace()
            .frontmostApplication()
            .and_then(|app| app.bundleIdentifier())
            .is_some_and(|id| id.to_string() == UNIVERSAL_CONTROL_BUNDLE_ID);
        if !should_forward_to_core(&input, targeted_at_uc) {
            return false;
        }
        with_app_weak(&self.app, |app| app.on_hotkey_event(input));
        true
    }
}

impl Drop for GlobalHotkeys {
    fn drop(&mut self) {
        self.stop();
    }
}

/// HOT-15: returns the exact same event unchanged, never dropping or modifying it.
extern "C" fn tap_callback(
    _proxy: sys::CGEventTapProxy,
    event_type: sys::CGEventType,
    event: sys::CGEventRef,
    user_info: *mut c_void,
) -> sys::CGEventRef {
    if !event.is_null() {
        let key_code =
            unsafe { sys::CGEventGetIntegerValueField(event, sys::K_CG_KEYBOARD_EVENT_KEYCODE) };
        let flags = unsafe { sys::CGEventGetFlags(event) };
        let target_pid = unsafe {
            sys::CGEventGetIntegerValueField(event, sys::K_CG_EVENT_TARGET_UNIX_PROCESS_ID)
        } as i32;
        if !user_info.is_null() {
            // Tests can pass a sentinel or null; production uses ACTIVE_HOTKEYS.
        }
        ACTIVE_HOTKEYS.with(|slot| {
            if let Some(ptr) = *slot.borrow()
                && !ptr.is_null()
            {
                // SAFETY: GlobalHotkeys lives on the main thread for the lifetime of the run loop.
                unsafe { (*ptr).observe(event_type, key_code, flags, target_pid) };
            }
        });
    }
    event
}

extern "C" fn carbon_handler(
    _call: sys::EventHandlerCallRef,
    event: sys::EventRef,
    _user_data: *mut c_void,
) -> sys::OSStatus {
    if event.is_null() {
        return sys::EVENT_NOT_HANDLED_ERR;
    }
    let mut id = sys::EventHotKeyID::default();
    let status = unsafe {
        sys::GetEventParameter(
            event,
            sys::K_EVENT_PARAM_DIRECT_OBJECT,
            sys::TYPE_EVENT_HOT_KEY_ID,
            std::ptr::null_mut(),
            std::mem::size_of::<sys::EventHotKeyID>(),
            std::ptr::null_mut(),
            (&mut id as *mut sys::EventHotKeyID).cast::<c_void>(),
        )
    };
    if status != sys::NO_ERR || id.signature != SIGNATURE {
        return sys::EVENT_NOT_HANDLED_ERR;
    }
    let pressed = unsafe { sys::GetEventKind(event) } == sys::K_EVENT_HOT_KEY_PRESSED;
    let handled = ACTIVE_HOTKEYS.with(|slot| {
        let Some(ptr) = *slot.borrow() else {
            return false;
        };
        if ptr.is_null() {
            return false;
        }
        unsafe { (*ptr).deliver(id.id, pressed) }
    });
    if handled {
        sys::NO_ERR
    } else {
        sys::EVENT_NOT_HANDLED_ERR
    }
}

/// Releases still reach the core while Universal Control holds focus so a
/// press started locally before the cursor crossed over does not stick.
pub fn should_forward_to_core(event: &HotkeyEvent, targeted_at_universal_control: bool) -> bool {
    if !targeted_at_universal_control {
        return true;
    }
    match event {
        HotkeyEvent::StreamDisabled { .. } | HotkeyEvent::ComboUp => true,
        HotkeyEvent::ModifierFlags(change) => !change.family_flag_set,
        HotkeyEvent::ComboDown | HotkeyEvent::Cancel | HotkeyEvent::KeyDown(_) => false,
    }
}

fn carbon_modifiers(modifiers: ModifierSet) -> u32 {
    let mut bits = 0;
    if modifiers.contains(Modifier::Control) {
        bits |= sys::CONTROL_KEY;
    }
    if modifiers.contains(Modifier::Alt) {
        bits |= sys::OPTION_KEY;
    }
    if modifiers.contains(Modifier::Shift) {
        bits |= sys::SHIFT_KEY;
    }
    if modifiers.contains(Modifier::Meta) {
        bits |= sys::CMD_KEY;
    }
    bits
}

struct RegisterSlot {
    cancelled: bool,
    results: HashMap<u64, Result<(), i32>>,
    next_id: u64,
}

/// Thread-safe bridge forwarding `HotkeySource` calls onto the main thread.
/// Uses a `Condvar` instead of blocking `dispatch_sync` so quit can unblock
/// any waiting registration without deadlocking.
pub struct HotkeyBridge {
    state: Arc<(Mutex<RegisterSlot>, Condvar)>,
}

impl Default for HotkeyBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl HotkeyBridge {
    pub fn new() -> Self {
        Self {
            state: Arc::new((
                Mutex::new(RegisterSlot {
                    cancelled: false,
                    results: HashMap::new(),
                    next_id: 1,
                }),
                Condvar::new(),
            )),
        }
    }

    pub fn cancel_pending(&self) {
        let (lock, cv) = &*self.state;
        let mut guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        guard.cancelled = true;
        cv.notify_all();
    }

    fn perform_on_main(shortcut: &Shortcut) -> Result<(), i32> {
        ACTIVE_HOTKEYS.with(|slot| {
            let Some(ptr) = *slot.borrow() else {
                return Err(sys::PARAM_ERR);
            };
            if ptr.is_null() {
                return Err(sys::PARAM_ERR);
            }
            unsafe { (*ptr).register(shortcut) }
        })
    }
}

impl HotkeySource for HotkeyBridge {
    fn register(&self, shortcut: &Shortcut) -> Result<(), i32> {
        if NSThread::isMainThread_class() {
            return Self::perform_on_main(shortcut);
        }
        let (lock, cv) = &*self.state;
        let id = {
            let mut guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
            if guard.cancelled {
                return Err(sys::PARAM_ERR);
            }
            let id = guard.next_id;
            guard.next_id = guard.next_id.wrapping_add(1);
            id
        };
        let state = self.state.clone();
        let shortcut = shortcut.clone();
        sys::dispatch_main(move || {
            let (lock, cv) = &*state;
            {
                let mut guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
                if guard.cancelled {
                    guard.results.insert(id, Err(sys::PARAM_ERR));
                    cv.notify_all();
                    return;
                }
            }
            let outcome = Self::perform_on_main(&shortcut);
            let mut guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
            guard.results.insert(id, outcome);
            cv.notify_all();
        });
        let mut guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(outcome) = guard.results.remove(&id) {
                return outcome;
            }
            if guard.cancelled {
                return Err(sys::PARAM_ERR);
            }
            guard = cv.wait(guard).unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn unregister(&self) {
        sys::dispatch_main(|| {
            ACTIVE_HOTKEYS.with(|slot| {
                if let Some(ptr) = *slot.borrow()
                    && !ptr.is_null()
                {
                    unsafe { (*ptr).unregister() };
                }
            });
        });
    }

    fn reenable_stream(&self) {
        sys::dispatch_main(|| {
            ACTIVE_HOTKEYS.with(|slot| {
                if let Some(ptr) = *slot.borrow()
                    && !ptr.is_null()
                {
                    unsafe { (*ptr).reenable_stream() };
                }
            });
        });
    }

    fn register_cancel(&self, modifiers: &[ModifierSet]) -> Result<(), String> {
        let modifiers = modifiers.to_vec();
        sys::dispatch_main(move || {
            ACTIVE_HOTKEYS.with(|slot| {
                if let Some(ptr) = *slot.borrow()
                    && !ptr.is_null()
                {
                    unsafe { (*ptr).register_cancel(&modifiers) };
                }
            });
        });
        Ok(())
    }

    fn unregister_cancel(&self) {
        sys::dispatch_main(|| {
            ACTIVE_HOTKEYS.with(|slot| {
                if let Some(ptr) = *slot.borrow()
                    && !ptr.is_null()
                {
                    unsafe { (*ptr).unregister_cancel() };
                }
            });
        });
    }

    fn globe_key_action(&self) -> GlobeKeyAction {
        let domain = sys::cf_string("com.apple.HIToolbox");
        if unsafe { sys::CFPreferencesAppSynchronize(domain.0) } == 0 {
            tracing::error!("could not synchronize com.apple.HIToolbox preferences");
        }
        let key = sys::cf_string("AppleFnUsageType");
        let raw = sys::CFHandle(unsafe { sys::CFPreferencesCopyAppValue(key.0, domain.0) });
        GlobeKeyAction::from_apple_fn_usage_type(sys::cf_number_to_i64(raw.0))
    }

    fn open_keyboard_settings(&self) {
        ports::open_system_settings(
            "x-apple.systempreferences:com.apple.Keyboard-Settings.extension",
            None,
        );
    }
}

/// Local key monitor active only while the shortcut recorder is listening.
pub struct RecorderKeyMonitor {
    app: Weak<Mutex<Option<App>>>,
    monitor: Option<Retained<objc2::runtime::AnyObject>>,
    resign_observer: Option<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
}

impl RecorderKeyMonitor {
    pub fn new(app: Weak<Mutex<Option<App>>>) -> Self {
        Self {
            app,
            monitor: None,
            resign_observer: None,
        }
    }

    pub fn set_listening(&mut self, listening: bool) {
        match (listening, self.monitor.is_some()) {
            (true, false) => self.install(),
            (false, true) => self.remove(),
            _ => {}
        }
    }

    fn install(&mut self) {
        let app_weak = self.app.clone();
        let handler = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
            let ev = unsafe { event.as_ref() };
            let event_type = ev.r#type();
            let key_code = i64::from(ev.keyCode());
            let flags = ev.modifierFlags();
            let key = KeyCodes::code(key_code)
                .and_then(KeyCode::parse)
                .unwrap_or(KeyCode::UNIDENTIFIED);
            let modifiers = modifier_set(flags);
            let recorder_event = match event_type {
                NSEventType::FlagsChanged => RecorderEvent::FlagsChanged {
                    key,
                    held: HeldModifiers::new(
                        modifiers,
                        flags.contains(NSEventModifierFlags::Function),
                    ),
                },
                NSEventType::KeyDown => RecorderEvent::KeyDown { key, modifiers },
                _ => return event.as_ptr(),
            };
            let mut swallow = false;
            with_app_weak(&app_weak, |app| {
                swallow = app.recorder_event(recorder_event);
            });
            if swallow {
                std::ptr::null_mut()
            } else {
                event.as_ptr()
            }
        });
        let mask = NSEventMask::KeyDown | NSEventMask::FlagsChanged;
        let monitor =
            unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &handler) };
        let Some(monitor) = monitor else {
            tracing::error!("could not start listening for the shortcut recorder");
            with_app_weak(&self.app, App::hotkey_capture_failed);
            return;
        };
        self.monitor = Some(monitor);
        let resign_app = self.app.clone();
        let block = RcBlock::new(move |_notification: NonNull<NSNotification>| {
            with_app_weak(&resign_app, App::end_hotkey_capture);
        });
        let center = NSNotificationCenter::defaultCenter();
        let name = unsafe { NSApplicationDidResignActiveNotification };
        let observer = unsafe {
            center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block)
        };
        self.resign_observer = Some(observer);
    }

    pub fn remove(&mut self) {
        if let Some(observer) = self.resign_observer.take() {
            unsafe {
                let obj = &*Retained::as_ptr(&observer).cast::<objc2::runtime::AnyObject>();
                NSNotificationCenter::defaultCenter().removeObserver(obj);
            }
        }
        if let Some(monitor) = self.monitor.take() {
            unsafe {
                NSEvent::removeMonitor(&monitor);
            }
        }
    }
}

impl Drop for RecorderKeyMonitor {
    fn drop(&mut self) {
        self.remove();
    }
}

fn modifier_set(flags: NSEventModifierFlags) -> ModifierSet {
    let mut set = ModifierSet::EMPTY;
    if flags.contains(NSEventModifierFlags::Control) {
        set = set.with(Modifier::Control);
    }
    if flags.contains(NSEventModifierFlags::Option) {
        set = set.with(Modifier::Alt);
    }
    if flags.contains(NSEventModifierFlags::Shift) {
        set = set.with(Modifier::Shift);
    }
    if flags.contains(NSEventModifierFlags::Command) {
        set = set.with(Modifier::Meta);
    }
    set
}

/// W3C `KeyboardEvent.code` ↔ macOS virtual key code mapping (HOT-1, HOT-16).
pub struct KeyCodes;

const MODIFIER_KEYS: &[(u16, &str)] = &[
    (sys::KVK_CONTROL, "ControlLeft"),
    (sys::KVK_RIGHT_CONTROL, "ControlRight"),
    (sys::KVK_OPTION, "AltLeft"),
    (sys::KVK_RIGHT_OPTION, "AltRight"),
    (sys::KVK_SHIFT, "ShiftLeft"),
    (sys::KVK_RIGHT_SHIFT, "ShiftRight"),
    (sys::KVK_COMMAND, "MetaLeft"),
    (sys::KVK_RIGHT_COMMAND, "MetaRight"),
    (sys::KVK_FUNCTION, "Fn"),
];

const FLAG_BITS: &[(u16, u64, u64)] = &[
    (sys::KVK_CONTROL, sys::K_CG_EVENT_FLAG_MASK_CONTROL, 0x0001),
    (
        sys::KVK_RIGHT_CONTROL,
        sys::K_CG_EVENT_FLAG_MASK_CONTROL,
        0x2000,
    ),
    (sys::KVK_SHIFT, sys::K_CG_EVENT_FLAG_MASK_SHIFT, 0x0002),
    (
        sys::KVK_RIGHT_SHIFT,
        sys::K_CG_EVENT_FLAG_MASK_SHIFT,
        0x0004,
    ),
    (sys::KVK_COMMAND, sys::K_CG_EVENT_FLAG_MASK_COMMAND, 0x0008),
    (
        sys::KVK_RIGHT_COMMAND,
        sys::K_CG_EVENT_FLAG_MASK_COMMAND,
        0x0010,
    ),
    (sys::KVK_OPTION, sys::K_CG_EVENT_FLAG_MASK_ALTERNATE, 0x0020),
    (
        sys::KVK_RIGHT_OPTION,
        sys::K_CG_EVENT_FLAG_MASK_ALTERNATE,
        0x0040,
    ),
    (sys::KVK_FUNCTION, sys::K_CG_EVENT_FLAG_MASK_SECONDARY_FN, 0),
    (sys::KVK_CAPS_LOCK, sys::K_CG_EVENT_FLAG_MASK_ALPHA_SHIFT, 0),
];

const TABLE: &[(&str, u16)] = &[
    ("KeyA", sys::KVK_ANSI_A),
    ("KeyB", sys::KVK_ANSI_B),
    ("KeyC", sys::KVK_ANSI_C),
    ("KeyD", sys::KVK_ANSI_D),
    ("KeyE", sys::KVK_ANSI_E),
    ("KeyF", sys::KVK_ANSI_F),
    ("KeyG", sys::KVK_ANSI_G),
    ("KeyH", sys::KVK_ANSI_H),
    ("KeyI", sys::KVK_ANSI_I),
    ("KeyJ", sys::KVK_ANSI_J),
    ("KeyK", sys::KVK_ANSI_K),
    ("KeyL", sys::KVK_ANSI_L),
    ("KeyM", sys::KVK_ANSI_M),
    ("KeyN", sys::KVK_ANSI_N),
    ("KeyO", sys::KVK_ANSI_O),
    ("KeyP", sys::KVK_ANSI_P),
    ("KeyQ", sys::KVK_ANSI_Q),
    ("KeyR", sys::KVK_ANSI_R),
    ("KeyS", sys::KVK_ANSI_S),
    ("KeyT", sys::KVK_ANSI_T),
    ("KeyU", sys::KVK_ANSI_U),
    ("KeyV", sys::KVK_ANSI_V),
    ("KeyW", sys::KVK_ANSI_W),
    ("KeyX", sys::KVK_ANSI_X),
    ("KeyY", sys::KVK_ANSI_Y),
    ("KeyZ", sys::KVK_ANSI_Z),
    ("Digit0", sys::KVK_ANSI_0),
    ("Digit1", sys::KVK_ANSI_1),
    ("Digit2", sys::KVK_ANSI_2),
    ("Digit3", sys::KVK_ANSI_3),
    ("Digit4", sys::KVK_ANSI_4),
    ("Digit5", sys::KVK_ANSI_5),
    ("Digit6", sys::KVK_ANSI_6),
    ("Digit7", sys::KVK_ANSI_7),
    ("Digit8", sys::KVK_ANSI_8),
    ("Digit9", sys::KVK_ANSI_9),
    ("Minus", sys::KVK_ANSI_MINUS),
    ("Equal", sys::KVK_ANSI_EQUAL),
    ("BracketLeft", sys::KVK_ANSI_LEFT_BRACKET),
    ("BracketRight", sys::KVK_ANSI_RIGHT_BRACKET),
    ("Backslash", sys::KVK_ANSI_BACKSLASH),
    ("Semicolon", sys::KVK_ANSI_SEMICOLON),
    ("Quote", sys::KVK_ANSI_QUOTE),
    ("Comma", sys::KVK_ANSI_COMMA),
    ("Period", sys::KVK_ANSI_PERIOD),
    ("Slash", sys::KVK_ANSI_SLASH),
    ("Backquote", sys::KVK_ANSI_GRAVE),
    ("IntlBackslash", sys::KVK_ISO_SECTION),
    ("Space", sys::KVK_SPACE),
    ("Enter", sys::KVK_RETURN),
    ("Tab", sys::KVK_TAB),
    ("Backspace", sys::KVK_DELETE),
    ("Delete", sys::KVK_FORWARD_DELETE),
    ("Escape", sys::KVK_ESCAPE),
    ("CapsLock", sys::KVK_CAPS_LOCK),
    ("Home", sys::KVK_HOME),
    ("End", sys::KVK_END),
    ("PageUp", sys::KVK_PAGE_UP),
    ("PageDown", sys::KVK_PAGE_DOWN),
    ("Help", sys::KVK_HELP),
    ("Insert", sys::KVK_HELP),
    ("ArrowLeft", sys::KVK_LEFT_ARROW),
    ("ArrowRight", sys::KVK_RIGHT_ARROW),
    ("ArrowDown", sys::KVK_DOWN_ARROW),
    ("ArrowUp", sys::KVK_UP_ARROW),
    ("F1", sys::KVK_F1),
    ("F2", sys::KVK_F2),
    ("F3", sys::KVK_F3),
    ("F4", sys::KVK_F4),
    ("F5", sys::KVK_F5),
    ("F6", sys::KVK_F6),
    ("F7", sys::KVK_F7),
    ("F8", sys::KVK_F8),
    ("F9", sys::KVK_F9),
    ("F10", sys::KVK_F10),
    ("F11", sys::KVK_F11),
    ("F12", sys::KVK_F12),
    ("F13", sys::KVK_F13),
    ("F14", sys::KVK_F14),
    ("F15", sys::KVK_F15),
    ("F16", sys::KVK_F16),
    ("F17", sys::KVK_F17),
    ("F18", sys::KVK_F18),
    ("F19", sys::KVK_F19),
    ("F20", sys::KVK_F20),
    ("Numpad0", sys::KVK_ANSI_KEYPAD_0),
    ("Numpad1", sys::KVK_ANSI_KEYPAD_1),
    ("Numpad2", sys::KVK_ANSI_KEYPAD_2),
    ("Numpad3", sys::KVK_ANSI_KEYPAD_3),
    ("Numpad4", sys::KVK_ANSI_KEYPAD_4),
    ("Numpad5", sys::KVK_ANSI_KEYPAD_5),
    ("Numpad6", sys::KVK_ANSI_KEYPAD_6),
    ("Numpad7", sys::KVK_ANSI_KEYPAD_7),
    ("Numpad8", sys::KVK_ANSI_KEYPAD_8),
    ("Numpad9", sys::KVK_ANSI_KEYPAD_9),
    ("NumpadDecimal", sys::KVK_ANSI_KEYPAD_DECIMAL),
    ("NumpadMultiply", sys::KVK_ANSI_KEYPAD_MULTIPLY),
    ("NumpadAdd", sys::KVK_ANSI_KEYPAD_PLUS),
    ("NumpadSubtract", sys::KVK_ANSI_KEYPAD_MINUS),
    ("NumpadDivide", sys::KVK_ANSI_KEYPAD_DIVIDE),
    ("NumpadEnter", sys::KVK_ANSI_KEYPAD_ENTER),
    ("NumpadEqual", sys::KVK_ANSI_KEYPAD_EQUALS),
    ("NumLock", sys::KVK_ANSI_KEYPAD_CLEAR),
];

impl KeyCodes {
    pub fn virtual_key(code: &str) -> Option<u32> {
        TABLE
            .iter()
            .find(|(name, _)| *name == code)
            .map(|(_, key)| u32::from(*key))
    }

    pub fn code(virtual_key: i64) -> Option<&'static str> {
        let key = u16::try_from(virtual_key).ok()?;
        if let Some((_, name)) = MODIFIER_KEYS.iter().find(|(k, _)| *k == key) {
            return Some(name);
        }
        TABLE
            .iter()
            .filter(|(_, k)| *k == key)
            .map(|(name, _)| *name)
            .min()
    }

    pub fn flags_change(virtual_key: i64, flags: u64) -> Option<ModifierFlagsChange> {
        let code = Self::code(virtual_key)?;
        let key = KeyCode::parse(code)?;
        let vkey = u16::try_from(virtual_key).ok()?;
        let Some((_, family_mask, side_mask)) = FLAG_BITS.iter().find(|(k, _, _)| *k == vkey)
        else {
            return Some(ModifierFlagsChange {
                key,
                family_flag_set: false,
                side_flag_set: false,
            });
        };
        let family_flag_set = (flags & family_mask) != 0;
        let side_flag_set = if *side_mask == 0 {
            family_flag_set
        } else {
            (flags & side_mask) != 0
        };
        Some(ModifierFlagsChange {
            key,
            family_flag_set,
            side_flag_set,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use super::*;

    #[test]
    fn hot_15_tap_callback_returns_same_event_unchanged() {
        let event =
            unsafe { sys::CGEventCreateKeyboardEvent(std::ptr::null_mut(), sys::KVK_ANSI_A, true) };
        assert!(!event.is_null());
        let flags = sys::K_CG_EVENT_FLAG_MASK_ALTERNATE | sys::K_CG_EVENT_FLAG_MASK_SHIFT;
        unsafe { sys::CGEventSetFlags(event, flags) };

        for event_type in [
            sys::K_CG_EVENT_KEY_DOWN,
            sys::K_CG_EVENT_FLAGS_CHANGED,
            sys::K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT,
            sys::K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT,
        ] {
            let returned = tap_callback(
                std::ptr::null_mut(),
                event_type,
                event,
                std::ptr::null_mut(),
            );
            assert_eq!(returned, event);
            assert_eq!(unsafe { sys::CGEventGetFlags(returned) }, flags);
            assert_eq!(
                unsafe {
                    sys::CGEventGetIntegerValueField(returned, sys::K_CG_KEYBOARD_EVENT_KEYCODE)
                },
                i64::from(sys::KVK_ANSI_A)
            );
        }
        unsafe { sys::CFRelease(event) };
    }

    #[test]
    fn hotkey_bridge_register_unblocks_on_cancel_pending() {
        let bridge = Arc::new(HotkeyBridge::new());
        let (started_tx, started_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let worker_bridge = bridge.clone();
        let shortcut = Shortcut::OPTION_SPACE;
        thread::spawn(move || {
            let _ = started_tx.send(());
            let outcome = worker_bridge.register(&shortcut);
            let _ = done_tx.send(outcome);
        });
        started_rx.recv().unwrap();
        thread::sleep(Duration::from_millis(50));
        bridge.cancel_pending();
        let outcome = done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(outcome, Err(sys::PARAM_ERR));
    }

    #[test]
    fn universal_control_suppresses_activations_and_allows_releases() {
        let alt_down = HotkeyEvent::ModifierFlags(ModifierFlagsChange {
            key: KeyCode::parse("AltRight").unwrap(),
            family_flag_set: true,
            side_flag_set: true,
        });
        let alt_up = HotkeyEvent::ModifierFlags(ModifierFlagsChange {
            key: KeyCode::parse("AltRight").unwrap(),
            family_flag_set: false,
            side_flag_set: false,
        });
        let key_a = HotkeyEvent::KeyDown(KeyCode::parse("KeyA").unwrap());
        let disabled = HotkeyEvent::StreamDisabled { status: -1 };

        assert!(should_forward_to_core(&HotkeyEvent::ComboDown, false));
        assert!(!should_forward_to_core(&HotkeyEvent::ComboDown, true));
        assert!(should_forward_to_core(&HotkeyEvent::ComboUp, true));
        assert!(!should_forward_to_core(&HotkeyEvent::Cancel, true));
        assert!(!should_forward_to_core(&alt_down, true));
        assert!(should_forward_to_core(&alt_up, true));
        assert!(!should_forward_to_core(&key_a, true));
        assert!(should_forward_to_core(&disabled, true));
    }

    #[test]
    fn hot_1_key_codes_map_both_ways() {
        let cases = [
            ("KeyA", sys::KVK_ANSI_A),
            ("KeyZ", sys::KVK_ANSI_Z),
            ("Digit0", sys::KVK_ANSI_0),
            ("Space", sys::KVK_SPACE),
            ("Enter", sys::KVK_RETURN),
            ("Backspace", sys::KVK_DELETE),
            ("Delete", sys::KVK_FORWARD_DELETE),
            ("Escape", sys::KVK_ESCAPE),
            ("Backquote", sys::KVK_ANSI_GRAVE),
            ("IntlBackslash", sys::KVK_ISO_SECTION),
            ("ArrowUp", sys::KVK_UP_ARROW),
            ("F20", sys::KVK_F20),
            ("NumpadEnter", sys::KVK_ANSI_KEYPAD_ENTER),
            ("NumLock", sys::KVK_ANSI_KEYPAD_CLEAR),
        ];
        for (code, vkey) in cases {
            assert_eq!(KeyCodes::virtual_key(code), Some(u32::from(vkey)));
            assert_eq!(KeyCodes::code(i64::from(vkey)), Some(code));
        }
        assert_eq!(
            KeyCodes::virtual_key("Insert"),
            Some(u32::from(sys::KVK_HELP))
        );
        assert_eq!(KeyCodes::code(i64::from(sys::KVK_HELP)), Some("Help"));
        assert_eq!(KeyCodes::virtual_key("Bogus"), None);
        assert_eq!(KeyCodes::code(0xFF), None);
    }

    #[test]
    fn hot_16_flags_change_uses_nx_device_side_bits() {
        let got = KeyCodes::flags_change(
            i64::from(sys::KVK_RIGHT_OPTION),
            sys::K_CG_EVENT_FLAG_MASK_ALTERNATE | 0x0020,
        )
        .unwrap();
        assert_eq!(got.key.as_str(), "AltRight");
        assert!(got.family_flag_set);
        assert!(!got.side_flag_set);

        let fn_down = KeyCodes::flags_change(
            i64::from(sys::KVK_FUNCTION),
            sys::K_CG_EVENT_FLAG_MASK_SECONDARY_FN,
        )
        .unwrap();
        assert_eq!(fn_down.key.as_str(), "Fn");
        assert!(fn_down.family_flag_set);
        assert!(fn_down.side_flag_set);

        assert!(KeyCodes::flags_change(0xFF, sys::K_CG_EVENT_FLAG_MASK_ALTERNATE).is_none());
    }
}
