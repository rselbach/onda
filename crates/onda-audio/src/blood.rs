//! Borrowed-slice ABI of the Blood streaming resampler.

#[rustfmt::skip]
unsafe extern "C" {
    fn onda_acl_resampler_new(input_rate: u64) -> u64;
    fn onda_acl_resampler_free(handle: u64);
    fn onda_acl_resampler_process_count(handle: u64, input_len: u64) -> u64;
    fn onda_acl_resampler_process(handle: u64, input: *const f32, input_len: usize, out: *mut f32, out_len: usize) -> u64;
    fn onda_acl_resampler_flush_count(handle: u64) -> u64;
    fn onda_acl_resampler_flush(handle: u64, out: *mut f32, out_len: usize) -> u64;
    fn onda_acl_resampler_reset(handle: u64);
}

pub(crate) fn resampler_new(input_rate: u64) -> u64 {
    // SAFETY: Scalar arguments only; Blood returns an owned handle or zero.
    unsafe { onda_acl_resampler_new(input_rate) }
}
pub(crate) fn resampler_free(handle: u64) {
    // SAFETY: The handle came from `resampler_new` and is freed once.
    unsafe { onda_acl_resampler_free(handle) }
}
#[rustfmt::skip]
pub(crate) fn resampler_process_count(handle: u64, input_len: usize) -> usize {
    // SAFETY: Scalar arguments only; the handle is live for this call.
    usize::try_from(unsafe { onda_acl_resampler_process_count(handle, input_len as u64) }).unwrap_or(usize::MAX)
}
#[rustfmt::skip]
pub(crate) fn resampler_process(handle: u64, input: &[f32], out: &mut [f32]) -> usize {
    let (ip, il) = if input.is_empty() { (std::ptr::null(), 0) } else { (input.as_ptr(), input.len()) };
    let (op, ol) = if out.is_empty() { (std::ptr::null_mut(), 0) } else { (out.as_mut_ptr(), out.len()) };
    // SAFETY: Input and output are disjoint live slices for this synchronous
    // call, and Blood writes at most `out.len()` samples.
    let written = unsafe { onda_acl_resampler_process(handle, ip, il, op, ol) };
    usize::try_from(written).unwrap_or(0)
}
#[rustfmt::skip]
pub(crate) fn resampler_flush_count(handle: u64) -> usize {
    // SAFETY: Scalar arguments only; the handle is live for this call.
    usize::try_from(unsafe { onda_acl_resampler_flush_count(handle) }).unwrap_or(usize::MAX)
}
#[rustfmt::skip]
pub(crate) fn resampler_flush(handle: u64, out: &mut [f32]) -> usize {
    let (op, ol) = if out.is_empty() { (std::ptr::null_mut(), 0) } else { (out.as_mut_ptr(), out.len()) };
    // SAFETY: The output is an exclusively borrowed live slice for this call.
    usize::try_from(unsafe { onda_acl_resampler_flush(handle, op, ol) }).unwrap_or(0)
}
pub(crate) fn resampler_reset(handle: u64) {
    // SAFETY: The handle is live for this call; no pointers cross.
    unsafe { onda_acl_resampler_reset(handle) }
}
