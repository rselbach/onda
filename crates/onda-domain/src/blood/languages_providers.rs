//! FFI for languages and locale copy.
use std::sync::OnceLock;

use super::render;

unsafe extern "C" {
    fn onda_lp_render(
        op: u8,
        a: *const u8,
        an: usize,
        b: *const u8,
        bn: usize,
        out: *mut u8,
        on: usize,
    ) -> u64;
    fn onda_lp_query(op: u8, a: *const u8, an: usize, b: *const u8, bn: usize, index: u8) -> u64;
    fn onda_lp_popular(out: *mut u8, len: usize) -> u64;
}

fn render_op(op: u8, a: &[u8], b: &[u8]) -> Option<String> {
    // SAFETY: Inputs are borrowed and the output has separate storage.
    render(64, |out| unsafe {
        onda_lp_render(
            op,
            a.as_ptr(),
            a.len(),
            b.as_ptr(),
            b.len(),
            out.as_mut_ptr(),
            out.len(),
        )
    })
}

fn query(op: u8, a: &[u8], b: &[u8], index: u8) -> u64 {
    // SAFETY: Inputs are borrowed for this synchronous call.
    unsafe { onda_lp_query(op, a.as_ptr(), a.len(), b.as_ptr(), b.len(), index) }
}

pub(crate) fn lp_language_count() -> u8 {
    query(0, &[], &[], 0) as u8
}

pub(crate) fn lp_language_text(index: u8, field: u8) -> &'static str {
    static CACHE: [[OnceLock<String>; 5]; 64] = [const { [const { OnceLock::new() }; 5] }; 64];
    CACHE[usize::from(index)][usize::from(field)]
        .get_or_init(|| render_op(0, &[index, field], &[]).unwrap_or_default())
        .as_str()
}

pub(crate) fn lp_language_alternates(index: u8) -> &'static [&'static str] {
    static CACHE: [OnceLock<Vec<&'static str>>; 64] = [const { OnceLock::new() }; 64];
    CACHE[usize::from(index)]
        .get_or_init(|| {
            let raw = lp_language_text(index, 4);
            if raw.is_empty() {
                Vec::new()
            } else {
                raw.split('\n').collect()
            }
        })
        .as_slice()
}

pub(crate) fn lp_language_from_code(code: &str) -> Option<u8> {
    query(1, code.as_bytes(), &[], 0)
        .checked_sub(1)
        .map(|index| index as u8)
}

pub(crate) fn lp_language_popular(index: u8) -> bool {
    query(2, &[], &[], index) != 0
}

pub(crate) fn lp_language_matches(index: u8, query_text: &str) -> bool {
    query(3, query_text.as_bytes(), &[], index) != 0
}

pub(crate) fn lp_popular(out: &mut [u8]) -> usize {
    // SAFETY: The output slice is exclusively borrowed for this call.
    unsafe { onda_lp_popular(out.as_mut_ptr(), out.len()) as usize }
}

pub(crate) fn lp_system_locale(language: &str, os_locale: &str) -> String {
    render_op(1, language.as_bytes(), os_locale.as_bytes()).unwrap_or_default()
}

pub(crate) fn lp_unsupported_locale(name: &str) -> String {
    render_op(2, name.as_bytes(), &[]).unwrap_or_default()
}
