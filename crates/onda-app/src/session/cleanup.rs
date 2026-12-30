//! The Post-Processing page inside the session actor: downloading and
//! managing Onda's local cleanup model and running the sample test (CLN-26,
//! CLN-27).

use onda_domain::cleanup::{
    CleanupOutcome, CleanupRequest, LocalModelStatus, TEST_SAMPLE, test_result_line, test_said_line,
};
use tokio::task::spawn_blocking;

use super::{Actor, Msg, Task, UiMsg, blocking_send};
use crate::pipeline::refine;
use crate::seams::{DownloadUpdateKind, SettingChange};
use crate::views::{
    CleanupTestResult, PostProcessingInputs, PostProcessingPage, post_processing_page,
};

/// Post-Processing page state.
pub(super) struct CleanupPageState {
    test: Option<Task>,
    test_generation: u64,
    test_result: Option<CleanupTestResult>,
    pub(super) test_error: Option<String>,
    // downloadable local GGUF cleanup model state
    local_status: LocalModelStatus,
    local_status_generation: u64,
    local_progress: Option<f64>,
    local_error: Option<String>,
    pub(super) local_confirm_delete: bool,
}

impl Default for CleanupPageState {
    fn default() -> Self {
        Self {
            test: None,
            test_generation: 0,
            test_result: None,
            test_error: None,
            local_status: LocalModelStatus::NotDownloaded,
            local_status_generation: 0,
            local_progress: None,
            local_error: None,
            local_confirm_delete: false,
        }
    }
}

impl Actor {
    /// The page appeared: check whether the local cleanup model is on disk.
    pub(super) fn post_processing_appeared(&mut self) {
        self.refresh_local_model(false);
    }

    fn refresh_local_model(&mut self, auto_download: bool) {
        self.ui.cleanup.local_status_generation += 1;
        let generation = self.ui.cleanup.local_status_generation;
        let cleanup = self.ports.cleanup.clone();
        tokio::spawn(blocking_send(self.messages.clone(), move || {
            Msg::Ui(UiMsg::LocalModelStatus {
                generation,
                status: cleanup.local_model_status(),
                auto_download,
            })
        }));
    }

    pub(super) fn local_model_status(
        &mut self,
        generation: u64,
        status: LocalModelStatus,
        auto_download: bool,
    ) {
        if generation != self.ui.cleanup.local_status_generation {
            return;
        }
        self.ui.cleanup.local_status = status;
        if status != LocalModelStatus::Downloading {
            self.ui.cleanup.local_progress = None;
        }
        if auto_download
            && self.settings.cleanup_enabled
            && status == LocalModelStatus::NotDownloaded
        {
            self.download_local_model();
        }
    }

    pub(super) fn download_local_model(&mut self) {
        let page = &mut self.ui.cleanup;
        page.local_status = LocalModelStatus::Downloading;
        page.local_progress = Some(0.0);
        page.local_error = None;
        page.local_confirm_delete = false;
        self.ports.cleanup.start_local_model_download();
    }

    pub(super) fn cancel_local_download(&mut self) {
        self.ports.cleanup.cancel_local_model_download();
        self.apply_setting(SettingChange::CleanupEnabled(false));
        self.cancel_cleanup_test();
        let page = &mut self.ui.cleanup;
        page.local_status = LocalModelStatus::NotDownloaded;
        page.local_progress = None;
        page.local_error = None;
        page.local_confirm_delete = false;
        page.test_error = None;
    }

    pub(super) fn request_delete_local_model(&mut self) {
        if self.ui.cleanup.local_status == LocalModelStatus::Ready {
            self.ui.cleanup.local_confirm_delete = true;
            self.ui.cleanup.local_error = None;
        }
    }

    pub(super) fn cancel_delete_local_model(&mut self) {
        self.ui.cleanup.local_confirm_delete = false;
    }

    pub(super) fn confirm_delete_local_model(&mut self) {
        self.ui.cleanup.local_confirm_delete = false;
        let cleanup = self.ports.cleanup.clone();
        tokio::spawn(blocking_send(self.messages.clone(), move || {
            Msg::Ui(UiMsg::LocalModelDeleted(cleanup.delete_local_model()))
        }));
    }

