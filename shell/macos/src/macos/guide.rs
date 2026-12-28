//! macOS 27.3+ Typing Access step-guide tracker driving Blood's `.StepGuide`
//! floating panel via `CGWindowListCopyWindowInfo` (ONB-6).

use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{
    NSApplication, NSRunningApplication, NSScreen, NSWindow, NSWorkspace,
    NSWorkspaceApplicationKey, NSWorkspaceDidTerminateApplicationNotification,
};
use objc2_foundation::{NSNotification, NSObjectProtocol, NSPoint, NSRect, NSString};
use onda_app::views::SettingsStepGuideView;

use super::{ports, sys};

const SETTINGS_BUNDLE_ID: &str = "com.apple.systempreferences";
const PANEL_WIDTH: f64 = 272.0;
const PANEL_HEIGHT: f64 = 430.0;
const GAP: f64 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq)]
struct GuideRect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl GuideRect {
    fn from_ns(rect: NSRect) -> Self {
        Self {
            x: rect.origin.x,
            y: rect.origin.y,
            width: rect.size.width,
            height: rect.size.height,
        }
    }

    fn from_cg(rect: sys::CGRect) -> Self {
        Self {
            x: rect.origin.x,
            y: rect.origin.y,
            width: rect.size.width,
            height: rect.size.height,
        }
    }

    fn min_x(self) -> f64 {
        self.x
    }

    fn max_x(self) -> f64 {
        self.x + self.width
    }

    fn min_y(self) -> f64 {
        self.y
    }

    fn max_y(self) -> f64 {
        self.y + self.height
    }

    fn mid_y(self) -> f64 {
        self.y + self.height / 2.0
    }

    fn intersects(self, other: Self) -> bool {
        self.min_x() < other.max_x()
            && self.max_x() > other.min_x()
            && self.min_y() < other.max_y()
            && self.max_y() > other.min_y()
    }

    fn approximately_equal(self, other: Self, tolerance: f64) -> bool {
        (self.x - other.x).abs() <= tolerance
            && (self.y - other.y).abs() <= tolerance
            && (self.width - other.width).abs() <= tolerance
            && (self.height - other.height).abs() <= tolerance
    }
}

struct GuideLayout;

impl GuideLayout {
    fn step_guide_frame(
        width: f64,
        height: f64,
        settings: GuideRect,
        visible: GuideRect,
    ) -> GuideRect {
        let x = if settings.min_x() - GAP - width >= visible.min_x() {
            settings.min_x() - GAP - width
        } else if settings.max_x() + GAP + width <= visible.max_x() {
            settings.max_x() + GAP
        } else {
            visible.min_x() + GAP
        };
        let centered_y = settings.mid_y() - height / 2.0;
        let max_y = (visible.max_y() - height).max(visible.min_y());
        let y = centered_y.clamp(visible.min_y(), max_y);
        GuideRect {
            x,
            y,
            width,
            height,
        }
    }

