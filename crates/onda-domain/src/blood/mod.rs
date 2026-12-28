//! Borrowed-slice ABI of the Blood dictation engine. No pointer escapes a call.
//! Keep these declarations in sync with `blood build --emit-header`.
pub(crate) mod history_entry;
pub(crate) mod languages_providers;
pub(crate) mod messages;
pub(crate) mod model_catalog;
pub(crate) mod shortcut_full;

use crate::hotkey::{
    FailureMailbox, LoneModifierGesture, PressRouter, RegistrationRetry, ShortcutRecorder,
    StreamReenablePolicy,
};

#[repr(C)]
#[derive(Default)]
pub(crate) struct Measurements {
    pub active_samples: u64,
    pub peak: f32,
}

unsafe extern "C" {
    fn onda_gate(samples: *const f32, len: usize, measured: *mut Measurements) -> u8;
    fn onda_level(samples: *const f32, len: usize) -> f32;
    fn onda_reuse(samples: *const f32, len: usize, decoded: u64, age_ns: u64) -> bool;
}

pub(crate) fn gate(samples: &[f32]) -> (u8, Measurements) {
    let mut measured = Measurements::default();
    // SAFETY: The slice is live and the output is exclusively borrowed.
    let verdict = unsafe { onda_gate(samples.as_ptr(), samples.len(), &mut measured) };
    (verdict, measured)
}

pub(crate) fn level(samples: &[f32]) -> f32 {
    // SAFETY: The input is borrowed for this synchronous call.
    unsafe { onda_level(samples.as_ptr(), samples.len()) }
}

pub(crate) fn reuse(samples: &[f32], decoded: usize, age: std::time::Duration) -> bool {
    let nanos = age.as_nanos().try_into().unwrap_or(u64::MAX);
    // SAFETY: Only the supplied slice is read, even when decoded exceeds its length.
    unsafe { onda_reuse(samples.as_ptr(), samples.len(), decoded as u64, nanos) }
}

unsafe extern "C" {
    fn onda_join(
        text: *const u8,
        len: usize,
        before: *const u8,
        count: usize,
        terminal: bool,
        out: *mut u8,
        size: usize,
    ) -> u64;
    fn onda_preview(text: *const u8, len: usize, limit: u64, out: *mut u8, size: usize) -> u64;
    fn onda_unspaced(c: u32) -> bool;
}

// No allocator crosses the ABI. A zero sentinel, malformed result or
// unexpected second resize leaves the user's original transcript intact.
fn transform(text: &str, call: impl FnMut(&mut [u8]) -> u64) -> String {
    render(text.len() + 16, call).unwrap_or_else(|| text.to_owned())
}

pub(crate) fn render_bytes(
    capacity: usize,
    mut call: impl FnMut(&mut [u8]) -> u64,
) -> Option<Vec<u8>> {
    let mut out = vec![0; capacity];
    for _ in 0..2 {
        let Some(size) = call(&mut out)
            .checked_sub(1)
            .and_then(|n| usize::try_from(n).ok())
        else {
            break;
        };
        if size <= out.len() {
            out.truncate(size);
            return Some(out);
        }
        if out.try_reserve(size - out.len()).is_err() {
            break;
        }
        out.resize(size, 0);
    }
    None
}

pub(crate) fn render(capacity: usize, call: impl FnMut(&mut [u8]) -> u64) -> Option<String> {
    render_bytes(capacity, call).and_then(|out| String::from_utf8(out).ok())
}

pub(crate) fn join(text: &str, before: &str, terminal: bool) -> String {
    // SAFETY: Both UTF-8 inputs are live and disjoint from the output slice.
    transform(text, |out| unsafe {
        onda_join(
            text.as_ptr(),
            text.len(),
            before.as_ptr(),
            before.len(),
            terminal,
            out.as_mut_ptr(),
            out.len(),
        )
    })
}

pub(crate) fn preview(text: &str, limit: usize) -> String {
    // SAFETY: The input and output have separate storage and exact byte lengths.
    transform(text, |out| unsafe {
        onda_preview(
            text.as_ptr(),
            text.len(),
            limit as u64,
            out.as_mut_ptr(),
            out.len(),
        )
    })
}

pub(crate) fn unspaced(c: char) -> bool {
    // SAFETY: Every char is a valid Unicode scalar.
    unsafe { onda_unspaced(u32::from(c)) }
}

unsafe extern "C" {
    fn onda_replace(
        text: *const u8,
        len: usize,
        rules: *const u8,
        count: usize,
        out: *mut u8,
        size: usize,
    ) -> u64;
}

pub(crate) fn replace(text: &str, rules: &[crate::replacements::ReplacementRule]) -> String {
    if rules.is_empty() || text.is_empty() {
        return text.to_owned();
    }
    let Ok(json) = serde_json::to_vec(rules) else {
        return text.to_owned();
    };
    // SAFETY: Both read-only byte slices remain live and cannot alias the output.
    transform(text, |out| unsafe {
        onda_replace(
            text.as_ptr(),
            text.len(),
            json.as_ptr(),
            json.len(),
            out.as_mut_ptr(),
            out.len(),
        )
    })
}

unsafe extern "C" {
    fn onda_gesture(state: *mut LoneModifierGesture, event: u8, token: u64) -> u8;
    fn onda_press(
        state: *mut PressRouter,
        event: u8,
        mode: u8,
        phase: u8,
        pending: bool,
        now: u64,
        threshold: u64,
    ) -> u8;
}

