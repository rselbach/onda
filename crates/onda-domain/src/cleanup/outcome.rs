//! Local cleanup types, decision flow, and user-facing copy.

use std::fmt;

use super::guardrails::check_guardrails;
use crate::types::OutputMode;

/// Display name of Onda's built-in local cleanup model.
pub const LOCAL_MODEL_NAME: &str = "Onda Cleanup 68M";

/// Availability of the downloadable local cleanup model on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LocalModelStatus {
    /// The model file has not been downloaded yet.
    NotDownloaded,
    /// The model is currently downloading.
    Downloading,
    /// The model file is present and valid on disk.
    Ready,
}

/// One local cleanup request carrying the raw transcript and optional active app name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupRequest {
    /// Raw dictated transcript.
    pub transcript: String,
    /// Optional focused application name for context-aware formatting.
    pub app_name: Option<String>,
}

/// Why a local cleanup call did not produce a cleaned transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CleanupError {
    /// The helper subprocess timed out, failed to spawn, or returned an error.
    Transport(String),
    /// The helper reply could not be decoded.
    Malformed,
}

impl CleanupError {
    /// User-facing description of the failure for notices and history.
    pub fn describe(&self) -> String {
        match self {
            Self::Transport(detail) => format!("Local cleanup failed: {detail}"),
            Self::Malformed => "Local cleanup returned an unreadable reply.".to_owned(),
        }
    }
}

impl fmt::Display for CleanupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.describe())
    }
}

impl std::error::Error for CleanupError {}

/// History error recorded when the local model is not downloaded or ready.
pub fn unavailable_error() -> String {
    "Local Model unavailable".to_owned()
}

/// The outcome when the local cleanup model cannot run: raw transcript, no notice.
pub fn unavailable() -> CleanupOutcome {
    CleanupOutcome::FellBack {
        error: unavailable_error(),
        notice: None,
    }
}

/// What cleanup did to a transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CleanupOutcome {
    /// Cleanup is off or the transcript was blank: deliver the raw
    /// transcript, record nothing about cleanup (CLN-1).
    NotRun,
    /// Use the cleaned text. It may be empty: the user said "scratch that",
    /// so nothing is delivered and no warning shows (CLN-12).
    Cleaned {
        /// Trimmed cleaned text.
        text: String,
    },
    /// Deliver the raw transcript and record `error` in history (CLN-15).
    FellBack {
        /// History error description.
        error: String,
        /// Notice to show, if any. An unavailable model shows none.
        notice: Option<CleanupNotice>,
    },
}

impl CleanupOutcome {
    /// The text to store as the transcript and deliver (before replacements).
    pub fn text<'a>(&'a self, raw: &'a str) -> &'a str {
        match self {
            Self::Cleaned { text } => text,
            Self::NotRun | Self::FellBack { .. } => raw,
        }
    }

    /// Whether history marks the entry as cleaned and keeps the raw
    /// transcript (CLN-15).
    pub fn was_cleaned(&self) -> bool {
        matches!(self, Self::Cleaned { .. })
    }

    /// The history error description, when cleanup fell back (CLN-15).
    pub fn error(&self) -> Option<&str> {
        match self {
            Self::FellBack { error, .. } => Some(error),
            Self::NotRun | Self::Cleaned { .. } => None,
        }
    }

    /// The notice to show, if any.
    pub fn notice(&self) -> Option<&CleanupNotice> {
        match self {
            Self::FellBack { notice, .. } => notice.as_ref(),
            Self::NotRun | Self::Cleaned { .. } => None,
        }
    }
}

/// A user-visible notice about a cleanup fallback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CleanupNotice {
    /// The local cleanup call failed (CLN-13). Feedback notice, rate limited
    /// to one per 1.5 s.
    CouldNotRefine {
        /// The [`CleanupError`] message.
        error: String,
    },
    /// The guardrails rejected the cleaned output (CLN-14). Overlay notice
    /// only, never a click-to-dismiss dialog.
    UsedRawTranscript,
}

