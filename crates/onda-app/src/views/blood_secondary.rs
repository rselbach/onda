//! Coarse JSON-in / JSON-out bindings to `views_secondary.blood`.
//! All `unsafe` FFI calls for secondary view builders stay in this module.

use serde::{Deserialize, Serialize, de::DeserializeOwned};

unsafe extern "C" {
    pub(super) fn onda_vs_about(input: *const u8, len: usize, out: *mut u8, size: usize) -> u64;
    pub(super) fn onda_vs_speech(input: *const u8, len: usize, out: *mut u8, size: usize) -> u64;
    pub(super) fn onda_vs_getting_started(
        input: *const u8,
        len: usize,
        out: *mut u8,
        size: usize,
    ) -> u64;
    pub(super) fn onda_vs_hotkey(input: *const u8, len: usize, out: *mut u8, size: usize) -> u64;
    pub(super) fn onda_vs_replacements(
        input: *const u8,
        len: usize,
        out: *mut u8,
        size: usize,
    ) -> u64;
    pub(super) fn onda_vs_notice(input: *const u8, len: usize, out: *mut u8, size: usize) -> u64;
    fn onda_vs_sidebar(out: *mut u8, size: usize) -> u64;
}

type JsonFn = unsafe extern "C" fn(*const u8, usize, *mut u8, usize) -> u64;

fn render_json(capacity: usize, mut call: impl FnMut(&mut [u8]) -> u64) -> Vec<u8> {
    let mut out = vec![0u8; capacity];
    for _ in 0..2 {
        let size = call(&mut out)
            .checked_sub(1)
            .and_then(|n| usize::try_from(n).ok())
            .expect("Blood view builder returned invalid status");
        if size <= out.len() {
            out.truncate(size);
            return out;
        }
        out.resize(size, 0);
    }
    panic!("Blood view builder exceeded retry capacity");
}

pub(super) fn call_json<In: Serialize, Out: DeserializeOwned>(
    input: &In,
    capacity: usize,
    f: JsonFn,
) -> Out {
    let bytes = serde_json::to_vec(input).expect("serialize view builder input");
    // SAFETY: `bytes` is live and disjoint from `out` for the synchronous call.
    let raw = render_json(capacity, |out| unsafe {
        f(bytes.as_ptr(), bytes.len(), out.as_mut_ptr(), out.len())
    });
    serde_json::from_slice(&raw).expect("deserialize Blood view builder output")
}

pub(super) fn sidebar() -> Vec<super::SidebarGroup> {
    // SAFETY: `out` is exclusively borrowed with its exact capacity.
    let raw = render_json(1024, |out| unsafe {
        onda_vs_sidebar(out.as_mut_ptr(), out.len())
    });
    serde_json::from_slice(&raw).expect("deserialize Blood sidebar")
}

pub(super) fn de_variant<'de, T, D: serde::Deserializer<'de>>(
    d: D,
    valid: &'static [&'static str],
    parse: impl FnOnce(&str) -> Option<T>,
) -> Result<T, D::Error> {
    let s = String::deserialize(d)?;
    parse(&s).ok_or_else(|| serde::de::Error::unknown_variant(&s, valid))
}