pub(crate) fn gesture(state: &mut LoneModifierGesture, event: u8, token: u64) -> u8 {
    // SAFETY: The gesture is an exclusive borrow of the matching C layout.
    unsafe { onda_gesture(state, event, token) }
}

pub(crate) fn press(
    state: &mut PressRouter,
    event: u8,
    mode: u8,
    session: crate::hotkey::SessionSnapshot,
    now: std::time::Duration,
) -> u8 {
    use crate::types::SessionPhase;
    let phase = match session.phase {
        SessionPhase::Recording { provisional: true } => 1,
        SessionPhase::Recording { provisional: false } => 2,
        _ => 0,
    };
    // SAFETY: The router is an exclusive borrow of the matching C layout.
    unsafe {
        onda_press(
            state,
            event,
            mode,
            phase,
            session.start_pending,
            now.as_nanos().try_into().unwrap_or(u64::MAX),
            crate::hotkey::AUTOMATIC_HOLD_THRESHOLD.as_nanos() as u64,
        )
    }
}

unsafe extern "C" {
    fn onda_stabilize(
        prefix: *const u8,
        prefix_len: usize,
        last: *const u8,
        last_len: usize,
        next: *const u8,
        next_len: usize,
        confirmed: *mut u64,
        confirmed_len: usize,
        out: *mut u8,
        out_len: usize,
    ) -> u64;
}

