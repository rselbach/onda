//! Live preview rules: tick decisions, the stabilizer, final-decode reuse,
//! and Parakeet Unified stream bookkeeping (ASR-15..ASR-21, DICT-13).

use std::time::Duration;

use crate::pre_roll::SAMPLE_RATE;
use crate::types::MonoTime;

/// Samples in one 80 ms Unified encoder frame at 16 kHz.
pub const UNIFIED_FRAME_SAMPLES: usize = 1_280;
/// Past frames retained for context across pauses.
pub const UNIFIED_LEFT_CONTEXT_FRAMES: usize = 20;
/// New frames decoded at each step.
pub const UNIFIED_CHUNK_FRAMES: usize = 2;
/// Future frames used to resolve the end of a chunk.
pub const UNIFIED_LOOKAHEAD_FRAMES: usize = 2;

/// Start the stream with one chunk, before the first look-ahead is ready.
pub const PREVIEW_MIN_SAMPLES: usize = UNIFIED_CHUNK_FRAMES * UNIFIED_FRAME_SAMPLES;

/// Time between preview starts, including decode time (ASR-15).
pub const PREVIEW_INTERVAL: Duration =
    Duration::from_millis((PREVIEW_MIN_SAMPLES * 1_000 / SAMPLE_RATE) as u64);

/// How long the final decode waits for an in-flight preview decode before
/// cancelling it (DICT-13).
pub const PREVIEW_STOP_WAIT: Duration = Duration::from_secs(5);

/// Whether to start a preview decode on this tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickDecision {
    /// Decode the whole recording so far, then call
    /// [`PreviewLoop::decode_finished`] or [`PreviewLoop::decode_failed`].
    Decode,
    /// Fewer than [`PREVIEW_MIN_SAMPLES`] captured.
    SkipTooShort,
    /// No audio arrived since the last successful preview decode.
    SkipNoNewAudio,
    /// A preview decode is still running; slow decodes skip ticks instead of
    /// queueing.
    SkipBusy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DecodeSlot {
    Idle,
    InFlight { sample_count: usize },
}

/// Per-session live preview state (ASR-15, ASR-16, ASR-19).
///
/// Create one per recording. Each tick, call [`PreviewLoop::tick`] with the
/// captured sample count; on [`TickDecision::Decode`], decode and report the
/// result.
#[derive(Debug, Clone)]
pub struct PreviewLoop {
    decoded_sample_count: usize,
    slot: DecodeSlot,
    stabilizer: Stabilizer,
    published: String,
}

impl Default for PreviewLoop {
    fn default() -> Self {
        Self::new()
    }
}

impl PreviewLoop {
    /// State for a new recording.
    pub fn new() -> Self {
        Self {
            decoded_sample_count: 0,
            slot: DecodeSlot::Idle,
            stabilizer: Stabilizer::new(),
            published: String::new(),
        }
    }

    /// Decides the tick for `sample_count` captured samples. On
    /// [`TickDecision::Decode`] the decode counts as in flight until it is
    /// reported.
    pub fn tick(&mut self, sample_count: usize) -> TickDecision {
        if self.slot != DecodeSlot::Idle {
            return TickDecision::SkipBusy;
        }
        if sample_count < PREVIEW_MIN_SAMPLES {
            return TickDecision::SkipTooShort;
        }
        if sample_count <= self.decoded_sample_count {
            return TickDecision::SkipNoNewAudio;
        }
        self.slot = DecodeSlot::InFlight { sample_count };
        TickDecision::Decode
    }

    /// Reports the in-flight decode's text and returns the preview to
    /// publish, if any (ASR-19: only when non-empty and changed).
    ///
    /// `text` is the decoded text with the session's replacement rules
    /// already applied (ASR-18). A report with no decode in flight is
    /// ignored.
    pub fn decode_finished(&mut self, text: &str) -> Option<String> {
        let DecodeSlot::InFlight { sample_count } = self.slot else {
            return None;
        };
        self.slot = DecodeSlot::Idle;
        self.decoded_sample_count = sample_count;
        let preview = self.stabilizer.stabilize(text.trim());
        if preview.is_empty() || preview == self.published {
            return None;
        }
        self.published.clone_from(&preview);
        Some(preview)
    }

    /// Reports that the in-flight decode failed or was cancelled; the next
    /// tick may retry the same audio (ASR-22: the error is only logged).
    pub fn decode_failed(&mut self) {
        self.slot = DecodeSlot::Idle;
    }
}