    fn cocoa_rect(quartz: GuideRect, main_display_height: f64) -> GuideRect {
        GuideRect {
            x: quartz.x,
            y: main_display_height - quartz.max_y(),
            width: quartz.width,
            height: quartz.height,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct ObservedWindow {
    owner_pid: i32,
    owner_name: String,
    layer: i64,
    bounds: GuideRect,
}

struct SettingsWindowTracker;

impl SettingsWindowTracker {
    const AUTH_OWNERS: &[&str] = &[
        "coreautha",
        "SecurityAgent",
        "CoreServicesUIAgent",
        "LocalAuthenticationUIAgent",
    ];

    fn detect_step(
        windows: &[ObservedWindow],
        settings_pid: i32,
        settings_bounds: GuideRect,
    ) -> u64 {
        if windows.iter().any(|win| {
            Self::AUTH_OWNERS.contains(&win.owner_name.as_str())
                && win.bounds.width >= 200.0
                && win.bounds.height >= 120.0
        }) {
            return 4;
        }
        let auxiliary: Vec<&ObservedWindow> = windows
            .iter()
            .filter(|win| {
                win.owner_pid == settings_pid
                    && !win.bounds.approximately_equal(settings_bounds, 2.0)
                    && win.bounds.width >= 100.0
                    && win.bounds.height >= 40.0
            })
            .collect();
        if let Some(tallest) = auxiliary
            .iter()
            .filter(|win| win.bounds.intersects(settings_bounds) && win.bounds.width >= 340.0)
            .max_by(|a, b| a.bounds.height.total_cmp(&b.bounds.height))
        {
            let warning_threshold = (settings_bounds.height * 0.68).max(460.0);
            if tallest.bounds.height >= warning_threshold {
                return 3;
            }
            if tallest.bounds.height >= 180.0 {
                return 2;
            }
        }
        if auxiliary.iter().any(|win| {
            win.layer > 0 || (win.bounds.intersects(settings_bounds) && win.bounds.width < 340.0)
        }) {
            return 1;
        }
        0
    }
}

struct StepGuideProgress {
    active_step: u64,
    last_detected: Option<u64>,
    post_auth_base_polls: usize,
}

impl StepGuideProgress {
    const POST_AUTH_RESET_GRACE_POLLS: usize = 4;

    fn new() -> Self {
        Self {
            active_step: 0,
            last_detected: None,
            post_auth_base_polls: 0,
        }
    }

    fn select_manually(&mut self, step: u64) {
        self.active_step = step;
        self.post_auth_base_polls = 0;
    }

    fn observe(&mut self, detected: u64) -> Option<u64> {
        if self.last_detected == Some(4) && detected == 0 {
            self.post_auth_base_polls += 1;
            if self.post_auth_base_polls < Self::POST_AUTH_RESET_GRACE_POLLS {
                return None;
            }
        } else {
            self.post_auth_base_polls = 0;
        }
        if Some(detected) == self.last_detected {
            return None;
        }
        self.last_detected = Some(detected);
        if detected == self.active_step {
            return None;
        }
        self.active_step = detected;
        Some(detected)
    }
}

struct ActiveSession {
    cancel: Arc<AtomicBool>,
    guide: SettingsStepGuideView,
    progress: StepGuideProgress,
    parent: Option<Retained<NSWindow>>,
    last_settings: Option<GuideRect>,
    termination_observer: Option<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
}

/// Coordinates Blood's `.StepGuide` floating panel beside System Settings.
#[derive(Default)]
pub struct StepGuideController {
    session: Option<ActiveSession>,
    session_id: u64,
}

impl StepGuideController {
    pub fn begin(
        &mut self,
        _mtm: MainThreadMarker,
        guide: SettingsStepGuideView,
        parent: Option<Retained<NSWindow>>,
        enqueue: Arc<dyn Fn(Vec<u8>) + Send + Sync>,
    ) {
        self.end_without_restore();
        self.session_id = self.session_id.wrapping_add(1);
        let current = self.session_id;
        let cancel = Arc::new(AtomicBool::new(false));

        let observer = {
            let block = RcBlock::new(move |note: NonNull<NSNotification>| {
                let is_settings = unsafe {
                    note.as_ref()
                        .userInfo()
                        .and_then(|info| info.objectForKey(NSWorkspaceApplicationKey))
                        .and_then(|obj| obj.downcast::<NSRunningApplication>().ok())
                        .and_then(|app| app.bundleIdentifier())
                        .is_some_and(|id| id.to_string() == SETTINGS_BUNDLE_ID)
                };
                if is_settings {
                    sys::dispatch_main(move || {
                        super::app::finish_step_guide_if_session(current);
                    });
                }
            });
            let center = NSWorkspace::sharedWorkspace().notificationCenter();
            let name = unsafe { NSWorkspaceDidTerminateApplicationNotification };
            unsafe {
                center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block)
            }
        };

        self.session = Some(ActiveSession {
            cancel: cancel.clone(),
            guide,
            progress: StepGuideProgress::new(),
            parent,
            last_settings: None,
            termination_observer: Some(observer),
        });

        let poll_cancel = cancel;
        let poll_enqueue = enqueue;
        thread::Builder::new()
            .name("onda-step-guide".to_owned())
            .spawn(move || {
                let mut previous: Option<GuideRect> = None;
                let mut settled: Option<SettingsSnapshot> = None;
                for _ in 0..50 {
                    thread::sleep(Duration::from_millis(100));
                    if poll_cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    if let Some(snapshot) = observe_system_settings() {
                        if previous == Some(snapshot.settings_bounds) {
                            settled = Some(snapshot);
                            break;
                        }
                        previous = Some(snapshot.settings_bounds);
                        settled = Some(snapshot);
                    }
                }
                if poll_cancel.load(Ordering::Relaxed) {
                    return;
                }
                let show_enqueue = poll_enqueue.clone();
                sys::dispatch_main(move || {
                    super::app::show_step_guide(current, settled, &show_enqueue);
                });
                while !poll_cancel.load(Ordering::Relaxed) {
                    if ports::is_accessibility_trusted_for_all_apps() {
                        sys::dispatch_main(move || {
                            super::app::finish_step_guide_if_session(current);
                        });
                        return;
                    }
                    if let Some(snapshot) = observe_system_settings() {
                        let enqueue_ref = poll_enqueue.clone();
                        sys::dispatch_main(move || {
                            super::app::update_step_guide(current, snapshot, &enqueue_ref);
                        });
                    }
                    thread::sleep(Duration::from_millis(250));
                }
            })
            .ok();
    }

    pub fn show_settled(
        &mut self,
        mtm: MainThreadMarker,
        session_id: u64,
        snapshot: Option<SettingsSnapshot>,
        enqueue: &Arc<dyn Fn(Vec<u8>) + Send + Sync>,
    ) {
        if self.session_id != session_id {
            return;
        }
        let Some(active) = &mut self.session else {
            return;
        };
        if active.cancel.load(Ordering::Relaxed) {
            return;
        }
        let origin = if let Some(snapshot) = &snapshot {
            let main_h = NSScreen::screens(mtm)
                .firstObject()
                .map(|s| s.frame().size.height)
                .unwrap_or(0.0);
            let cocoa_settings = GuideLayout::cocoa_rect(snapshot.settings_bounds, main_h);
            active.last_settings = Some(cocoa_settings);
            if let Some(visible) = visible_frame_for(mtm, cocoa_settings) {
                let frame = GuideLayout::step_guide_frame(
                    PANEL_WIDTH,
                    PANEL_HEIGHT,
                    cocoa_settings,
                    visible,
                );
                NSPoint::new(frame.x, frame.y)
            } else {
                initial_origin(mtm, active.parent.as_deref())
            }
        } else {
            initial_origin(mtm, active.parent.as_deref())
        };
        send_origin(enqueue.as_ref(), origin);
        send_guide(enqueue.as_ref(), &active.guide, active.progress.active_step);
        if let Some(parent) = &active.parent {
            parent.orderOut(None);
        }
    }

    pub fn select_step(&mut self, index: u64, enqueue: impl Fn(Vec<u8>)) {
        let Some(active) = &mut self.session else {
            return;
        };
        if index as usize >= active.guide.steps.len() {
            return;
        }
        active.progress.select_manually(index);
        send_guide(&enqueue, &active.guide, index);
    }

    pub fn apply_snapshot(
        &mut self,
        mtm: MainThreadMarker,
        session_id: u64,
        snapshot: SettingsSnapshot,
        enqueue: &Arc<dyn Fn(Vec<u8>) + Send + Sync>,
    ) {
        if self.session_id != session_id {
            return;
        }
        let Some(active) = &mut self.session else {
            return;
        };
        let main_h = NSScreen::screens(mtm)
            .firstObject()
            .map(|s| s.frame().size.height)
            .unwrap_or(0.0);
        let cocoa_settings = GuideLayout::cocoa_rect(snapshot.settings_bounds, main_h);
        if active.last_settings != Some(cocoa_settings) {
            active.last_settings = Some(cocoa_settings);
            if let Some(visible) = visible_frame_for(mtm, cocoa_settings) {
                let frame = GuideLayout::step_guide_frame(
                    PANEL_WIDTH,
                    PANEL_HEIGHT,
                    cocoa_settings,
                    visible,
                );
                send_origin(enqueue.as_ref(), NSPoint::new(frame.x, frame.y));
            }
        }
        let detected = SettingsWindowTracker::detect_step(
            &snapshot.windows,
            snapshot.settings_pid,
            snapshot.settings_bounds,
        );
        if let Some(updated) = active.progress.observe(detected) {
            send_guide(enqueue.as_ref(), &active.guide, updated);
        }
    }

    pub fn finish_if_session(
        &mut self,
        mtm: MainThreadMarker,
        session_id: u64,
        enqueue: impl Fn(Vec<u8>),
    ) -> bool {
        if self.session_id != session_id || self.session.is_none() {
            return false;
        }
        self.restore(mtm, enqueue)
    }

    pub fn restore(&mut self, mtm: MainThreadMarker, enqueue: impl Fn(Vec<u8>)) -> bool {
        let Some(mut active) = self.session.take() else {
            return false;
        };
        active.cancel.store(true, Ordering::Relaxed);
        if let Some(observer) = active.termination_observer.take() {
            unsafe {
                let obj = &*Retained::as_ptr(&observer).cast::<objc2::runtime::AnyObject>();
                NSWorkspace::sharedWorkspace()
                    .notificationCenter()
                    .removeObserver(obj);
            }
        }
        enqueue(br#"{"kind":"CloseStepGuide"}"#.to_vec());
        if let Some(parent) = active.parent.take() {
            #[allow(deprecated)]
            NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
            parent.makeKeyAndOrderFront(None);
        }
        true
    }

    pub fn end_without_restore(&mut self) {
        if let Some(mut active) = self.session.take() {
            active.cancel.store(true, Ordering::Relaxed);
            if let Some(observer) = active.termination_observer.take() {
                unsafe {
                    let obj = &*Retained::as_ptr(&observer).cast::<objc2::runtime::AnyObject>();
                    NSWorkspace::sharedWorkspace()
                        .notificationCenter()
                        .removeObserver(obj);
                }
            }
        }
    }
}

pub struct SettingsSnapshot {
    settings_pid: i32,
    settings_bounds: GuideRect,
    windows: Vec<ObservedWindow>,
}

fn observe_system_settings() -> Option<SettingsSnapshot> {
    let bundle = NSString::from_str(SETTINGS_BUNDLE_ID);
    let apps = NSRunningApplication::runningApplicationsWithBundleIdentifier(&bundle);
    let settings_pid = apps.firstObject()?.processIdentifier();
    let list = sys::CFHandle(unsafe {
        sys::CGWindowListCopyWindowInfo(
            sys::K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY
                | sys::K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS,
            sys::K_CG_NULL_WINDOW_ID,
        )
    });
    if list.0.is_null() {
        return None;
    }
    let key_pid = sys::cf_string("kCGWindowOwnerPID");
    let key_owner = sys::cf_string("kCGWindowOwnerName");
    let key_layer = sys::cf_string("kCGWindowLayer");
    let key_bounds = sys::cf_string("kCGWindowBounds");
    let count = unsafe { sys::CFArrayGetCount(list.0) };
    let mut windows = Vec::with_capacity(count.max(0) as usize);
    let mut main_bounds: Option<GuideRect> = None;

    for idx in 0..count {
        let dict = unsafe { sys::CFArrayGetValueAtIndex(list.0, idx) };
        if dict.is_null() {
            continue;
        }
        let Some(owner_pid) =
            sys::cf_number_to_i64(unsafe { sys::CFDictionaryGetValue(dict, key_pid.0) })
                .map(|n| n as i32)
        else {
            continue;
        };
        let Some(layer) =
            sys::cf_number_to_i64(unsafe { sys::CFDictionaryGetValue(dict, key_layer.0) })
        else {
            continue;
        };
        let bounds_dict = unsafe { sys::CFDictionaryGetValue(dict, key_bounds.0) };
        if bounds_dict.is_null() {
            continue;
        }
        let mut cg_rect = sys::CGRect::default();
        if !unsafe { sys::CGRectMakeWithDictionaryRepresentation(bounds_dict, &mut cg_rect) } {
            continue;
        }
        let bounds = GuideRect::from_cg(cg_rect);
        let owner_name =
            sys::cf_string_to_rust(unsafe { sys::CFDictionaryGetValue(dict, key_owner.0) })
                .unwrap_or_default();
        windows.push(ObservedWindow {
            owner_pid,
            owner_name,
            layer,
            bounds,
        });
        if owner_pid == settings_pid
            && layer == 0
            && bounds.width >= 200.0
            && bounds.height >= 200.0
        {
            let replace = match main_bounds {
                None => true,
                Some(existing) => {
                    bounds.width > existing.width
                        || (bounds.width == existing.width && bounds.height > existing.height)
                }
            };
            if replace {
                main_bounds = Some(bounds);
            }
        }
    }
    Some(SettingsSnapshot {
        settings_pid,
        settings_bounds: main_bounds?,
        windows,
    })
}

fn initial_origin(mtm: MainThreadMarker, parent: Option<&NSWindow>) -> NSPoint {
    let screen = parent
        .and_then(NSWindow::screen)
        .or_else(|| NSScreen::mainScreen(mtm));
    if let Some(screen) = screen {
        let visible = screen.visibleFrame();
        NSPoint::new(
            visible.origin.x + GAP,
            visible.origin.y + (visible.size.height - PANEL_HEIGHT) / 2.0,
        )
    } else {
        NSPoint::new(GAP, 200.0)
    }
}

fn visible_frame_for(mtm: MainThreadMarker, rect: GuideRect) -> Option<GuideRect> {
    let screens = NSScreen::screens(mtm);
    for screen in &screens {
        let frame = GuideRect::from_ns(screen.frame());
        if frame.intersects(rect) {
            return Some(GuideRect::from_ns(screen.visibleFrame()));
        }
    }
    NSScreen::mainScreen(mtm).map(|s| GuideRect::from_ns(s.visibleFrame()))
}

fn send_origin(enqueue: &(dyn Fn(Vec<u8>) + '_), origin: NSPoint) {
    let payload = serde_json::json!({
        "kind": "StepGuideOrigin",
        "x": origin.x,
        "y": origin.y,
    });
    enqueue(payload.to_string().into_bytes());
}

fn send_guide(enqueue: &(dyn Fn(Vec<u8>) + '_), guide: &SettingsStepGuideView, active_step: u64) {
    let payload = serde_json::json!({
        "kind": "StepGuide",
        "data": {
            "title": guide.title,
            "subtitle": guide.subtitle,
            "steps": guide.steps,
            "privacy_note": guide.privacy_note,
            "active_step": active_step,
        }
    });
    enqueue(payload.to_string().into_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    const VISIBLE: GuideRect = GuideRect {
        x: 0.0,
        y: 0.0,
        width: 2000.0,
        height: 1100.0,
    };
    const SETTINGS_PID: i32 = 420;
    const SETTINGS_BOUNDS: GuideRect = GuideRect {
        x: 500.0,
        y: 180.0,
        width: 740.0,
        height: 715.0,
    };

    fn base_window() -> ObservedWindow {
        ObservedWindow {
            owner_pid: SETTINGS_PID,
            owner_name: "System Settings".to_owned(),
            layer: 0,
            bounds: SETTINGS_BOUNDS,
        }
    }

    #[test]
    fn onb_6_quartz_bounds_flip_to_cocoa() {
        let quartz = GuideRect {
            x: 40.0,
            y: 100.0,
            width: 715.0,
            height: 700.0,
        };
        assert_eq!(
            GuideLayout::cocoa_rect(quartz, 1117.0),
            GuideRect {
                x: 40.0,
                y: 317.0,
                width: 715.0,
                height: 700.0,
            }
        );
    }

    #[test]
    fn onb_6_step_guide_parks_beside_settings_and_stays_in_visible_frame() {
        let left = GuideLayout::step_guide_frame(
            272.0,
            390.0,
            GuideRect {
                x: 500.0,
                y: 200.0,
                width: 740.0,
                height: 715.0,
            },
            VISIBLE,
        );
        assert_eq!(left.x, 212.0);
        assert_eq!(left.mid_y(), 557.5);

        let right = GuideLayout::step_guide_frame(
            272.0,
            390.0,
            GuideRect {
                x: 100.0,
                y: 200.0,
                width: 740.0,
                height: 715.0,
            },
            VISIBLE,
        );
        assert_eq!(right.x, 856.0);

        let clamped = GuideLayout::step_guide_frame(
            272.0,
            390.0,
            GuideRect {
                x: 500.0,
                y: 0.0,
                width: 740.0,
                height: 220.0,
            },
            VISIBLE,
        );
        assert_eq!(clamped.y, 0.0);
        assert!(clamped.max_y() <= VISIBLE.max_y());
    }

    #[test]
    fn settings_window_tracker_detects_all_five_steps() {
        assert_eq!(
            SettingsWindowTracker::detect_step(&[base_window()], SETTINGS_PID, SETTINGS_BOUNDS),
            0
        );
        let menu = ObservedWindow {
            owner_pid: SETTINGS_PID,
            owner_name: "System Settings".to_owned(),
            layer: 101,
            bounds: GuideRect {
                x: 780.0,
                y: 740.0,
                width: 220.0,
                height: 140.0,
            },
        };
        assert_eq!(
            SettingsWindowTracker::detect_step(
                &[menu, base_window()],
                SETTINGS_PID,
                SETTINGS_BOUNDS
            ),
            1
        );
        let choose = ObservedWindow {
            owner_pid: SETTINGS_PID,
            owner_name: "System Settings".to_owned(),
            layer: 0,
            bounds: GuideRect {
                x: 590.0,
                y: 360.0,
                width: 560.0,
                height: 310.0,
            },
        };
        assert_eq!(
            SettingsWindowTracker::detect_step(
                &[choose, base_window()],
                SETTINGS_PID,
                SETTINGS_BOUNDS
            ),
            2
        );
        let warning = ObservedWindow {
            owner_pid: SETTINGS_PID,
            owner_name: "System Settings".to_owned(),
            layer: 0,
            bounds: GuideRect {
                x: 590.0,
                y: 210.0,
                width: 560.0,
                height: 740.0,
            },
        };
        assert_eq!(
            SettingsWindowTracker::detect_step(
                &[warning.clone(), base_window()],
                SETTINGS_PID,
                SETTINGS_BOUNDS
            ),
            3
        );
        for owner in ["coreautha", "SecurityAgent", "CoreServicesUIAgent"] {
            let auth = ObservedWindow {
                owner_pid: 777,
                owner_name: owner.to_owned(),
                layer: 10,
                bounds: GuideRect {
                    x: 700.0,
                    y: 400.0,
                    width: 360.0,
                    height: 220.0,
                },
            };
            assert_eq!(
                SettingsWindowTracker::detect_step(
                    &[auth, warning.clone(), base_window()],
                    SETTINGS_PID,
                    SETTINGS_BOUNDS
                ),
                4
            );
        }
    }

    #[test]
    fn step_guide_progress_keeps_manual_selection_and_grace_period() {
        let mut progress = StepGuideProgress::new();
        assert_eq!(progress.observe(0), None);
        progress.select_manually(2);
        assert_eq!(progress.active_step, 2);
        assert_eq!(progress.observe(0), None);
        assert_eq!(progress.active_step, 2);
        assert_eq!(progress.observe(3), Some(3));

        let mut post_auth = StepGuideProgress::new();
        assert_eq!(post_auth.observe(4), Some(4));
        for _ in 1..StepGuideProgress::POST_AUTH_RESET_GRACE_POLLS {
            assert_eq!(post_auth.observe(0), None);
            assert_eq!(post_auth.active_step, 4);
        }
        assert_eq!(post_auth.observe(0), Some(0));

        let mut cancelled = StepGuideProgress::new();
        assert_eq!(cancelled.observe(4), Some(4));
        assert_eq!(cancelled.observe(3), Some(3));
    }
}
