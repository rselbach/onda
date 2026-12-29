//! Scalar and borrowed-record exports linked by onda-domain. The actor
//! owns every record. No native handle or task crosses this boundary.
//! Check the layouts with Blood's --emit-header when changing an export.
use super::{
    history::Reads,
    windows::{PageEffects, Pages},
};

unsafe extern "C" {
    pub(super) safe fn onda_control(
        phase: u8,
        event: u8,
        restarting: bool,
        ready: bool,
        failed_audio: bool,
        retrying: bool,
    ) -> u8;
    pub(super) safe fn onda_checked(
        retry: bool,
        microphone: bool,
        aborted: bool,
        typing: bool,
        trusted: bool,
    ) -> u8;
    pub(super) safe fn onda_completion(
        phase: u8,
        current: u64,
        received: u64,
        expected: u8,
    ) -> bool;
    pub(super) safe fn onda_should_clean(start: bool, now: bool, same: bool, blank: bool) -> bool;
    pub(super) safe fn onda_after_save(empty: bool, cleaned: bool) -> u8;
    pub(super) safe fn onda_history_changed(reads: &mut Reads);
    pub(super) safe fn onda_history_read(reads: &mut Reads, recent: bool) -> u64;
    pub(super) safe fn onda_history_recent(reads: &mut Reads, generation: u64, read: u64) -> bool;
    pub(super) safe fn onda_history_loaded(
        reads: &mut Reads,
        generation: u64,
        read: u64,
        pruned: bool,
        success: bool,
    ) -> bool;
    pub(super) safe fn onda_change_retention(current: bool, enabled: bool, same: bool) -> bool;
    pub(super) safe fn onda_page_enter(pages: &mut Pages, key: u8, effects: &mut PageEffects);
    pub(super) safe fn onda_page_leave(pages: &mut Pages, key: u8) -> u8;
    pub(super) safe fn onda_presence(main: bool, setup: bool, notice: bool) -> bool;
    pub(super) safe fn onda_window_action(
        main_open: bool,
        setup_open: bool,
        first_run_pending: bool,
        toggle: bool,
    ) -> u8;
}