    pub(super) fn local_model_deleted(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) => {
                self.ui.cleanup.local_status = LocalModelStatus::NotDownloaded;
                self.ui.cleanup.local_progress = None;
                self.ui.cleanup.local_error = None;
                self.ui.cleanup.test_result = None;
                self.ui.cleanup.test_error = None;
                self.cancel_cleanup_test();
                self.apply_setting(SettingChange::CleanupEnabled(false));
            }
            Err(error) => {
                tracing::warn!(%error, "could not delete local cleanup model");
                self.ui.cleanup.local_error = Some(error);
            }
        }
        self.refresh_local_model(false);
    }

    pub(super) fn local_download_event(&mut self, kind: DownloadUpdateKind) {
        let page = &mut self.ui.cleanup;
        match kind {
            DownloadUpdateKind::Started => {
                page.local_status = LocalModelStatus::Downloading;
                page.local_progress = Some(0.0);
                page.local_error = None;
                page.local_confirm_delete = false;
            }
            DownloadUpdateKind::Progress(fraction) => {
                page.local_status = LocalModelStatus::Downloading;
                page.local_progress = Some(fraction);
            }
            DownloadUpdateKind::Finished => {
                page.local_status = LocalModelStatus::Ready;
                page.local_progress = None;
                page.local_error = None;
            }
            DownloadUpdateKind::Cancelled => {
                page.local_status = LocalModelStatus::NotDownloaded;
                page.local_progress = None;
                page.local_error = None;
            }
            DownloadUpdateKind::Failed { error } => {
                page.local_status = LocalModelStatus::NotDownloaded;
                page.local_progress = None;
                page.local_error = Some(if error.is_empty() {
                    "Couldn't download the local model.".to_owned()
                } else {
                    error
                });
            }
        }
    }

    /// The "Post-process transcripts" toggle (CLN-26). Turning it on
    /// automatically downloads the local cleanup model if it isn't on disk
    /// yet. Turning it off cancels any in-flight download or sample test and
    /// hides the details.
    pub(super) fn set_cleanup_enabled(&mut self, on: bool) {
        self.apply_setting(SettingChange::CleanupEnabled(on));
        if on {
            self.ui.cleanup.local_error = None;
            self.refresh_local_model(true);
        } else {
            if self.ui.cleanup.local_status == LocalModelStatus::Downloading {
                self.ports.cleanup.cancel_local_model_download();
                self.ui.cleanup.local_status = LocalModelStatus::NotDownloaded;
                self.ui.cleanup.local_progress = None;
            }
            self.cancel_cleanup_test();
            self.ui.cleanup.local_confirm_delete = false;
            self.ui.cleanup.local_error = None;
            self.ui.cleanup.test_error = None;
        }
    }

    /// "Test with Sample Text" (CLN-27).
    pub(super) fn test_cleanup(&mut self) {
        if self.ui.cleanup.test.is_some() {
            return;
        }
        let page = &mut self.ui.cleanup;
        page.test_result = None;
        page.test_error = None;
        page.test_generation += 1;
        let generation = page.test_generation;
        let transport = self.ports.cleanup.clone();
        let settings = self.ports.settings.clone();
        let task = self.spawn(async move {
            let check_transport = transport.clone();
            let status = spawn_blocking(move || check_transport.local_model_status())
                .await
                .unwrap_or(LocalModelStatus::NotDownloaded);
            let result = match status {
                LocalModelStatus::Ready => {
                    let request = CleanupRequest {
                        transcript: TEST_SAMPLE.to_owned(),
                        app_name: None,
                    };
                    match refine(transport, settings.as_ref(), request, TEST_SAMPLE).await {
                        CleanupOutcome::Cleaned { text } => Ok(text),
                        CleanupOutcome::FellBack { error, .. } => Err(error),
                        CleanupOutcome::NotRun => Err(
                            "Post-processing settings changed. Check them before testing again."
                                .to_owned(),
                        ),
                    }
                }
                LocalModelStatus::Downloading => {
                    Err("The local model is still downloading.".to_owned())
                }
                LocalModelStatus::NotDownloaded => {
                    Err("Download the local model to test.".to_owned())
                }
            };
            Msg::Ui(UiMsg::TestFinished { generation, result })
        });
        self.ui.cleanup.test = Some(task);
    }

    pub(super) fn test_finished(&mut self, generation: u64, result: Result<String, String>) {
        let page = &mut self.ui.cleanup;
        if generation != page.test_generation {
            return;
        }
        page.test = None;
        match result {
            Ok(output) => {
                page.test_result = Some(CleanupTestResult {
                    said: test_said_line(),
                    result: test_result_line(&output),
                });
            }
            Err(error) => page.test_error = Some(error),
        }
    }

    // leaving the page cancels a running test silently (CLN-27)
    pub(super) fn cancel_cleanup_test(&mut self) {
        let page = &mut self.ui.cleanup;
        if page.test.take().is_some() {
            page.test_generation += 1;
        }
    }

    pub(super) fn post_processing_view(&self) -> PostProcessingPage {
        let page = &self.ui.cleanup;
        post_processing_page(PostProcessingInputs {
            enabled: self.settings.cleanup_enabled,
            test_running: page.test.is_some(),
            test_result: page.test_result.as_ref(),
            test_error: page.test_error.as_deref(),
            local_status: page.local_status,
            local_progress: page.local_progress,
            local_error: page.local_error.as_deref(),
            local_confirm_delete: page.local_confirm_delete,
            platform: self.ports.platform,
        })
    }
}
