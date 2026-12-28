//! Borrowed-slice ABI of the Blood local cleanup protocol and manifest.

use std::ffi::{CStr, c_char};

use onda_domain::manifest::ManifestFile;

#[rustfmt::skip]
unsafe extern "C" {
    fn onda_acl_prompt_system_head() -> *const c_char;
    fn onda_acl_prompt_mid() -> *const c_char;
    fn onda_acl_prompt_tail() -> *const c_char;
    fn onda_acl_sanitize_app(raw: *const u8, raw_len: usize, out: *mut u8, out_len: usize) -> u64;
    fn onda_acl_escape_transcript(input: *const u8, input_len: usize, out: *mut u8, out_len: usize) -> u64;
    fn onda_acl_request_encode(transcript: *const u8, transcript_len: usize, app: *const u8, app_len: usize, has_app: bool, timeout_ms: u64, out: *mut u8, out_len: usize) -> u64;
    fn onda_acl_response_encode(ok: bool, text: *const u8, text_len: usize, has_text: bool, error: *const u8, error_len: usize, has_error: bool, out: *mut u8, out_len: usize) -> u64;
    fn onda_acl_request_decode(line: *const u8, len: usize, out: *mut u8, out_len: usize) -> u64;
    fn onda_acl_response_decode(line: *const u8, len: usize, out: *mut u8, out_len: usize) -> u64;
    fn onda_acl_manifest_base_url() -> *const c_char;
    fn onda_acl_manifest_path() -> *const c_char;
    fn onda_acl_manifest_size() -> u64;
    fn onda_acl_manifest_sha256() -> *const c_char;
}

#[rustfmt::skip]
fn input(s: &str) -> (*const u8, usize) {
    if s.is_empty() { (std::ptr::null(), 0) } else { (s.as_ptr(), s.len()) }
}
#[rustfmt::skip]
fn render(capacity: usize, mut call: impl FnMut(&mut [u8]) -> u64) -> Option<String> {
    let mut out = vec![0; capacity.max(1)];
    let size = call(&mut out).checked_sub(1).and_then(|n| usize::try_from(n).ok())?;
    if size > out.len() { out.try_reserve(size - out.len()).ok()?; out.resize(size, 0); call(&mut out); }
    out.truncate(size);
    String::from_utf8(out).ok()
}
macro_rules! cstr_export {
    ($fn_name:ident, $ffi:ident) => {
        pub(crate) fn $fn_name() -> &'static str {
            // SAFETY: The export returns a static NUL-terminated literal.
            unsafe { CStr::from_ptr($ffi()).to_str().unwrap_or("") }
        }
    };
}
cstr_export!(prompt_system_head, onda_acl_prompt_system_head);
cstr_export!(prompt_mid, onda_acl_prompt_mid);
cstr_export!(prompt_tail, onda_acl_prompt_tail);
cstr_export!(manifest_base_url, onda_acl_manifest_base_url);
cstr_export!(manifest_path, onda_acl_manifest_path);
cstr_export!(manifest_sha256, onda_acl_manifest_sha256);
#[rustfmt::skip]
pub(crate) fn sanitize_app(raw: &str) -> Option<String> {
    let (ptr, len) = input(raw);
    // SAFETY: The input is borrowed and the output has separate storage.
    render(raw.len() + 1, |out| unsafe { onda_acl_sanitize_app(ptr, len, out.as_mut_ptr(), out.len()) })
}
#[rustfmt::skip]
pub(crate) fn escape_transcript(text: &str) -> String {
    let (ptr, len) = input(text);
    // SAFETY: The input is borrowed and the output has separate storage.
    render(text.len() + 16, |out| unsafe { onda_acl_escape_transcript(ptr, len, out.as_mut_ptr(), out.len()) })
        .unwrap_or_default()
}
#[rustfmt::skip]
pub(crate) fn encode_request(transcript: &str, app_name: Option<&str>, timeout_ms: u64) -> String {
    let app = app_name.unwrap_or("");
    let (tp, tn) = input(transcript);
    let (ap, an) = input(app);
    render(transcript.len() + app.len() + 64, |out| {
        // SAFETY: Both inputs are borrowed and the output is separate storage.
        unsafe { onda_acl_request_encode(tp, tn, ap, an, app_name.is_some(), timeout_ms, out.as_mut_ptr(), out.len()) }
    })
    .unwrap_or_default()
}
#[rustfmt::skip]
pub(crate) fn encode_response(ok: bool, text: Option<&str>, error: Option<&str>) -> String {
    let text_value = text.unwrap_or("");
    let error_value = error.unwrap_or("");
    let (tp, tn) = input(text_value);
    let (ep, en) = input(error_value);
    render(text_value.len() + error_value.len() + 64, |out| {
        // SAFETY: Both inputs are borrowed and the output is separate storage.
        unsafe { onda_acl_response_encode(ok, tp, tn, text.is_some(), ep, en, error.is_some(), out.as_mut_ptr(), out.len()) }
    })
    .unwrap_or_default()
}
#[rustfmt::skip]
pub(crate) fn decode_request(line: &str) -> Option<String> {
    let (ptr, len) = input(line);
    // SAFETY: The input is borrowed and the output has separate storage.
    render(line.len() + 64, |out| unsafe { onda_acl_request_decode(ptr, len, out.as_mut_ptr(), out.len()) })
}
#[rustfmt::skip]
pub(crate) fn decode_response(line: &str) -> Option<String> {
    let (ptr, len) = input(line);
    // SAFETY: The input is borrowed and the output has separate storage.
    render(line.len() + 64, |out| unsafe { onda_acl_response_decode(ptr, len, out.as_mut_ptr(), out.len()) })
}
pub(crate) fn manifest_file() -> ManifestFile {
    ManifestFile {
        path: manifest_path(),
        size: unsafe { onda_acl_manifest_size() },
        sha256: Some(manifest_sha256()),
    }
}