/// Freezes the leading words two consecutive preview decodes agree on, so
/// text already on screen stops rewriting itself (ASR-19).
///
/// Preview only: the typed transcript comes from the final decode.
#[derive(Debug, Clone, Default)]
pub struct Stabilizer {
    committed: String,
    previous: String,
}

impl Stabilizer {
    /// A stabilizer with nothing frozen.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the text to display for the newly decoded `text`.
    ///
    /// Words are separated by spaces, and each letter of a script written
    /// without spaces is a word of its own. Agreement ignores case and leading or
    /// trailing non-alphanumeric characters. Newly agreed words freeze in the
    /// older decode's spelling; frozen words are never rewritten or dropped,
    /// so a shorter decode still shows them.
    pub fn stabilize(&mut self, text: &str) -> String {
        let shown = crate::blood::stabilize(&mut self.committed, &self.previous, text);
        self.previous.clear();
        self.previous.push_str(text);
        shown
    }

    /// Forgets everything, for a new recording.
    pub fn reset(&mut self) {
        self.committed.clear();
        self.previous.clear();
    }
}

/// The last Parakeet TDT preview decode, kept so the final decode may reuse
/// it (ASR-21).
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewSnapshot {
    /// Trimmed model output, before replacements and stabilization.
    pub text: String,
    /// Samples the preview decoded.
    pub sample_count: usize,
    /// When the preview decode finished.
    pub finished_at: MonoTime,
}

impl PreviewSnapshot {
    /// Whether the final transcript of `final_samples` at `now` may be this
    /// preview's text instead of a full decode (ASR-21).
    ///
    /// All must hold: the text is non-empty; the recording is at least 2 s;
    /// the preview is at most 3 s old; it covered at least 88% of the
    /// samples; the uncovered tail is at most 1.8 s; and that tail is empty
    /// or silent (RMS ≤ 0.002).
    pub fn can_reuse(&self, final_samples: &[f32], now: MonoTime) -> bool {
        !self.text.trim().is_empty()
            && crate::blood::reuse(
                final_samples,
                self.sample_count,
                now.saturating_sub(self.finished_at),
            )
    }
}

/// How to feed the Parakeet Unified streaming session (ASR-17, ASR-20).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamFeed {
    /// Append `samples[start..]`; the session already has everything before
    /// `start`.
    Continue {
        /// First sample the session has not seen.
        start: usize,
    },
    /// Reset the session, then append all samples: there was no session, or
    /// the call has fewer samples than were streamed, so it is a new
    /// recording.
    Restart,
}

/// Tracks how much of the current recording the Parakeet Unified streaming
/// session has been given (ASR-20).
///
/// Every decode call passes the whole recording so far; this decides what
/// part is new.
#[derive(Debug, Clone, Default)]
pub struct UnifiedStream {
    streamed: Option<usize>,
}

impl UnifiedStream {
    /// A tracker whose session must reset before it takes audio.
    pub fn new() -> Self {
        Self::default()
    }

    /// Decides how to feed a call carrying `sample_count` samples of the
    /// recording, and records them as streamed.
    pub fn feed(&mut self, sample_count: usize) -> StreamFeed {
        let feed = match self.streamed {
            Some(streamed) if streamed <= sample_count => StreamFeed::Continue { start: streamed },
            _ => StreamFeed::Restart,
        };
        self.streamed = Some(sample_count);
        feed
    }