impl CleanupNotice {
    /// Notice title.
    pub fn title(&self) -> &'static str {
        match self {
            Self::CouldNotRefine { .. } => "Couldn't Refine Transcript",
            Self::UsedRawTranscript => "Used Raw Transcript",
        }
    }

    /// Notice message; CLN-13 names where the raw transcript went.
    pub fn message(&self, mode: OutputMode) -> String {
        match self {
            Self::CouldNotRefine { error } => {
                let destination = match mode {
                    OutputMode::Type => "Typed the raw transcript instead.",
                    OutputMode::Clipboard => "Copied the raw transcript to the clipboard instead.",
                };
                if error.starts_with("Local cleanup ") {
                    format!("{}. {destination}", error.trim_end_matches('.'))
                } else {
                    format!("Local cleanup failed ({error}). {destination}")
                }
            }
            Self::UsedRawTranscript => "Post-processing looked wrong.".to_owned(),
        }
    }
}

/// Decides whether cleanup runs on `raw` (CLN-1).
pub fn should_run(enabled: bool, raw: &str) -> bool {
    crate::blood::onda_cleanup_start(enabled, raw.trim().is_empty())
}

/// Evaluates the local cleanup result against guardrails (CLN-12..CLN-15).
///
/// Local decoding is deterministic, so a guardrail violation falls back
/// directly to the raw transcript without retrying.
pub fn finish(raw: &str, result: Result<String, CleanupError>) -> CleanupOutcome {
    let cleaned = match result {
        Ok(cleaned) => cleaned.trim().to_owned(),
        Err(error) => {
            let error = error.describe();
            return CleanupOutcome::FellBack {
                notice: Some(CleanupNotice::CouldNotRefine {
                    error: error.clone(),
                }),
                error,
            };
        }
    };
    match check_guardrails(raw, &cleaned) {
        Ok(()) => CleanupOutcome::Cleaned { text: cleaned },
        Err(reason) => CleanupOutcome::FellBack {
            error: reason.to_string(),
            notice: Some(CleanupNotice::UsedRawTranscript),
        },
    }
}

/// Sample the "Test with Sample Text" button sends with no app name (CLN-27).
pub const TEST_SAMPLE: &str = "um so tell troy and abed that the study group meets at three no wait four in the library thanks";

/// Alert title when the cleanup test fails; the message is the error (CLN-27).
pub const TEST_FAILED_TITLE: &str = "Test Failed";

/// First line of a finished test: `Said: <sample>` (CLN-27).
pub fn test_said_line() -> String {
    format!("Said: {TEST_SAMPLE}")
}

