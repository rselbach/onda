//! FFI for the user-message catalog, routing rules, and login-item copy.
//! Op codes match the `MSG_*` constants in `blood/messages.blood`.
use std::sync::OnceLock;

use super::render;

unsafe extern "C" {
    fn onda_msg_text(
        op: u8,
        a: u8,
        b: u8,
        c: bool,
        arg1: *const u8,
        arg1_len: usize,
        arg2: *const u8,
        arg2_len: usize,
        out: *mut u8,
        out_len: usize,
    ) -> u64;
    #[link_name = "onda_msg_rule"]
    pub(crate) safe fn rule(op: u8, a: u8, b: u8, c: bool, x: u64, y: u64) -> u64;
}

pub(crate) fn text(op: u8, a: u8, b: u8, c: bool, arg1: &str, arg2: &str) -> Option<String> {
    let capacity = arg1.len() + arg2.len() + 256;
    // SAFETY: Both UTF-8 arguments are live and the output has separate storage.
    render(capacity, |out| unsafe {
        onda_msg_text(
            op,
            a,
            b,
            c,
            arg1.as_ptr(),
            arg1.len(),
            arg2.as_ptr(),
            arg2.len(),
            out.as_mut_ptr(),
            out.len(),
        )
    })
}

fn cached(cell: &'static OnceLock<String>, op: u8, a: u8) -> &'static str {
    cell.get_or_init(|| text(op, a, 0, false, "", "").unwrap_or_default())
        .as_str()
}

pub(crate) fn user_title(tag: u8) -> &'static str {
    static TITLES: [OnceLock<String>; 22] = [const { OnceLock::new() }; 22];
    let Some(cell) = TITLES.get(usize::from(tag)) else {
        return "";
    };
    cached(cell, 0, tag)
}

pub(crate) fn user_body(tag: u8, tray_term: &str, arg: &str, files_on_disk: bool) -> String {
    text(1, tag, 0, files_on_disk, tray_term, arg).unwrap_or_default()
}

pub(crate) fn rate_allow(has_previous: bool, previous: u64, now: u64) -> bool {
    rule(5, 0, 0, has_previous, previous, now) != 0
}

pub(crate) fn login_button_title() -> &'static str {
    static TITLE: OnceLock<String> = OnceLock::new();
    cached(&TITLE, 3, 0)
}
