//! Line-delimited JSON protocol and local cleanup prompt framing.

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

/// Factored per-word edit tags predicted by the local ModernBERT tagger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WordTagRow {
    /// Operation class (`0 = KEEP`, `1 = DELETE`, `2..=39 = closed replacement`).
    pub op: u8,
    /// BIO Inverse Text Normalization span tag (`0 = O`, `1..=12 = B/I` for 6 kinds).
    pub itn: u8,
    /// Case transform (`0 = AS_IS`, `1 = CAP`, `2 = LOWER`, `3 = LOWER_CAP`, `4 = UPPER`).
    pub case_id: u8,
    /// Separator before this word (`0 = SPACE`, `1 = NONE`, `2 = HYPHEN`).
    pub space_before: u8,
    /// Line break before this word (`0 = NONE`, `1 = NL`, `2 = NL2`).
    pub break_before: u8,
    /// Line prefix (`0 = NONE`, `1 = HEADER`, `2 = BULLET`).
    pub line_prefix: u8,
    /// Inline Markdown BIO style (`0 = O`, `1..=4 = B/I BOLD/ITALIC`).
    pub md_style: u8,
    /// Trailing punctuation (`0 = NONE`, `1..=6 = . , ? ! : ;`).
    pub punct_after: u8,
}

/// Sanitizes an optional focused application name for model input framing.
pub fn sanitize_app_name(raw: &str) -> Option<String> {
    blood::sanitize_app(raw)
}

/// Renders cleaned text from raw whitespace-split words and predicted edit tags
/// using Onda's cross-platform Blood ITN and formatting engine.
pub fn render_tagged(words: &[&str], tags: &[WordTagRow]) -> Option<String> {
    #[derive(Serialize)]
    struct RenderPayload<'a> {
        words: &'a [&'a str],
        tags: &'a [WordTagRow],
    }
    let json = serde_json::to_string(&RenderPayload { words, tags }).ok()?;
    blood::tagger_render(&json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_app_name_normalizes_whitespace_and_drops_blank() {
        assert_eq!(
            sanitize_app_name("  Study\nRoom\t").as_deref(),
            Some("Study Room")
        );
        assert_eq!(sanitize_app_name(" \n\t "), None);
    }

    #[test]
    fn render_tagged_runs_blood_itn_and_formatting() {
        let words = [
            "um", "meet", "at", "five", "thirty", "in", "room", "four", "oh", "four",
        ];
        let tags = [
            WordTagRow {
                op: 1,
                ..Default::default()
            }, // DELETE "um"
            WordTagRow {
                case_id: 1,
                ..Default::default()
            }, // CAP "meet"
            WordTagRow::default(), // "at"
            WordTagRow {
                itn: 3,
                ..Default::default()
            }, // B-TIME "five"
            WordTagRow {
                itn: 4,
                ..Default::default()
            }, // I-TIME "thirty"
            WordTagRow::default(), // "in"
            WordTagRow::default(), // "room"
            WordTagRow {
                itn: 11,
                ..Default::default()
            }, // B-DIGITS "four"
            WordTagRow {
                itn: 12,
                ..Default::default()
            }, // I-DIGITS "oh"
            WordTagRow {
                itn: 12,
                punct_after: 1,
                ..Default::default()
            }, // I-DIGITS "four" + "."
        ];
        assert_eq!(
            render_tagged(&words, &tags).as_deref(),
            Some("Meet at 5:30 in room 404.")
        );
    }
}