/// Second line of a finished test: `Result: <output>`, or a note that the
/// model removed everything (CLN-27).
pub fn test_result_line(output: &str) -> String {
    let output = output.trim();
    if output.is_empty() {
        return "Result: (nothing — the model removed it all)".to_owned();
    }
    format!("Result: {output}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const GREENDALE: &str = "Troy and Abed are studying at Greendale Community College for their Spanish exam with Señor Chang and they hope to pass the class this semester.";
    const SHRINKAGE_MESSAGE: &str = "Post-processing output looked too different from the transcript, so Onda used the raw transcript.";
    const MARKDOWN_MESSAGE: &str =
        "Post-processing produced unexpected Markdown formatting, so Onda used the raw transcript.";

    fn fell_back(error: &str, notice: Option<CleanupNotice>) -> CleanupOutcome {
        CleanupOutcome::FellBack {
            error: error.to_owned(),
            notice,
        }
    }

    fn cleaned(text: &str) -> CleanupOutcome {
        CleanupOutcome::Cleaned {
            text: text.to_owned(),
        }
    }

    #[test]
    fn should_run_skips_disabled_and_blank() {
        assert!(!should_run(false, "um hello"));
        assert!(!should_run(true, "   "));
        assert!(should_run(true, " um hello "));
    }

    #[test]
    fn finish_applies_guardrails_and_maps_errors() {
        struct Case {
            name: &'static str,
            raw: &'static str,
            result: Result<&'static str, CleanupError>,
            want: CleanupOutcome,
        }
        let cases = [
            Case {
                name: "passing output is used",
                raw: " um hello ",
                result: Ok("Hello."),
                want: cleaned("Hello."),
            },
            Case {
                name: "output is trimmed",
                raw: " um hello ",
                result: Ok("  Hello.\n"),
                want: cleaned("Hello."),
            },
            Case {
                name: "CLN-12 empty output on short transcript is a valid cancel",
                raw: "troy and abed",
                result: Ok("   "),
                want: cleaned(""),
            },
            Case {
                name: "CLN-12 empty output after a correction phrase is a valid cancel",
                raw: "tell Troy and Abed that the study group meets at three scratch that",
                result: Ok(""),
                want: cleaned(""),
            },
            Case {
                name: "empty output of a long transcript with no correction falls back",
                raw: GREENDALE,
                result: Ok(""),
                want: fell_back(SHRINKAGE_MESSAGE, Some(CleanupNotice::UsedRawTranscript)),
            },
            Case {
                name: "CLN-13 helper error shows CouldNotRefine notice",
                raw: "cool cool cool",
                result: Err(CleanupError::Transport("Greendale is offline".to_owned())),
                want: fell_back(
                    "Local cleanup failed: Greendale is offline",
                    Some(CleanupNotice::CouldNotRefine {
                        error: "Local cleanup failed: Greendale is offline".to_owned(),
                    }),
                ),
            },
            Case {
                name: "CLN-14 shrinkage falls back directly",
                raw: GREENDALE,
                result: Ok("Studying at Greendale."),
                want: fell_back(SHRINKAGE_MESSAGE, Some(CleanupNotice::UsedRawTranscript)),
            },
            Case {
                name: "CLN-14 rogue markdown falls back directly",
                raw: "the trojan horse is a great plan",
                result: Ok("# The Trojan Horse Is A Great Plan"),
                want: fell_back(MARKDOWN_MESSAGE, Some(CleanupNotice::UsedRawTranscript)),
            },
            Case {
                name: "CLN-18 dictated header keeps markdown",
                raw: "header shopping list",
                result: Ok("# Shopping List"),
                want: cleaned("# Shopping List"),
            },
        ];
        for tc in cases {
            assert_eq!(
                finish(tc.raw, tc.result.map(str::to_owned)),
                tc.want,
                "{}",
                tc.name
            );
        }
    }

    #[test]
    fn outcome_history_fields_cln_15() {
        let raw = " um hello ";
        assert_eq!(CleanupOutcome::NotRun.text(raw), raw);
        assert!(!CleanupOutcome::NotRun.was_cleaned());
        assert_eq!(CleanupOutcome::NotRun.error(), None);

        let ok = cleaned("Hello.");
        assert_eq!(ok.text(raw), "Hello.");
        assert!(ok.was_cleaned());
        assert_eq!(ok.error(), None);

        let unavail = unavailable();
        assert_eq!(unavail.text(raw), raw);
        assert!(!unavail.was_cleaned());
        assert_eq!(unavail.error(), Some("Local Model unavailable"));
        assert_eq!(unavail.notice(), None);
    }

    #[test]
    fn notice_copy_cln_13_cln_14() {
        let offline = CleanupNotice::CouldNotRefine {
            error: "Local cleanup failed: Greendale is offline".to_owned(),
        };
        assert_eq!(offline.title(), "Couldn't Refine Transcript");
        assert_eq!(
            offline.message(OutputMode::Type),
            "Local cleanup failed: Greendale is offline. Typed the raw transcript instead."
        );
        assert_eq!(
            offline.message(OutputMode::Clipboard),
            "Local cleanup failed: Greendale is offline. Copied the raw transcript to the clipboard instead."
        );
        assert_eq!(
            CleanupNotice::UsedRawTranscript.title(),
            "Used Raw Transcript"
        );
        assert_eq!(
            CleanupNotice::UsedRawTranscript.message(OutputMode::Clipboard),
            "Post-processing looked wrong."
        );
    }

    #[test]
    fn test_button_copy_cln_27() {
        assert_eq!(test_result_line("  Thanks!\n"), "Result: Thanks!");
        assert_eq!(
            test_result_line(" "),
            "Result: (nothing — the model removed it all)"
        );
        assert_eq!(
            test_said_line(),
            "Said: um so tell troy and abed that the study group meets at three no wait four in the library thanks"
        );
    }
}
