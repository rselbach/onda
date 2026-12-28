//! FFI for the shortcut model, key names, and presets.
use super::render;

unsafe extern "C" {
    pub(crate) safe fn onda_sc_modifier_key_bit(key: u8) -> u8;
    pub(crate) safe fn onda_sc_held_only(key: u8) -> u8;
    pub(crate) safe fn onda_sc_held_contains(key: u8, modifiers: u8, fn_key: bool) -> bool;
    fn onda_sc_query(op: u8, key: *const u8, len: usize, modifiers: u8) -> u8;
    fn onda_sc_text(
        op: u8,
        a: *const u8,
        a_len: usize,
        b: *const u8,
        b_len: usize,
        c: *const u8,
        c_len: usize,
        out: *mut u8,
        out_len: usize,
    ) -> u64;
}

pub(crate) fn query(op: u8, key: &str, modifiers: u8) -> u8 {
    // SAFETY: The key is borrowed for this synchronous call.
    unsafe { onda_sc_query(op, key.as_ptr(), key.len(), modifiers) }
}

pub(crate) fn text(op: u8, a: &str, b: &str, c: &str) -> String {
    // SAFETY: Inputs are borrowed and the output has separate storage.
    render(a.len() + b.len() + c.len() + 128, |out| unsafe {
        onda_sc_text(
            op,
            a.as_ptr(),
            a.len(),
            b.as_ptr(),
            b.len(),
            c.as_ptr(),
            c.len(),
            out.as_mut_ptr(),
            out.len(),
        )
    })
    .unwrap_or_default()
}
