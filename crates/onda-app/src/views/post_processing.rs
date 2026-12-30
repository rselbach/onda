//! The Post-Processing page (CLN-26, CLN-27).

use onda_domain::cleanup::{LOCAL_MODEL_NAME, LocalModelStatus};
use onda_domain::platform::Platform;
use serde_json::json;

use super::blood_main::{View, render_json};
use super::{AlertView, ButtonView, ToggleView};

/// Status and controls for Onda's downloadable local cleanup model.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LocalModelView {
    /// Display name, e.g. "Onda Cleanup 68M".
    pub name: String,
    /// Size and language summary, e.g. "English only · ~41 MB".
    pub detail: String,
    /// `"not_downloaded"`, `"downloading"`, or `"ready"`.
    pub status: String,
    /// Whole percentage (`0..=100`) while downloading.
    pub progress_percent: Option<u8>,
    /// Inline error from the last download or delete failure.
    pub error: Option<String>,
    /// Whether the delete confirmation controls are visible.
    pub confirming_delete: bool,
}

/// A finished test (CLN-27), selectable.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CleanupTestResult {
    /// "Said: <sample>".
    pub said: String,
    /// "Result: <output>".
    pub result: String,
}

/// What shows while post-processing is on (CLN-26).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PostProcessingDetails {
    /// Download status and action controls for Onda's local cleanup model.
    pub local_model: LocalModelView,
    /// The local privacy caption.
    pub caption: String,
    /// "Test with Sample Text"; disabled while a test runs or while the
    /// local model is not downloaded.
    pub test_button: ButtonView,
    /// Show a small spinner next to the button.
    pub test_running: bool,
    /// The last finished test.
    pub test_result: Option<CleanupTestResult>,
    /// "Test Failed" alert; dismiss with `dismiss_cleanup_test_error`.
    pub test_error: Option<AlertView>,
}

/// The Post-Processing page view model.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PostProcessingPage {
    /// "Post-process transcripts".
    pub enabled: ToggleView,
    /// Shown only while the toggle is on.
    pub details: Option<PostProcessingDetails>,
}

/// What the page is built from.
#[derive(Debug, Clone, Copy)]
pub struct PostProcessingInputs<'a> {
    /// `postProcessingEnabled`.
    pub enabled: bool,
    /// A test is running.
    pub test_running: bool,
    /// The last finished test.
    pub test_result: Option<&'a CleanupTestResult>,
    /// The last test error message.
    pub test_error: Option<&'a str>,
    /// Availability of the downloadable local cleanup model.
    pub local_status: LocalModelStatus,
    /// Download progress in `[0, 1]` while the local model is downloading.
    pub local_progress: Option<f64>,
    /// Inline error from the last local model download or delete failure.
    pub local_error: Option<&'a str>,
    /// Whether the user is confirming deletion of the local model.
    pub local_confirm_delete: bool,
    /// The system Onda runs on, for the copy that names it.
    pub platform: Platform,
}

/// Builds the page.
pub fn post_processing_page(i: PostProcessingInputs<'_>) -> PostProcessingPage {
    render_json(
        View::PostProcessing,
        json!({
            "enabled": i.enabled,
            "computer": i.platform.computer_term,
            "local_name": LOCAL_MODEL_NAME,
            "local_status": match i.local_status {
                LocalModelStatus::NotDownloaded => "not_downloaded",
                LocalModelStatus::Downloading => "downloading",
                LocalModelStatus::Ready => "ready",
            },
            "progress": i.local_progress.map(|p| p.clamp(0.0, 1.0)),
            "local_error": i.local_error,
            "confirm": i.local_confirm_delete,
            "running": i.test_running,
            "result": i.test_result,
            "error": i.test_error,
        }),
    )
}

#[cfg(test)]
mod tests {
    use onda_domain::privacy_naming::PrivacyNaming;

    use super::*;

    fn macos() -> Platform {
        Platform::macos(PrivacyNaming::Accessibility)
    }

    fn inputs() -> PostProcessingInputs<'static> {
        PostProcessingInputs {
            enabled: true,
            test_running: false,
            test_result: None,
            test_error: None,
            local_status: LocalModelStatus::NotDownloaded,
            local_progress: None,
            local_error: None,
            local_confirm_delete: false,
            platform: macos(),
        }
    }

    #[test]
    fn cln_26_hides_details_when_off_and_shows_local_model_when_on() {
        let off = post_processing_page(PostProcessingInputs {
            enabled: false,
            ..inputs()
        });
        assert_eq!(off.enabled.label, "Post-process transcripts");
        assert!(!off.enabled.on);
        assert!(off.details.is_none(), "nothing else shows while off");

        let details = post_processing_page(inputs())
            .details
            .expect("details when on");
        assert_eq!(details.local_model.name, LOCAL_MODEL_NAME);
        assert_eq!(details.local_model.detail, "English only · ~41 MB");
        assert_eq!(details.local_model.status, "not_downloaded");
        assert_eq!(details.test_button.title, "Test with Sample Text");
        assert!(!details.test_button.enabled, "disabled until downloaded");
    }

    #[test]
    fn cln_26_caption_names_the_platforms_computer() {
        let mac = post_processing_page(inputs()).details.expect("mac details");
        assert_eq!(
            mac.caption,
            "Post-processing runs locally on this Mac with Onda Cleanup 68M (English only); \
             your transcript never leaves it. Falls back to the raw transcript if the model \
             isn't downloaded or fails."
        );

        let linux = post_processing_page(PostProcessingInputs {
            platform: Platform::linux(),
            ..inputs()
        })
        .details
        .expect("linux details");
        assert_eq!(
            linux.caption,
            "Post-processing runs locally on this computer with Onda Cleanup 68M (English only); \
             your transcript never leaves it. Falls back to the raw transcript if the model \
             isn't downloaded or fails."
        );
    }

    #[test]
    fn local_model_states_gate_the_test_button_and_format_progress() {
        let downloading = post_processing_page(PostProcessingInputs {
            local_status: LocalModelStatus::Downloading,
            local_progress: Some(0.426),
            ..inputs()
        })
        .details
        .expect("downloading");
        assert_eq!(downloading.local_model.status, "downloading");
        assert_eq!(downloading.local_model.progress_percent, Some(43));
        assert!(!downloading.test_button.enabled);

        let ready = post_processing_page(PostProcessingInputs {
            local_status: LocalModelStatus::Ready,
            local_confirm_delete: true,
            ..inputs()
        })
        .details
        .expect("ready");
        assert_eq!(ready.local_model.status, "ready");
        assert!(ready.local_model.confirming_delete);
        assert!(ready.test_button.enabled);

        let running = post_processing_page(PostProcessingInputs {
            local_status: LocalModelStatus::Ready,
            test_running: true,
            test_error: Some("Timed out."),
            ..inputs()
        })
        .details
        .expect("running");
        assert!(!running.test_button.enabled);
        assert!(running.test_running);
        assert_eq!(
            running.test_error,
            Some(AlertView {
                title: "Test Failed".to_owned(),
                message: "Timed out.".to_owned(),
            })
        );
    }
}
