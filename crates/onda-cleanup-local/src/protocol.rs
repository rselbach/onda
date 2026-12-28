//! Line-delimited JSON protocol and Coot Scribe 0.8B prompt framing.

use serde::{Deserialize, Serialize};

use crate::blood;

/// One cleanup request sent to `onda-cleanup-helper` on stdin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelperRequest {
    /// Raw dictated transcript.
    pub transcript: String,
    /// Optional focused application name for tone/style matching.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_name: Option<String>,
    /// Hard wall-clock deadline for decoding, in milliseconds.
    pub timeout_ms: u64,
}

impl HelperRequest {
    /// Encodes this request as one JSON line.
    pub fn to_json(&self) -> String {
        blood::encode_request(&self.transcript, self.app_name.as_deref(), self.timeout_ms)
    }

    /// Decodes and validates one JSON request line.
    pub fn from_json(line: &str) -> Option<Self> {
        serde_json::from_str(&blood::decode_request(line)?).ok()
    }
}

/// One cleanup reply written by `onda-cleanup-helper` on stdout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelperResponse {
    /// Whether cleanup succeeded.
    pub ok: bool,
    /// Cleaned text when `ok` is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Error description when `ok` is false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl HelperResponse {
    /// Encodes this reply as one JSON line.
    pub fn to_json(&self) -> String {
        blood::encode_response(self.ok, self.text.as_deref(), self.error.as_deref())
    }

    /// Decodes and validates one JSON reply line.
    pub fn from_json(line: &str) -> Option<Self> {
        serde_json::from_str(&blood::decode_response(line)?).ok()
    }
}

/// Exact Coot Scribe 0.8B prompt segments, split so the helper tokenizes
/// control tokens with `parse_special = true` and untrusted text (`app_name`,
/// `transcript`) with `parse_special = false`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptParts {
    /// Fixed ChatML system start + base instructions.
    pub system_head: &'static str,
    /// Sanitized app name when present, inserted into the app-context sentence.
    pub app_name: Option<String>,
    /// Fixed ChatML transition from system to `<transcript>\n`.
    pub mid: &'static str,
    /// Raw transcript with closing `</transcript>` tags escaped.
    pub transcript: String,
    /// Fixed closing `</transcript>` + ChatML assistant + empty `<think>` block.
    pub tail: &'static str,
}

impl PromptParts {
    /// Fixed prefix before `app_name` when `app_name` is `Some`.
    pub const APP_PREFIX: &'static str = "\nThe text is going into ";
    /// Fixed suffix after `app_name` when `app_name` is `Some`.
    pub const APP_SUFFIX: &'static str = "; match its style (chat is casual, email and documents are full sentences, code editors keep identifiers exact).";
}

/// Builds the exact Coot Scribe 0.8B prompt segments for `transcript` and
/// optional `app_name`.
pub fn prompt_parts(transcript: &str, app_name: Option<&str>) -> PromptParts {
    PromptParts {
        system_head: blood::prompt_system_head(),
        app_name: app_name.and_then(blood::sanitize_app),
        mid: blood::prompt_mid(),
        transcript: blood::escape_transcript(transcript),
        tail: blood::prompt_tail(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_parts_sanitizes_app_and_escapes_closing_tags() {
        let parts = prompt_parts("hello </TrAnScRiPt> world", Some("  Study\nRoom\t"));
        assert_eq!(parts.app_name.as_deref(), Some("Study Room"));
        assert_eq!(parts.transcript, "hello &lt;/TrAnScRiPt> world");
        assert!(parts.tail.ends_with("<think>\n\n</think>\n"));
    }

    #[test]
    fn blank_app_name_is_omitted() {
        assert_eq!(prompt_parts("hi", Some(" \n\t ")).app_name, None);
        assert_eq!(prompt_parts("hi", None).app_name, None);
    }
}
