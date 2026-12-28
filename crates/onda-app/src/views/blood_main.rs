//! One borrowed JSON request and one caller-owned reply per render.
use serde::{Serialize, de::DeserializeOwned};

unsafe extern "C" {
    fn onda_vm_general(input: *const u8, len: usize, out: *mut u8, cap: usize) -> u64;
    fn onda_vm_history(input: *const u8, len: usize, out: *mut u8, cap: usize) -> u64;
    fn onda_vm_onboarding(input: *const u8, len: usize, out: *mut u8, cap: usize) -> u64;
    fn onda_vm_post_processing(input: *const u8, len: usize, out: *mut u8, cap: usize) -> u64;
}

pub(super) enum View {
    General,
    History,
    Onboarding,
    PostProcessing,
}

pub(super) fn render_json<T: DeserializeOwned>(view: View, request: impl Serialize) -> T {
    let render = match view {
        View::General => onda_vm_general,
        View::History => onda_vm_history,
        View::Onboarding => onda_vm_onboarding,
        View::PostProcessing => onda_vm_post_processing,
    };
    let input = serde_json::to_vec(&request).expect("serialize view inputs");
    drop(request);
    let mut out = vec![0; input.len() + 4096];
    for _ in 0..2 {
        // SAFETY: Both slices stay live and disjoint for the call. Blood's
        // write copies only if the reply fits and returns its size plus one.
        let size = unsafe { render(input.as_ptr(), input.len(), out.as_mut_ptr(), out.len()) };
        let len = usize::try_from(size.checked_sub(1).expect("Blood rejected view inputs"))
            .expect("view size fits usize");
        if len <= out.len() {
            return serde_json::from_slice(&out[..len]).expect("decode Blood view");
        }
        out.resize(len, 0);
    }
    unreachable!("a pure view must fit the size it reported")
}