    /// Marks the session as needing a reset before it takes more audio: after
    /// the final decode, on a preview reset, or on unload.
    pub fn reset(&mut self) {
        self.streamed = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tick_decisions_asr_16() {
        struct Case {
            name: &'static str,
            // (captured samples, decode result: None = still running,
            // Some(Ok(text)) = finished, Some(Err(())) = failed)
            ticks: Vec<(usize, Option<Result<&'static str, ()>>)>,
            want: Vec<TickDecision>,
        }
        use TickDecision::*;
        let cases = [
            Case {
                name: "less than one chunk skips",
                ticks: vec![(PREVIEW_MIN_SAMPLES - 1, None)],
                want: vec![SkipTooShort],
            },
            Case {
                name: "one chunk decodes",
                ticks: vec![(PREVIEW_MIN_SAMPLES, None)],
                want: vec![Decode],
            },
            Case {
                name: "one decode at a time",
                ticks: vec![(8_000, None), (12_000, None)],
                want: vec![Decode, SkipBusy],
            },
            Case {
                name: "no new audio since the last preview skips",
                ticks: vec![(16_000, Some(Ok("troy"))), (16_000, None)],
                want: vec![Decode, SkipNoNewAudio],
            },
            Case {
                name: "new audio decodes again",
                ticks: vec![(16_000, Some(Ok("troy"))), (20_800, None)],
                want: vec![Decode, Decode],
            },
            Case {
                name: "a failed decode retries the same audio",
                ticks: vec![(16_000, Some(Err(()))), (16_000, None)],
                want: vec![Decode, Decode],
            },
        ];
        for tc in cases {
            let mut preview = PreviewLoop::new();
            let mut got = Vec::new();
            for (samples, result) in &tc.ticks {
                got.push(preview.tick(*samples));
                match result {
                    Some(Ok(text)) => {
                        preview.decode_finished(text);
                    }
                    Some(Err(())) => preview.decode_failed(),
                    None => {}
                }
            }
            assert_eq!(got, tc.want, "{}", tc.name);
        }
    }

    #[test]
    fn publish_only_non_empty_changed_text_asr_19() {
        struct Case {
            name: &'static str,
            decodes: Vec<&'static str>,
            want: Vec<Option<&'static str>>,
        }
        let cases = [
            Case {
                name: "first decode publishes",
                decodes: vec!["troy and abed"],
                want: vec![Some("troy and abed")],
            },
            Case {
                name: "silence publishes nothing",
                decodes: vec!["", "   "],
                want: vec![None, None],
            },
            Case {
                name: "unchanged text is not republished",
                decodes: vec!["troy and abed", "troy and abed"],
                want: vec![Some("troy and abed"), None],
            },
            Case {
                name: "text is trimmed",
                decodes: vec!["  greendale  "],
                want: vec![Some("greendale")],
            },
            Case {
                name: "an empty decode keeps the frozen words on screen",
                decodes: vec!["troy and", "troy and abed", ""],
                want: vec![Some("troy and"), Some("troy and abed"), Some("troy and")],
            },
        ];
        for tc in cases {
            let mut preview = PreviewLoop::new();
            let mut got = Vec::new();
            for (i, text) in tc.decodes.iter().enumerate() {
                let decision = preview.tick(PREVIEW_MIN_SAMPLES + i);
                assert_eq!(decision, TickDecision::Decode, "{}", tc.name);
                got.push(preview.decode_finished(text));
            }
            let want: Vec<Option<String>> = tc.want.iter().map(|w| w.map(str::to_owned)).collect();
            assert_eq!(got, want, "{}", tc.name);
        }
    }

    #[test]
    fn decode_report_without_decode_in_flight_is_ignored() {
        let mut preview = PreviewLoop::new();
        assert_eq!(preview.decode_finished("troy"), None);
        assert_eq!(preview.tick(PREVIEW_MIN_SAMPLES), TickDecision::Decode);
    }

    #[test]
    fn stabilizer_asr_19() {
        struct Case {
            name: &'static str,
            decodes: Vec<&'static str>,
            want_last: &'static str,
        }
        let cases = [
            Case {
                name: "first decode is shown verbatim",
                decodes: vec!["troy"],
                want_last: "troy",
            },
            Case {
                name: "unsettled tail keeps moving until two decodes agree",
                decodes: vec!["troy bahnes", "troy barnes"],
                want_last: "troy barnes",
            },
            Case {
                name: "the tail grows after agreement",
                decodes: vec!["troy bahnes", "troy barnes", "troy barnes enrolled"],
                want_last: "troy barnes enrolled",
            },
            Case {
                name: "committed prefix survives a later revision",
                decodes: vec![
                    "troy barnes",
                    "troy barnes enrolled",
                    "troy burns enrolled at",
                ],
                want_last: "troy barnes enrolled at",
            },
            Case {
                name: "agreement ignores case and punctuation, older spelling wins",
                decodes: vec!["troy and abed", "Troy, and abed in"],
                want_last: "troy and abed in",
            },
            Case {
                name: "shorter decode keeps the committed text",
                decodes: vec!["troy and abed", "troy and abed in", "troy"],
                want_last: "troy and abed",
            },
            Case {
                name: "empty decode does not blank the preview",
                decodes: vec!["troy and", "troy and abed", ""],
                want_last: "troy and",
            },
            Case {
                name: "frozen words are never rewritten by later agreement",
                // jabber re-commits from the previous decode and would show "burns"
                decodes: vec![
                    "troy barnes",
                    "troy barnes enrolled",
                    "troy burns enrolled at",
                    "troy burns enrolled at greendale",
                ],
                want_last: "troy barnes enrolled at greendale",
            },
            Case {
                name: "a word inserted into the frozen run does not repeat the tail",
                decodes: vec![
                    "yeah films the study group at green",
                    "yeah films the study group at greendale",
                    "yeah nadir films the study group at greendale community",
                ],
                want_last: "yeah films the study group at greendale community",
            },
            Case {
                name: "later agreement after an inserted prefix word does not re-freeze the tail",
                decodes: vec![
                    "yeah films the study group at green",
                    "yeah films the study group at greendale",
                    "yeah nadir films the study group at greendale community",
                    "yeah nadir films the study group at greendale community college",
                ],
                want_last: "yeah films the study group at greendale community college",
            },
            Case {
                name: "a word dropped from the frozen run does not swallow the tail",
                decodes: vec![
                    "troy and abed in the",
                    "troy and abed in the mor",
                    "troy abed in the morning",
                ],
                want_last: "troy and abed in the morning",
            },
            Case {
                name: "later agreement after a dropped prefix word preserves the tail",
                decodes: vec![
                    "troy and abed in the",
                    "troy and abed in the mor",
                    "troy abed in the morning",
                    "troy abed in the morning nights",
                    "troy abed in the morning nights show",
                ],
                want_last: "troy and abed in the morning nights show",
            },
            Case {
                name: "no anchor falls back to the frozen length",
                decodes: vec!["troy barnes", "troy barnes", "pierce hawthorne sings"],
                want_last: "troy barnes sings",
            },
            Case {
                name: "unicode punctuation and case",
                decodes: vec!["¿Dónde está Abed?", "¿dónde está abed? en"],
                want_last: "¿Dónde está Abed? en",
            },
            Case {
                name: "repeated spaces do not make empty words",
                decodes: vec!["troy  and", "troy and  abed"],
                want_last: "troy and abed",
            },
            Case {
                name: "text without spaces keeps growing after agreement",
                decodes: vec!["こんにちは", "こんにちは", "こんにちは今日は"],
                want_last: "こんにちは今日は",
            },
            Case {
                name: "text without spaces freezes letter by letter",
                decodes: vec!["东京大学", "东京大雪。", "东亰大学。Greendale"],
                want_last: "东京大学。Greendale",
            },
        ];
        for tc in cases {
            let mut stabilizer = Stabilizer::new();
            let mut got = String::new();
            for text in &tc.decodes {
                got = stabilizer.stabilize(text);
            }
            assert_eq!(got, tc.want_last, "{}", tc.name);
        }
    }

    #[test]
    fn stabilizer_reset_clears_committed_text() {
        let mut stabilizer = Stabilizer::new();
        stabilizer.stabilize("troy and abed");
        stabilizer.stabilize("troy and abed");
        stabilizer.reset();
        assert_eq!(stabilizer.stabilize("greendale"), "greendale");
    }

    #[test]
    fn preview_reuse_asr_21() {
        struct Case {
            name: &'static str,
            text: &'static str,
            final_samples: Vec<f32>,
            preview_samples: usize,
            age_ms: u64,
            want: bool,
        }
        let speech = |n: usize| vec![0.1_f32; n];
        let with_tail = |covered: usize, tail: usize, level: f32| {
            [vec![0.1_f32; covered], vec![level; tail]].concat()
        };
        let cases = [
            Case {
                name: "recent preview with complete coverage",
                text: "Troy and Abed in the morning",
                final_samples: speech(48_000),
                preview_samples: 48_000,
                age_ms: 400,
                want: true,
            },
            Case {
                name: "uncovered tail is silent",
                text: "Troy and Abed in the morning",
                final_samples: with_tail(43_000, 5_000, 0.001),
                preview_samples: 43_000,
                age_ms: 400,
                want: true,
            },
            Case {
                name: "uncovered tail contains speech",
                text: "Troy and Abed in the",
                final_samples: with_tail(45_000, 3_000, 0.1),
                preview_samples: 45_000,
                age_ms: 400,
                want: false,
            },
            Case {
                name: "stale preview",
                text: "Troy and Abed in the morning",
                final_samples: speech(48_000),
                preview_samples: 48_000,
                age_ms: 4_000,
                want: false,
            },
            Case {
                name: "exactly 3 s old is still fresh",
                text: "Troy and Abed in the morning",
                final_samples: speech(48_000),
                preview_samples: 48_000,
                age_ms: 3_000,
                want: true,
            },
            Case {
                name: "empty preview text",
                text: "  ",
                final_samples: speech(48_000),
                preview_samples: 48_000,
                age_ms: 400,
                want: false,
            },
            Case {
                name: "recording under 2 s",
                text: "Troy",
                final_samples: speech(31_999),
                preview_samples: 31_999,
                age_ms: 400,
                want: false,
            },
            Case {
                name: "recording of exactly 2 s",
                text: "Troy",
                final_samples: speech(32_000),
                preview_samples: 32_000,
                age_ms: 400,
                want: true,
            },
            Case {
                name: "coverage just under 88%",
                text: "Troy",
                final_samples: with_tail(87_999, 12_001, 0.0),
                preview_samples: 87_999,
                age_ms: 400,
                want: false,
            },
            Case {
                name: "coverage of exactly 88%",
                text: "Troy",
                final_samples: with_tail(88_000, 12_000, 0.0),
                preview_samples: 88_000,
                age_ms: 400,
                want: true,
            },
            Case {
                name: "silent tail longer than 1.8 s",
                text: "Troy",
                final_samples: with_tail(271_199, 28_801, 0.0),
                preview_samples: 271_199,
                age_ms: 400,
                want: false,
            },
            Case {
                name: "silent tail of exactly 1.8 s",
                text: "Troy",
                final_samples: with_tail(271_200, 28_800, 0.0),
                preview_samples: 271_200,
                age_ms: 400,
                want: true,
            },
            Case {
                name: "tail RMS just under 0.002 counts as silent",
                text: "Troy",
                final_samples: with_tail(45_000, 3_000, 0.0019),
                preview_samples: 45_000,
                age_ms: 400,
                want: true,
            },
            Case {
                name: "preview longer than the final buffer counts as full coverage",
                text: "Troy",
                final_samples: speech(48_000),
                preview_samples: 50_000,
                age_ms: 400,
                want: true,
            },
            Case {
                name: "no preview audio",
                text: "Troy",
                final_samples: speech(48_000),
                preview_samples: 0,
                age_ms: 400,
                want: false,
            },
        ];
        for tc in cases {
            let finished_at = Duration::from_secs(100);
            let snapshot = PreviewSnapshot {
                text: tc.text.to_owned(),
                sample_count: tc.preview_samples,
                finished_at,
            };
            let now = finished_at + Duration::from_millis(tc.age_ms);
            assert_eq!(
                snapshot.can_reuse(&tc.final_samples, now),
                tc.want,
                "{}",
                tc.name
            );
        }
    }

    #[test]
    fn unified_stream_feeds_only_unseen_audio_asr_20() {
        struct Case {
            name: &'static str,
            streamed: Option<usize>,
            total: usize,
            want: StreamFeed,
        }
        let cases = [
            Case {
                name: "a fresh session starts over",
                streamed: None,
                total: 16_000,
                want: StreamFeed::Restart,
            },
            Case {
                name: "a longer recording continues",
                streamed: Some(8_000),
                total: 16_000,
                want: StreamFeed::Continue { start: 8_000 },
            },
            Case {
                name: "nothing new continues at the end",
                streamed: Some(16_000),
                total: 16_000,
                want: StreamFeed::Continue { start: 16_000 },
            },
            Case {
                name: "a shorter recording is a new one",
                streamed: Some(16_000),
                total: 8_000,
                want: StreamFeed::Restart,
            },
        ];
        for tc in cases {
            let mut stream = UnifiedStream::new();
            if let Some(streamed) = tc.streamed {
                stream.feed(streamed);
            }
            assert_eq!(stream.feed(tc.total), tc.want, "{}", tc.name);
        }
    }

    #[test]
    fn unified_stream_reset_forces_restart_asr_20() {
        let mut stream = UnifiedStream::new();
        stream.feed(16_000);
        stream.reset();
        assert_eq!(stream.feed(32_000), StreamFeed::Restart);
        assert_eq!(stream.feed(40_000), StreamFeed::Continue { start: 32_000 });
    }

    #[test]
    fn unified_window_constants_asr_17() {
        assert_eq!(PREVIEW_MIN_SAMPLES, 2_560);
        assert_eq!(PREVIEW_INTERVAL, Duration::from_millis(160));
    }
}
