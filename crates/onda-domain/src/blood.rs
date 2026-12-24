//! Borrowed-slice ABI of the Blood dictation engine. No pointer escapes a call.
//! Keep these declarations in sync with `blood build --emit-header`.
use crate::hotkey::{LoneModifierGesture, PressRouter};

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
fn transform(text: &str, mut call: impl FnMut(&mut [u8]) -> u64) -> String {
    let mut out = vec![0; text.len() + 16];
    for _ in 0..2 {
        let Some(size) = call(&mut out)
            .checked_sub(1)
            .and_then(|n| usize::try_from(n).ok())
        else {
            break;
        };
        if size <= out.len() {
            out.truncate(size);
            return String::from_utf8(out).unwrap_or_else(|_| text.to_owned());
        }
        if out.try_reserve(size - out.len()).is_err() {
            break;
        }
        out.resize(size, 0);
    }
    text.to_owned()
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
