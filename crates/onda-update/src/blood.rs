//! FFI to the Blood update rules. No pointer escapes a call.
use crate::feed::{FeedError, Origins, Release};

type P = *const u8;
type M = *mut u8;

unsafe extern "C" {
    fn onda_uf_check(p: P, pn: usize, o: P, on: usize, st: M, out: M, out_len: usize) -> u64;
    fn onda_uf_allows(o: P, on: usize, u: P, un: usize, redirect: bool) -> bool;
    fn onda_uf_predicate(kind: u8, text: P, len: usize) -> bool;
    fn onda_uf_os_parse(text: P, len: usize, out: *mut u32, out_len: usize) -> bool;
    fn onda_uf_os_cmp(a0: u32, a1: u32, a2: u32, b0: u32, b1: u32, b2: u32) -> i8;
    fn onda_uf_decide(request: P, len: usize, out: M, out_len: usize) -> u64;
    fn onda_uf_prefs(op: u8, a: P, al: usize, b: P, bl: usize, out: M, out_len: usize) -> u64;
}

fn render(capacity: usize, mut call: impl FnMut(&mut [u8]) -> u64) -> Option<String> {
    let mut out = vec![0; capacity];
    for _ in 0..2 {
        let size = usize::try_from(call(&mut out).checked_sub(1)?).ok()?;
        if size <= out.len() {
            out.truncate(size);
            return String::from_utf8(out).ok();
        }
        out.resize(size, 0);
    }
    None
}

pub(crate) fn check(payload: &[u8], origins: &Origins) -> Result<Release, FeedError> {
    let o = serde_json::to_vec(origins).unwrap_or_default();
    let mut status = 0u8;
    let (p, pn, o, on) = (payload.as_ptr(), payload.len(), o.as_ptr(), o.len());
    // SAFETY: inputs are live and output is exclusively borrowed for this call.
    let out = render(payload.len() * 2 + 512, |out| unsafe {
        onda_uf_check(p, pn, o, on, &mut status, out.as_mut_ptr(), out.len())
    })
    .ok_or_else(|| FeedError::Malformed("unreadable check result".to_owned()))?;
    match status {
        0 => serde_json::from_str(&out).map_err(|e| FeedError::Malformed(e.to_string())),
        1 => Err(FeedError::WrongIdentity(out)),
        _ => Err(FeedError::Malformed(out)),
    }
}

pub(crate) fn allows(origins: &Origins, url: &str, redirect: bool) -> bool {
    let o = serde_json::to_vec(origins).unwrap_or_default();
    let (o, on, u, un) = (o.as_ptr(), o.len(), url.as_ptr(), url.len());
    // SAFETY: inputs are live for this synchronous call.
    unsafe { onda_uf_allows(o, on, u, un, redirect) }
}

pub(crate) fn predicate(kind: u8, text: &str) -> bool {
    // SAFETY: the input is borrowed for this call.
    unsafe { onda_uf_predicate(kind, text.as_ptr(), text.len()) }
}

pub(crate) fn os_parse(text: &str, out: &mut [u32; 3]) -> bool {
    // SAFETY: input is live and output is exclusively borrowed with three slots.
    unsafe { onda_uf_os_parse(text.as_ptr(), text.len(), out.as_mut_ptr(), out.len()) }
}

pub(crate) fn os_cmp(a: [u32; 3], b: [u32; 3]) -> i8 {
    // SAFETY: all inputs are scalars.
    unsafe { onda_uf_os_cmp(a[0], a[1], a[2], b[0], b[1], b[2]) }
}

pub(crate) fn decide(request: &[u8]) -> Option<String> {
    // SAFETY: input is live and output is exclusively borrowed for this call.
    render(request.len() + 256, |out| unsafe {
        onda_uf_decide(request.as_ptr(), request.len(), out.as_mut_ptr(), out.len())
    })
}

pub(crate) fn prefs(op: u8, first: &[u8], second: &[u8], capacity: usize) -> Option<String> {
    let (a, al, b, bl) = (first.as_ptr(), first.len(), second.as_ptr(), second.len());
    // SAFETY: inputs are live and output is exclusively borrowed for this call.
    render(capacity, |out| unsafe {
        onda_uf_prefs(op, a, al, b, bl, out.as_mut_ptr(), out.len())
    })
}
