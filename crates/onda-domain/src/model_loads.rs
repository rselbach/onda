//! Which model loads are running, and which download one waits on (ASR-1,
//! ASR-2, ASR-9, DL-11).

use crate::{blood, models::ModelId};

/// Host-owned state shared with Blood's load controller.
#[repr(C)]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelLoads {
    running: u64,
    waiting: u8,
    announced: bool,
}

impl ModelLoads {
    /// No load running.
    pub fn new() -> Self {
        Self::default()
    }
    /// A load runs, or waits for a download.
    pub fn in_flight(&self) -> bool {
        self.running != 0 || self.waiting != 0
    }
    /// Loading should be shown before the first service report.
    pub fn announced(&self) -> bool {
        self.announced
    }
    /// Show a load before its service starts.
    pub fn announce(&mut self) {
        blood::onda_load_announce(self)
    }
    /// Track a new load, replacing any wait.
    pub fn started(&mut self) {
        blood::onda_load_start(self)
    }
    /// Retire one of the potentially overlapping loads.
    pub fn finished(&mut self) {
        blood::onda_load_finish(self)
    }
    /// The service now supplies its own status.
    pub fn reported(&mut self) {
        self.announced = false
    }
    /// The download that blocks loading, if any.
    pub fn waiting_for(&self) -> Option<ModelId> {
        ModelId::from_handle(self.waiting)
    }
    /// Cancel any download wait.
    pub fn clear_wait(&mut self) {
        blood::onda_load_resume(self, 0);
    }
    /// Defer loading until model files are available.
    pub fn wait_for_download(&mut self, model: ModelId) {
        blood::onda_load_wait(self, model.handle())
    }
    /// Consume only the matching wait.
    pub fn download_ended(&mut self, model: ModelId) -> bool {
        blood::onda_load_resume(self, model.handle())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> ModelId {
        ModelId::ParakeetTdtV2
    }

    #[test]
    fn announcement_lasts_until_the_last_load_finishes() {
        let mut loads = ModelLoads::new();
        loads.announce();
        loads.started();
        loads.started();
        loads.finished();
        assert!(loads.announced(), "one load still running");
        loads.finished();
        assert!(!loads.announced());
        assert!(!loads.in_flight());
    }

    #[test]
    fn a_report_ends_the_announcement_but_not_the_load() {
        let mut loads = ModelLoads::new();
        loads.announce();
        loads.started();
        loads.reported();
        assert!(!loads.announced());
        assert!(loads.in_flight());
    }

    #[test]
    fn waiting_on_a_download_counts_as_in_flight_without_a_load() {
        let mut loads = ModelLoads::new();
        loads.announce();
        loads.wait_for_download(model());
        assert!(loads.in_flight());
        assert!(
            !loads.announced(),
            "the download, not the announcement, shows progress"
        );
        assert!(!loads.download_ended(ModelId::ParakeetUltra));
        assert!(loads.download_ended(model()));
        assert!(!loads.in_flight());
    }

    #[test]
    fn finishing_loads_never_underflow() {
        let mut loads = ModelLoads::new();
        loads.finished();
        assert_eq!(loads, ModelLoads::new());
    }

    #[test]
    fn starting_a_load_clears_a_download_wait() {
        let mut loads = ModelLoads::new();
        loads.wait_for_download(model());
        loads.started();
        assert!(!loads.download_ended(model()));
        loads.finished();
        assert!(!loads.in_flight());
        assert!(!loads.announced());
    }

    #[test]
    fn announcing_clears_a_download_wait() {
        let mut loads = ModelLoads::new();
        loads.wait_for_download(model());
        loads.announce();
        assert!(loads.announced());
        assert!(!loads.download_ended(model()));
        loads.started();
        assert!(loads.announced());
        assert!(loads.in_flight());
    }
}