pub(crate) fn stabilize(prefix: &mut String, previous: &str, text: &str) -> String {
    let mut confirmed = u64::MAX;
    // SAFETY: All inputs are immutable until the call returns. Both outputs
    // have disjoint, caller-owned storage with lengths in their own units.
    let result = transform(text, |out| unsafe {
        onda_stabilize(
            prefix.as_ptr(),
            prefix.len(),
            previous.as_ptr(),
            previous.len(),
            text.as_ptr(),
            text.len(),
            &mut confirmed,
            1,
            out.as_mut_ptr(),
            out.len(),
        )
    });
    if let Some(agreed) = result.get(..confirmed as usize)
        && agreed.starts_with(prefix.as_str())
    {
        prefix.push_str(&agreed[prefix.len()..]);
    }
    result
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct Review {
    pub original: u64,
    pub edited: u64,
    pub correction: bool,
    pub markdown: bool,
}

unsafe extern "C" {
    fn onda_review(
        before: *const u8,
        before_len: usize,
        after: *const u8,
        after_len: usize,
        report: *mut Review,
    ) -> u8;
}

pub(crate) fn review(raw: &str, cleaned: &str) -> (u8, Review) {
    let mut report = Review::default();
    // SAFETY: Both strings are borrowed and the report has C layout and is exclusively owned.
    let verdict = unsafe {
        onda_review(
            raw.as_ptr(),
            raw.len(),
            cleaned.as_ptr(),
            cleaned.len(),
            &mut report,
        )
    };
    (verdict, report)
}

use crate::{model_loads::ModelLoads, models::ModelId};

// SAFETY: Safe exports take only scalars and exclusive C-layout borrows.
// Blood does not retain any reference after the synchronous call.
unsafe extern "C" {
    pub(crate) safe fn onda_load_announce(state: &mut ModelLoads);
    pub(crate) safe fn onda_load_start(state: &mut ModelLoads);
    pub(crate) safe fn onda_load_finish(state: &mut ModelLoads);
    pub(crate) safe fn onda_load_wait(state: &mut ModelLoads, model: u8);
    pub(crate) safe fn onda_load_resume(state: &mut ModelLoads, model: u8) -> bool;
    pub(crate) safe fn onda_select_completed(
        pending: &mut u8,
        finished: u8,
        idle: bool,
        cancelled: bool,
    ) -> u8;
    pub(crate) safe fn onda_progress(
        published: f64,
        incoming: f64,
        elapsed: u64,
        interval: u64,
    ) -> f64;
    fn onda_model_routes(auto: bool, greek: bool, available: u8, out: *mut u8, len: usize) -> u64;
    fn onda_delete_model(
        model: u8,
        selected: bool,
        built_in: bool,
        installed: *const u8,
        len: usize,
        compatible: u8,
    ) -> u8;
}

pub(crate) fn routes(auto: bool, greek: bool, available: u8) -> Vec<ModelId> {
    let mut ids = [0u8; ModelId::ALL.len()];
    // SAFETY: the output slice is exclusively borrowed with its exact capacity.
    let n = unsafe { onda_model_routes(auto, greek, available, ids.as_mut_ptr(), ids.len()) };
    ids[..n as usize]
        .iter()
        .copied()
        .filter_map(ModelId::from_handle)
        .collect()
}

pub(crate) fn delete_model(
    model: u8,
    selected: bool,
    built_in: bool,
    installed: &[u8],
    compatible: u8,
) -> u8 {
    // SAFETY: the installed handles are borrowed only for this call.
    unsafe {
        onda_delete_model(
            model,
            selected,
            built_in,
            installed.as_ptr(),
            installed.len(),
            compatible,
        )
    }
}

pub(crate) fn preferences(bytes: &[u8], readable: bool) -> crate::preferences::Preferences {
    use crate::preferences::Preferences;
    unsafe extern "C" {
        fn onda_preferences(data: *const u8, len: usize, readable: bool, out: &mut Preferences);
    }
    let mut out = Preferences::default();
    // SAFETY: input has the exact byte count, output is a separate C-layout record.
    unsafe { onda_preferences(bytes.as_ptr(), bytes.len(), readable, &mut out) };
    out
}

#[repr(C)]
pub(crate) struct Retention {
    entries: u64,
    recordings: u64,
    bytes: u64,
    exhausted: bool,
}
impl Retention {
    pub(crate) fn new(entries: usize, recordings: usize, bytes: u64) -> Self {
        Self {
            entries: entries as u64,
            recordings: recordings as u64,
            bytes,
            exhausted: false,
        }
    }
}

unsafe extern "C" {
    pub(crate) safe fn onda_retain(
        room: &mut Retention,
        expired: bool,
        exempt: bool,
        recorded: bool,
        size: u64,
    ) -> u8;
    pub(crate) safe fn onda_history_page(stored: bool, matches: bool, enabled: bool) -> u8;
    fn onda_history_search(
        terms: *const u8,
        n: usize,
        text: *const u8,
        t: usize,
        raw: *const u8,
        r: usize,
        app: *const u8,
        a: usize,
    ) -> bool;
    fn onda_history_menu(original: bool, recorded: bool, items: *mut u8, n: usize) -> u64;
}
pub(crate) fn history_search(terms: &str, text: &str, raw: &str, app: &str) -> bool {
    // SAFETY: each string is valid UTF-8, borrowed for this call only.
    unsafe {
        onda_history_search(
            terms.as_ptr(),
            terms.len(),
            text.as_ptr(),
            text.len(),
            raw.as_ptr(),
            raw.len(),
            app.as_ptr(),
            app.len(),
        )
    }
}
pub(crate) fn history_menu(original: bool, recorded: bool, items: &mut [u8]) -> usize {
    // SAFETY: the output buffer is exclusively borrowed with its exact size.
    unsafe { onda_history_menu(original, recorded, items.as_mut_ptr(), items.len()) as usize }
}

unsafe extern "C" {
    pub(crate) safe fn onda_key_edit(loading: bool, known: bool, same: bool, empty: bool) -> u8;
    pub(crate) safe fn onda_cleanup_start(
        enabled: bool,
        empty: bool,
        needs_key: bool,
        available: bool,
    ) -> u8;
    pub(crate) safe fn onda_cleanup_reply(
        custom: bool,
        retry: bool,
        empty: bool,
        passed: bool,
    ) -> u8;
    fn onda_cleanup_message(
        text: *const u8,
        n: usize,
        app: *const u8,
        a: usize,
        out: *mut u8,
        len: usize,
    ) -> u64;
    fn onda_cleanup_unwrap(text: *const u8, n: usize, out: *mut u8, len: usize) -> u64;
}

pub(crate) fn cleanup_message(text: &str, app: &str) -> String {
    // SAFETY: independent UTF-8 inputs and a writable slice, all borrowed.
    render(text.len() + app.len() + 64, |out| unsafe {
        onda_cleanup_message(
            text.as_ptr(),
            text.len(),
            app.as_ptr(),
            app.len(),
            out.as_mut_ptr(),
            out.len(),
        )
    })
    .unwrap_or_default()
}

pub(crate) fn cleanup_unwrap(text: &str) -> String {
    // SAFETY: UTF-8 input and distinct output are live for each call.
    transform(text, |out| unsafe {
        onda_cleanup_unwrap(text.as_ptr(), text.len(), out.as_mut_ptr(), out.len())
    })
}

unsafe extern "C" {
    pub(crate) safe fn onda_delivery(typing: bool, trusted: bool) -> u8;
}

unsafe extern "C" {
    pub(crate) safe fn onda_open_setup(
        w: &mut crate::onboarding::Wizard,
        repair: bool,
        rerun: bool,
        completed: bool,
        shown: bool,
        permissions: bool,
    );
    pub(crate) safe fn onda_setup_hint(
        step: u8,
        repair: bool,
        language: bool,
        microphone: bool,
        trusted: bool,
        skipped: bool,
        needs_access: bool,
    ) -> u8;
    pub(crate) safe fn onda_navigate(
        w: &mut crate::onboarding::Wizard,
        forward: bool,
        blocked: bool,
    ) -> u8;
    pub(crate) safe fn onda_close_setup(
        completed: &mut bool,
        restore: bool,
        downloaded: bool,
        loaded: bool,
        busy: bool,
    ) -> bool;
    pub(crate) safe fn onda_setup_guidance(pending: bool, complete: bool, declined: bool) -> u8;
    pub(crate) safe fn onda_missing_permission(denied: bool, trusted: bool, needed: bool) -> u8;
}

#[derive(Default)]
#[repr(C)]
pub(crate) struct MenuInput {
    pub idle: bool,
    pub transcript: bool,
    pub failed: bool,
    pub loading: bool,
    pub installed: bool,
    pub saved_audio: bool,
    pub can_start: bool,
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct Menu {
    pub paste: bool,
    pub retry: bool,
    pub redownload: bool,
    pub recovery: u8,
}

unsafe extern "C" {
    pub(crate) safe fn onda_model_status(
        failed: bool,
        ready: bool,
        loading: bool,
        downloading: bool,
        busy: bool,
        forced: bool,
    ) -> u8;
    pub(crate) safe fn onda_show_progress(
        dismissed: &mut bool,
        preparing: bool,
        active: bool,
        notice: bool,
    ) -> bool;
    pub(crate) safe fn onda_menu(input: &mut MenuInput, items: &mut Menu);
    pub(crate) safe fn onda_menu_model(
        auto: bool,
        greek: bool,
        current: u8,
        installed: u8,
        supported: u8,
    ) -> u8;
}

unsafe extern "C" {
    fn onda_chat_body(
        provider: *const u8,
        p: usize,
        model: *const u8,
        m: usize,
        effort: *const u8,
        e: usize,
        instructions: *const u8,
        i: usize,
        prompt: *const u8,
        n: usize,
        out: *mut u8,
        len: usize,
    ) -> u64;
}

pub(crate) fn chat_body(
    provider: &str,
    model: &str,
    effort: &str,
    instructions: &str,
    prompt: &str,
) -> Option<String> {
    let capacity = model.len() + instructions.len() + prompt.len() + 256;
    // SAFETY: UTF-8 inputs are borrowed for this call and never overlap the output.
    render(capacity, |out| unsafe {
        onda_chat_body(
            provider.as_ptr(),
            provider.len(),
            model.as_ptr(),
            model.len(),
            effort.as_ptr(),
            effort.len(),
            instructions.as_ptr(),
            instructions.len(),
            prompt.as_ptr(),
            prompt.len(),
            out.as_mut_ptr(),
            out.len(),
        )
    })
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct PanelView {
    pub visible: bool,
    pub icon: bool,
    pub controls: bool,
    pub clock: bool,
    pub content: u8,
}

unsafe extern "C" {
    pub(crate) safe fn onda_panel(stage: &mut u8, next: u8) -> u8;
    pub(crate) safe fn onda_panel_view(
        stage: u8,
        notice: bool,
        silent: bool,
        preview: bool,
        out: &mut PanelView,
    );
    pub(crate) safe fn onda_clock(
        elapsed: u64,
        limit: u64,
        warning: u64,
        countdown: &mut bool,
    ) -> u64;
}

unsafe extern "C" {
    pub(crate) safe fn onda_select_model(installed: bool, selected: bool) -> u8;
    pub(crate) safe fn onda_reload(
        finished: u8,
        selected: u8,
        desired: u8,
        idle: bool,
        busy: bool,
    ) -> u8;
    pub(crate) safe fn onda_launch_model(
        setup: bool,
        notice: bool,
        declined: bool,
        fallback: u8,
    ) -> u8;
    pub(crate) safe fn onda_retry_multiplier(retries: u32) -> u32;
}

unsafe extern "C" {
    fn onda_prompt_kind(text: *const u8, n: usize, default: *const u8, d: usize) -> u8;
    fn onda_catalog_slug(raw: *const u8, n: usize, out: *mut u8, len: usize) -> u64;
    fn onda_catalog_resolve(stored: *const u8, n: usize, out: *mut u8, len: usize) -> u64;
    fn onda_listing_kind(provider: *const u8, n: usize) -> u8;
    fn onda_listing_auth(key: *const u8, n: usize, out: *mut u8, len: usize) -> u64;
    pub(crate) safe fn onda_listing_ok(status: u16) -> bool;
    fn onda_models_finish(json: *const u8, n: usize, out: *mut u64, len: usize) -> u64;
    fn onda_settings_caption(
        enabled: bool,
        keeps_audio: bool,
        computer: *const u8,
        n: usize,
        excludes: bool,
        out: *mut u8,
        len: usize,
    ) -> u64;
    fn onda_clear_title(count: u64, out: *mut u8, len: usize) -> u64;
    pub(crate) safe fn onda_recent_limit(enabled: bool, limit: u64) -> u64;
    fn onda_recent_text(transcript: *const u8, n: usize, out: *mut u8, len: usize) -> u64;
    fn onda_recent_app_span(app: *const u8, n: usize, span: *mut u64, len: usize) -> bool;
}

pub(crate) fn prompt_kind(text: &str, default: &str) -> u8 {
    // SAFETY: Both UTF-8 strings are live and read only for this call.
    unsafe { onda_prompt_kind(text.as_ptr(), text.len(), default.as_ptr(), default.len()) }
}

pub(crate) fn catalog_slug(raw: &str) -> Option<String> {
    // SAFETY: The input is borrowed and the output has separate storage.
    render(raw.len() + 1, |out| unsafe {
        onda_catalog_slug(raw.as_ptr(), raw.len(), out.as_mut_ptr(), out.len())
    })
}

pub(crate) fn catalog_resolve(stored: &str) -> Option<String> {
    // SAFETY: The input is borrowed and the output has separate storage.
    render(stored.len() + 1, |out| unsafe {
        onda_catalog_resolve(stored.as_ptr(), stored.len(), out.as_mut_ptr(), out.len())
    })
}

pub(crate) fn listing_kind(provider: &str) -> u8 {
    // SAFETY: The provider id is borrowed for this call only.
    unsafe { onda_listing_kind(provider.as_ptr(), provider.len()) }
}

pub(crate) fn listing_auth(key: &str) -> String {
    // SAFETY: The key is borrowed and the output has separate storage.
    render(key.len() + 8, |out| unsafe {
        onda_listing_auth(key.as_ptr(), key.len(), out.as_mut_ptr(), out.len())
    })
    .unwrap_or_default()
}

pub(crate) fn models_finish(json: &[u8], order: &mut [u64]) -> u64 {
    // SAFETY: Both buffers are borrowed for this synchronous call.
    unsafe { onda_models_finish(json.as_ptr(), json.len(), order.as_mut_ptr(), order.len()) }
}

pub(crate) fn settings_caption(
    enabled: bool,
    keeps_audio: bool,
    computer: &str,
    excludes: bool,
) -> String {
    // SAFETY: The computer term is borrowed and the output has separate storage.
    render(computer.len() + 128, |out| unsafe {
        onda_settings_caption(
            enabled,
            keeps_audio,
            computer.as_ptr(),
            computer.len(),
            excludes,
            out.as_mut_ptr(),
            out.len(),
        )
    })
    .unwrap_or_default()
}

pub(crate) fn clear_title(count: usize) -> String {
    // SAFETY: The output slice is exclusively borrowed for this call.
    render(64, |out| unsafe {
        onda_clear_title(count as u64, out.as_mut_ptr(), out.len())
    })
    .unwrap_or_default()
}

pub(crate) fn recent_text(transcript: &str) -> Option<String> {
    // SAFETY: The transcript is borrowed and the output has separate storage.
    render(transcript.len() + 1, |out| unsafe {
        onda_recent_text(
            transcript.as_ptr(),
            transcript.len(),
            out.as_mut_ptr(),
            out.len(),
        )
    })
}

pub(crate) fn recent_app_span(app: &str, span: &mut [u64; 2]) -> bool {
    // SAFETY: The app is borrowed and span is exclusively borrowed.
    unsafe { onda_recent_app_span(app.as_ptr(), app.len(), span.as_mut_ptr(), span.len()) }
}

#[repr(C)]
#[derive(Debug, Clone)]
pub(crate) struct PreRoll {
    samples: [f32; 7200],
    start: u64,
    len: u64,
}

impl Default for PreRoll {
    fn default() -> Self {
        Self {
            samples: [0.0; 7200],
            start: 0,
            len: 0,
        }
    }
}

unsafe extern "C" {
    fn onda_pre_roll_push(state: *mut PreRoll, samples: *const f32, len: usize);
    fn onda_pre_roll_take(state: *mut PreRoll, out: *mut f32, len: usize) -> u64;
    fn onda_pre_roll_clear(state: *mut PreRoll);
    fn onda_pre_roll_len(state: *const PreRoll) -> u64;
}

pub(crate) fn pre_roll_push(state: &mut PreRoll, samples: &[f32]) {
    // SAFETY: The state is exclusively borrowed and the input stays live for this call.
    unsafe { onda_pre_roll_push(state, samples.as_ptr(), samples.len()) }
}

pub(crate) fn pre_roll_take(state: &mut PreRoll, out: &mut [f32]) -> u64 {
    // SAFETY: State and output are disjoint exclusive borrows for this call.
    unsafe { onda_pre_roll_take(state, out.as_mut_ptr(), out.len()) }
}

pub(crate) fn pre_roll_clear(state: &mut PreRoll) {
    // SAFETY: The state is exclusively borrowed for this call.
    unsafe { onda_pre_roll_clear(state) }
}

pub(crate) fn pre_roll_len(state: &PreRoll) -> u64 {
    // SAFETY: The state is borrowed read-only for this call.
    unsafe { onda_pre_roll_len(state) }
}

#[repr(C)]
#[derive(Default)]
struct AppStatusOut {
    status: u8,
    progress: f64,
}

unsafe extern "C" {
    pub(crate) safe fn onda_percent(progress: f64) -> u32;
    safe fn onda_app_status(
        phase: u8,
        non_dictation: u8,
        progress: f64,
        known: bool,
        out: &mut AppStatusOut,
    );
}

pub(crate) fn app_status(phase: u8, non_dictation: u8, progress: f64, known: bool) -> (u8, f64) {
    let mut out = AppStatusOut::default();
    onda_app_status(phase, non_dictation, progress, known, &mut out);
    (out.status, out.progress)
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct TrayOut {
    pub icon: u8,
    pub red_tint: bool,
    pub progress: f64,
}

unsafe extern "C" {
    fn onda_tray_view(
        status: u8,
        missing: u8,
        pending: bool,
        progress: f64,
        naming: *const u8,
        naming_len: usize,
        out: *mut TrayOut,
        label: *mut u8,
        label_len: usize,
    ) -> u64;
}

pub(crate) fn tray_view(
    status: u8,
    missing: u8,
    pending: bool,
    progress: f64,
    naming: &str,
) -> (TrayOut, String) {
    let mut out = TrayOut::default();
    // SAFETY: The input and output buffers are live and disjoint for each call.
    let label = render(naming.len() + 64, |buf| unsafe {
        onda_tray_view(
            status,
            missing,
            pending,
            progress,
            naming.as_ptr(),
            naming.len(),
            &mut out,
            buf.as_mut_ptr(),
            buf.len(),
        )
    })
    .unwrap_or_default();
    (out, label)
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct UpdateControlOut {
    pub enabled: bool,
    pub action: u8,
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct UpdateCaptionOut {
    pub visible: bool,
    pub tone: u8,
}

unsafe extern "C" {
    fn onda_update_control(
        status: u8,
        failure: u8,
        dictating: bool,
        version: *const u8,
        version_len: usize,
        out: *mut UpdateControlOut,
        title: *mut u8,
        title_len: usize,
    ) -> u64;
    fn onda_update_caption(
        status: u8,
        failure: u8,
        dictating: bool,
        percent: u8,
        version: *const u8,
        version_len: usize,
        minimum_os: *const u8,
        minimum_os_len: usize,
        os_name: *const u8,
        os_name_len: usize,
        out: *mut UpdateCaptionOut,
        text: *mut u8,
        text_len: usize,
    ) -> u64;
}

pub(crate) fn update_control(
    status: u8,
    failure: u8,
    dictating: bool,
    version: &str,
) -> (UpdateControlOut, String) {
    let mut out = UpdateControlOut::default();
    // SAFETY: The input and output buffers are live and disjoint for each call.
    let title = render(version.len() + 64, |buf| unsafe {
        onda_update_control(
            status,
            failure,
            dictating,
            version.as_ptr(),
            version.len(),
            &mut out,
            buf.as_mut_ptr(),
            buf.len(),
        )
    })
    .unwrap_or_default();
    (out, title)
}

pub(crate) fn update_caption(
    status: u8,
    failure: u8,
    dictating: bool,
    percent: u8,
    version: &str,
    minimum_os: &str,
    os_name: &str,
) -> (UpdateCaptionOut, String) {
    let mut out = UpdateCaptionOut::default();
    let capacity = version.len() + minimum_os.len() + os_name.len() + 256;
    // SAFETY: The inputs are immutable and outputs are disjoint for each call.
    let text = render(capacity, |buf| unsafe {
        onda_update_caption(
            status,
            failure,
            dictating,
            percent,
            version.as_ptr(),
            version.len(),
            minimum_os.as_ptr(),
            minimum_os.len(),
            os_name.as_ptr(),
            os_name.len(),
            &mut out,
            buf.as_mut_ptr(),
            buf.len(),
        )
    })
    .unwrap_or_default();
    (out, text)
}

unsafe extern "C" {
    pub(crate) safe fn onda_globe_action(known: bool, usage: i64) -> u8;
    pub(crate) safe fn onda_globe_warning(action: u8) -> u8;
    pub(crate) safe fn onda_globe_fn_warning(
        lone_modifier_hotkeys: bool,
        is_fn: bool,
        action: u8,
    ) -> u8;
    pub(crate) safe fn onda_recorder_init(state: &mut ShortcutRecorder, lone_modifiers: bool);
    pub(crate) safe fn onda_recorder_start(state: &mut ShortcutRecorder);
    pub(crate) safe fn onda_recorder_failed(state: &mut ShortcutRecorder);
    pub(crate) safe fn onda_recorder_stop(state: &mut ShortcutRecorder) -> bool;
    pub(crate) safe fn onda_recorder_flags(
        state: &mut ShortcutRecorder,
        modifier: u8,
        held: u8,
        fn_key: bool,
    ) -> u8;
    pub(crate) safe fn onda_recorder_key(
        state: &mut ShortcutRecorder,
        escape: bool,
        error: u8,
    ) -> u8;
    pub(crate) safe fn onda_reenable(state: &mut StreamReenablePolicy, now: u64, window: u64)
    -> u8;
    pub(crate) safe fn onda_reenable_event(state: &mut StreamReenablePolicy);
    pub(crate) safe fn onda_retry_failure(
        state: &mut RegistrationRetry,
        lone_modifier: bool,
        trusted: bool,
    ) -> u8;
    pub(crate) safe fn onda_retry_trust(state: &mut RegistrationRetry, trusted: bool) -> bool;
    pub(crate) safe fn onda_retry_reset(state: &mut RegistrationRetry);
    pub(crate) safe fn onda_mailbox_report(
        state: &mut FailureMailbox,
        status: i32,
        out: &mut i32,
    ) -> bool;
    pub(crate) safe fn onda_mailbox_ready(state: &mut FailureMailbox, out: &mut i32) -> bool;
    pub(crate) safe fn onda_registration_notice(
        has_typing_permission: bool,
        lone_modifier: bool,
        has_error_code_term: bool,
        status: i32,
    ) -> u8;
    fn onda_cancel_modifiers(
        lone: bool,
        lone_family: u8,
        combo: u8,
        out: *mut u8,
        len: usize,
    ) -> u64;
    pub(crate) safe fn onda_hotkey_route(id: u32, pressed: bool, dictation: u32, cancel: u32)
    -> u8;
}

pub(crate) fn cancel_modifiers(lone: bool, lone_family: u8, combo: u8, out: &mut [u8]) -> usize {
    // SAFETY: The output slice is exclusively borrowed with its exact capacity.
    unsafe { onda_cancel_modifiers(lone, lone_family, combo, out.as_mut_ptr(), out.len()) as usize }
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct Resolution {
    pub kind: u8,
    pub model: u8,
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct DeclinedLoad {
    pub kind: u8,
    pub model: u8,
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct LoadTarget {
    pub model: u8,
    pub save: bool,
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct NoticeResponse {
    pub action: u8,
    pub declined: bool,
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct NoticeButton {
    pub label: u8,
    pub choice: u8,
    pub shortcut: u8,
}

unsafe extern "C" {
    pub(crate) safe fn onda_should_present_notice(onboarding_open: bool, notice_open: bool)
    -> bool;
    pub(crate) safe fn onda_notice_button(index: u8, out: &mut NoticeButton);
    pub(crate) safe fn onda_respond_to_notice(choice: u8, out: &mut NoticeResponse);
    pub(crate) safe fn onda_privacy_prompts_in_place(naming: u8) -> bool;
    pub(crate) safe fn onda_privacy_accepts_dropped_app(naming: u8) -> bool;
    pub(crate) safe fn onda_privacy_step_count(naming: u8) -> u8;
    fn onda_resolve_selection(
        has_system: bool,
        stored: *const u8,
        stored_len: usize,
        removed: *const u8,
        removed_len: usize,
        removed_new: *const u8,
        removed_new_len: usize,
        default_model: u8,
        downloaded: *const u8,
        downloaded_len: usize,
        out: &mut Resolution,
    );
    fn onda_pending_notice(
        kind: u8,
        from: *const u8,
        from_len: usize,
        to: u8,
        onboarding_pending: bool,
        last_shown_key: *const u8,
        last_shown_key_len: usize,
    ) -> bool;
    fn onda_is_declined(
        kind: u8,
        from: *const u8,
        from_len: usize,
        to: u8,
        declined_key: *const u8,
        declined_key_len: usize,
    ) -> bool;
    fn onda_declined_fallback(recommended: u8, downloaded: *const u8, downloaded_len: usize) -> u8;
    fn onda_declined_load(
        kind: u8,
        from: *const u8,
        from_len: usize,
        to: u8,
        declined_key: *const u8,
        declined_key_len: usize,
        recommended: u8,
        downloaded: *const u8,
        downloaded_len: usize,
        out: &mut DeclinedLoad,
    );
    fn onda_load_target(
        has_system: bool,
        stored: *const u8,
        stored_len: usize,
        default_model: u8,
        out: &mut LoadTarget,
    );
    fn onda_removed_download_folders(
        folders: *const u8,
        folders_len: usize,
        removed: *const u8,
        removed_len: usize,
        out: *mut u32,
        out_len: usize,
    ) -> u64;
    fn onda_notice_key(
        from: *const u8,
        from_len: usize,
        to: u8,
        out: *mut u8,
        out_len: usize,
    ) -> u64;
    fn onda_notice_title(out: *mut u8, out_len: usize) -> u64;
    fn onda_notice_body(model: *const u8, model_len: usize, out: *mut u8, out_len: usize) -> u64;
    fn onda_notice_label(label: u8, out: *mut u8, out_len: usize) -> u64;
    fn onda_privacy_phrase(naming: u8, phrase: u8, out: *mut u8, out_len: usize) -> u64;
    fn onda_privacy_step_text(step: u8, out: *mut u8, out_len: usize) -> u64;
    fn onda_privacy_step_note(step: u8, out: *mut u8, out_len: usize) -> u64;
}

fn encode_names<'a>(names: impl Iterator<Item = &'a str>) -> Vec<u8> {
    let mut out = Vec::new();
    for name in names {
        let len = u32::try_from(name.len()).unwrap_or(u32::MAX);
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
    }
    out
}

fn handles(models: &[ModelId]) -> Vec<u8> {
    models.iter().map(|model| model.handle()).collect()
}

pub(crate) fn resolve_selection(
    has_system: bool,
    stored: &str,
    removed: &[(&str, ModelId)],
    default_model: ModelId,
    downloaded: &[ModelId],
) -> Resolution {
    let removed_old = encode_names(removed.iter().map(|(old, _)| *old));
    let removed_new: Vec<u8> = removed.iter().map(|(_, model)| model.handle()).collect();
    let downloaded = handles(downloaded);
    let mut out = Resolution::default();
    // SAFETY: Inputs stay live for this call and the output is exclusively borrowed.
    unsafe {
        onda_resolve_selection(
            has_system,
            stored.as_ptr(),
            stored.len(),
            removed_old.as_ptr(),
            removed_old.len(),
            removed_new.as_ptr(),
            removed_new.len(),
            default_model.handle(),
            downloaded.as_ptr(),
            downloaded.len(),
            &mut out,
        );
    }
    out
}

pub(crate) fn pending_notice(
    kind: u8,
    from: &str,
    to: u8,
    onboarding_pending: bool,
    last_shown_key: &str,
) -> bool {
    // SAFETY: Both strings are valid UTF-8 and borrowed for this call only.
    unsafe {
        onda_pending_notice(
            kind,
            from.as_ptr(),
            from.len(),
            to,
            onboarding_pending,
            last_shown_key.as_ptr(),
            last_shown_key.len(),
        )
    }
}

pub(crate) fn is_declined(kind: u8, from: &str, to: u8, declined_key: &str) -> bool {
    // SAFETY: Both strings are valid UTF-8 and borrowed for this call only.
    unsafe {
        onda_is_declined(
            kind,
            from.as_ptr(),
            from.len(),
            to,
            declined_key.as_ptr(),
            declined_key.len(),
        )
    }
}

pub(crate) fn declined_fallback(
    recommended: Option<ModelId>,
    downloaded: &[ModelId],
) -> Option<ModelId> {
    let downloaded = handles(downloaded);
    let recommended = recommended.map_or(0, ModelId::handle);
    // SAFETY: The downloaded handles are borrowed for this call only.
    let handle =
        unsafe { onda_declined_fallback(recommended, downloaded.as_ptr(), downloaded.len()) };
    ModelId::from_handle(handle)
}

pub(crate) fn declined_load(
    kind: u8,
    from: &str,
    to: u8,
    declined_key: &str,
    recommended: Option<ModelId>,
    downloaded: &[ModelId],
) -> DeclinedLoad {
    let downloaded = handles(downloaded);
    let recommended = recommended.map_or(0, ModelId::handle);
    let mut out = DeclinedLoad::default();
    // SAFETY: Strings stay live for this call and the output is exclusively borrowed.
    unsafe {
        onda_declined_load(
            kind,
            from.as_ptr(),
            from.len(),
            to,
            declined_key.as_ptr(),
            declined_key.len(),
            recommended,
            downloaded.as_ptr(),
            downloaded.len(),
            &mut out,
        );
    }
    out
}

pub(crate) fn load_target(has_system: bool, stored: &str, default_model: ModelId) -> LoadTarget {
    let mut out = LoadTarget::default();
    // SAFETY: The stored string stays live for this call and the output is exclusively borrowed.
    unsafe {
        onda_load_target(
            has_system,
            stored.as_ptr(),
            stored.len(),
            default_model.handle(),
            &mut out,
        );
    }
    out
}

pub(crate) fn removed_download_folders(
    folder_names: &[&str],
    removed: &[(&str, ModelId)],
) -> Vec<usize> {
    let folders = encode_names(folder_names.iter().copied());
    let old = encode_names(removed.iter().map(|(old, _)| *old));
    let mut indices = vec![0u32; folder_names.len()];
    // SAFETY: Encoded names stay live for this call and the output is exclusively borrowed.
    let count = unsafe {
        onda_removed_download_folders(
            folders.as_ptr(),
            folders.len(),
            old.as_ptr(),
            old.len(),
            indices.as_mut_ptr(),
            indices.len(),
        )
    };
    let count = usize::try_from(count).unwrap_or(0).min(indices.len());
    indices.truncate(count);
    indices.into_iter().map(|index| index as usize).collect()
}

pub(crate) fn notice_key(from: &str, to: ModelId) -> String {
    render(from.len() + 32, |out| {
        // SAFETY: The input string and output buffer are disjoint and live for this call.
        unsafe {
            onda_notice_key(
                from.as_ptr(),
                from.len(),
                to.handle(),
                out.as_mut_ptr(),
                out.len(),
            )
        }
    })
    .unwrap_or_default()
}

pub(crate) fn notice_title() -> String {
    // SAFETY: The output buffer is exclusively borrowed for this call.
    render(32, |out| unsafe {
        onda_notice_title(out.as_mut_ptr(), out.len())
    })
    .unwrap_or_default()
}

pub(crate) fn notice_body(model: &str) -> String {
    render(model.len() + 128, |out| {
        // SAFETY: The model name and output buffer are disjoint and live for this call.
        unsafe { onda_notice_body(model.as_ptr(), model.len(), out.as_mut_ptr(), out.len()) }
    })
    .unwrap_or_default()
}

pub(crate) fn notice_label(label: u8) -> &'static str {
    use std::sync::OnceLock;
    static LABELS: [OnceLock<String>; 3] = [const { OnceLock::new() }; 3];
    let Some(cache) = LABELS.get(usize::from(label)) else {
        return "";
    };
    cache
        .get_or_init(|| {
            // SAFETY: The output buffer is exclusively borrowed for this call.
            render(32, |out| unsafe {
                onda_notice_label(label, out.as_mut_ptr(), out.len())
            })
            .unwrap_or_default()
        })
        .as_str()
}

pub(crate) fn notice_buttons() -> [NoticeButton; 3] {
    std::array::from_fn(|index| {
        let mut out = NoticeButton::default();
        onda_notice_button(index as u8, &mut out);
        out
    })
}

pub(crate) fn notice_response(choice: u8) -> NoticeResponse {
    let mut out = NoticeResponse::default();
    onda_respond_to_notice(choice, &mut out);
    out
}

pub(crate) fn privacy_prompts_in_place(naming: u8) -> bool {
    onda_privacy_prompts_in_place(naming)
}

pub(crate) fn privacy_accepts_dropped_app(naming: u8) -> bool {
    onda_privacy_accepts_dropped_app(naming)
}

pub(crate) fn privacy_step_count(naming: u8) -> u8 {
    onda_privacy_step_count(naming)
}

pub(crate) fn privacy_phrase(naming: u8, phrase: u8) -> &'static str {
    use std::sync::OnceLock;
    const PHRASES_PER_NAMING: usize = 12;
    static PHRASES: [OnceLock<String>; 4 * PHRASES_PER_NAMING] =
        [const { OnceLock::new() }; 4 * PHRASES_PER_NAMING];
    let index = usize::from(naming) * PHRASES_PER_NAMING + usize::from(phrase);
    let Some(cache) = PHRASES.get(index) else {
        return "";
    };
    cache
        .get_or_init(|| {
            // SAFETY: The output buffer is exclusively borrowed for this call.
            render(256, |out| unsafe {
                onda_privacy_phrase(naming, phrase, out.as_mut_ptr(), out.len())
            })
            .unwrap_or_default()
        })
        .as_str()
}

pub(crate) fn privacy_step_text(step: u8) -> &'static str {
    use std::sync::OnceLock;
    static TEXTS: [OnceLock<String>; 5] = [const { OnceLock::new() }; 5];
    let Some(cache) = TEXTS.get(usize::from(step)) else {
        return "";
    };
    cache
        .get_or_init(|| {
            // SAFETY: The output buffer is exclusively borrowed for this call.
            render(256, |out| unsafe {
                onda_privacy_step_text(step, out.as_mut_ptr(), out.len())
            })
            .unwrap_or_default()
        })
        .as_str()
}

pub(crate) fn privacy_step_note(step: u8) -> Option<&'static str> {
    use std::sync::OnceLock;
    static NOTES: [OnceLock<Option<String>>; 5] = [const { OnceLock::new() }; 5];
    let cache = NOTES.get(usize::from(step))?;
    cache
        .get_or_init(|| {
            // SAFETY: The output buffer is exclusively borrowed for this call.
            render(128, |out| unsafe {
                onda_privacy_step_note(step, out.as_mut_ptr(), out.len())
            })
        })
        .as_deref()
}
