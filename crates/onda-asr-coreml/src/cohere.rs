//! Cohere Transcribe 2 Nano on CoreML behind [`SpeechEngine`], using
//! FluidInference's q8 encoder + external-KV-cache decoder conversion.
//!
//! Encoder inputs are fixed 35 s / 3,500-frame log-mel spectrograms (`Float32`)
//! and outputs are `Float16` hidden states. The 4-layer GQA decoder runs one
//! greedy step per token over 256 external KV slots with `autoreleasepool`
//! draining per step. Long audio (> 35 s) splits at lowest-energy 100 ms pauses.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Instant;

use objc2::rc::autoreleasepool;
use onda_asr::{AsrError, LoadProgress, SpeechEngine};
use onda_domain::joiner::is_written_without_spaces;
use onda_domain::languages::Language;

use crate::coreml::{Array, BoundInputs, ComputeUnits, Model, OwnedArray, f32_to_f16};
use crate::engine::{failed, load_failed, load_model};
use crate::mel::{MelExtractor, N_MELS};
use crate::vocab::{UNKNOWN, Vocabulary, WORD_BOUNDARY};

const ENCODER_MODEL: &str = "q8/cohere_encoder.mlmodelc";
const DECODER_MODEL: &str = "q8/cohere_decoder_cache_external_v3.mlmodelc";
const VOCABULARY: &str = "q8/vocab.json";

const SAMPLE_RATE: usize = 16_000;
const MIN_SAMPLES: usize = 320;
const MAX_WINDOW_SAMPLES: usize = 560_000;
const FIXED_MEL_FRAMES: usize = 3_500;
const PAUSE_SEARCH_SAMPLES: usize = 80_000;
const CJK_MAX_CHUNK_SAMPLES: usize = 320_000;
const CJK_SEARCH_SAMPLES: usize = 160_000;
const ENERGY_WINDOW_SAMPLES: usize = 1_600;

const DECODER_LAYERS: usize = 4;
const KV_HEADS: usize = 4;
const CACHE_SLOTS: usize = 256;
const HEAD_DIM: usize = 128;
const VOCAB_SIZE: usize = 16_384;

const EOS_TOKEN: i32 = 3;
const START_OF_TRANSCRIPT: i32 = 4;
const PNC: i32 = 5;
const START_OF_CONTEXT: i32 = 7;
const UNKNOWN_LANGUAGE: i32 = 21;
const VERBATIM: i32 = 221;
const WORD_BOUNDARY_TOKEN: i32 = 13_764;

const K_CACHE_IN: [&str; DECODER_LAYERS] = ["k_cache_0", "k_cache_1", "k_cache_2", "k_cache_3"];
const V_CACHE_IN: [&str; DECODER_LAYERS] = ["v_cache_0", "v_cache_1", "v_cache_2", "v_cache_3"];
const K_CACHE_OUT: [&str; DECODER_LAYERS] = [
    "k_cache_0_out",
    "k_cache_1_out",
    "k_cache_2_out",
    "k_cache_3_out",
];
const V_CACHE_OUT: [&str; DECODER_LAYERS] = [
    "v_cache_0_out",
    "v_cache_1_out",
    "v_cache_2_out",
    "v_cache_3_out",
];

/// Cohere Transcribe 2 Nano whole-buffer CoreML engine.
pub(crate) struct CohereEngine {
    dir: PathBuf,
    loaded: Option<Loaded>,
}

impl CohereEngine {
    pub(crate) fn new(dir: PathBuf) -> CohereEngine {
        CohereEngine { dir, loaded: None }
    }
}

impl SpeechEngine for CohereEngine {
    fn load(&mut self, progress: &mut dyn FnMut(LoadProgress)) -> Result<(), AsrError> {
        if self.loaded.is_some() {
            return Ok(());
        }
        let started = Instant::now();
        let loaded = autoreleasepool(|_| Loaded::load(&self.dir, progress))?;
        tracing::info!(
            model = "Cohere Transcribe 2 Nano",
            load_ms = started.elapsed().as_millis() as u64,
            "model loaded"
        );
        self.loaded = Some(loaded);
        Ok(())
    }

    fn unload(&mut self) {
        self.loaded = None;
    }

    fn supports_preview(&self) -> bool {
        false
    }

    fn min_samples(&self) -> usize {
        MIN_SAMPLES
    }

    fn transcribe(
        &mut self,
        samples: &[f32],
        language: Option<Language>,
    ) -> Result<String, AsrError> {
        let loaded = self.loaded.as_mut().ok_or(AsrError::NotReady)?;
        if samples.len() < MIN_SAMPLES {
            return Err(failed(format!(
                "{} samples is shorter than 20 ms",
                samples.len()
            )));
        }
        let prompt = prompt_tokens(language);
        let chunks = plan_chunks(samples, language);
        let started = Instant::now();
        let mut parts = Vec::with_capacity(chunks.len());
        for range in &chunks {
            let chunk = &samples[range.clone()];
            let text = autoreleasepool(|_| loaded.decode_chunk(chunk, &prompt))?;
            parts.push(text);
        }
        tracing::debug!(
            audio_s = samples.len() as f64 / SAMPLE_RATE as f64,
            chunks = chunks.len(),
            decode_ms = started.elapsed().as_secs_f64() * 1e3,
            language = language.map_or("auto", Language::code),
            "cohere transcribe decode"
        );
        Ok(join_chunks(parts, language))
    }

    fn preview(
        &mut self,
        _samples: &[f32],
        _language: Option<Language>,
    ) -> Result<String, AsrError> {
        Err(AsrError::Unsupported {
            message: "Live preview is unavailable.".to_owned(),
        })
    }

    fn reset_preview(&mut self) {}
}

struct Loaded {
    vocab: Vocabulary,
    mel: MelExtractor,
    encoder: Model,
    decoder: Model,
    encoder_inputs: BoundInputs,
    input_id: Array,
    position_id: Array,
    attention_mask: Array,
    attention_buf: Vec<u16>,
    mask_neg_10000: u16,
}

impl Loaded {
    fn load(dir: &Path, progress: &mut dyn FnMut(LoadProgress)) -> Result<Loaded, AsrError> {
        let encoder = load_model(
            dir,
            ENCODER_MODEL,
            ComputeUnits::CpuAndNeuralEngine,
            0,
            2,
            progress,
        )?;
        let decoder = load_model(
            dir,
            DECODER_MODEL,
            ComputeUnits::CpuAndNeuralEngine,
            1,
            2,
            progress,
        )?;
        let json = std::fs::read_to_string(dir.join(VOCABULARY))
            .map_err(|error| load_failed(VOCABULARY, error.to_string()))?;
        let vocab =
            Vocabulary::parse(&json, VOCAB_SIZE).map_err(|error| load_failed(VOCABULARY, error))?;

        let mel = MelExtractor::new_fixed(MAX_WINDOW_SAMPLES, FIXED_MEL_FRAMES);
        let buffers = || -> Result<(BoundInputs, Array, Array, Array), String> {
            let input_features = Array::zeros_f32(&[1, N_MELS, FIXED_MEL_FRAMES])?;
            let feature_length = Array::zeros_i32(&[1])?;
            let encoder_inputs = BoundInputs::new(vec![
                ("input_features", input_features),
                ("feature_length", feature_length),
            ])?;
            let input_id = Array::zeros_i32(&[1, 1])?;
            let position_id = Array::zeros_i32(&[1, 1])?;
            let attention_mask = Array::zeros_f16(&[1, 1, 1, CACHE_SLOTS])?;
            Ok((encoder_inputs, input_id, position_id, attention_mask))
        };
        let (encoder_inputs, input_id, position_id, attention_mask) =
            buffers().map_err(|error| load_failed("input buffers", error))?;
        let mask_neg_10000 = f32_to_f16(-10_000.0);

        progress(LoadProgress {
            status: String::new(),
            fraction: 1.0,
        });
        Ok(Loaded {
            vocab,
            mel,
            encoder,
            decoder,
            encoder_inputs,
            input_id,
            position_id,
            attention_mask,
            attention_buf: vec![mask_neg_10000; CACHE_SLOTS],
            mask_neg_10000,
        })
    }

    fn decode_chunk(&mut self, chunk: &[f32], prompt: &[i32; 6]) -> Result<String, AsrError> {
        let (mel_data, valid_frames) = self.mel.features_cohere(chunk);
        if valid_frames == 0 {
            return Ok(String::new());
        }
        self.encoder_inputs
            .write_f32(0, &mel_data)
            .map_err(failed)?;
        self.encoder_inputs
            .write_i32(1, &[valid_frames as i32])
            .map_err(failed)?;

        let encoder_out = self
            .encoder
            .predict_bound(&self.encoder_inputs)
            .map_err(failed)?;
        let hidden_ref = encoder_out.array("hidden_states").map_err(failed)?;
        let hidden_shape = hidden_ref.shape().map_err(failed)?;
        if hidden_shape.len() != 3 || hidden_shape[0] != 1 || hidden_shape[1] == 0 {
            return Err(failed(format!(
                "unexpected hidden_states shape {hidden_shape:?}"
            )));
        }
        let encoder_seq_len = hidden_shape[1];
        let encoder_hidden_states = hidden_ref.to_owned();
        drop(encoder_out);

        let encoder_valid = encoder_valid_frames(valid_frames, encoder_seq_len);
        let mut cross_mask_buf = vec![self.mask_neg_10000; encoder_seq_len];
        cross_mask_buf[..encoder_valid].fill(0);
        let mut cross_attention_mask =
            Array::zeros_f16(&[1, 1, 1, encoder_seq_len]).map_err(failed)?;
        cross_attention_mask
            .write_f16(&cross_mask_buf)
            .map_err(failed)?;

        let mut k_caches = zero_caches().map_err(failed)?;
        let mut v_caches = zero_caches().map_err(failed)?;

        let mut prev_next = prompt[0];
        let mut output_tokens = Vec::with_capacity(CACHE_SLOTS);
        for step in 0..CACHE_SLOTS {
            let current_token = if step < prompt.len() {
                prompt[step]
            } else {
                prev_next
            };
            self.input_id.write_i32(&[current_token]).map_err(failed)?;
            self.position_id.write_i32(&[step as i32]).map_err(failed)?;
            self.attention_buf[..=step].fill(0);
            self.attention_buf[step + 1..].fill(self.mask_neg_10000);
            self.attention_mask
                .write_f16(&self.attention_buf)
                .map_err(failed)?;

            let (next_token, next_k, next_v) = autoreleasepool(|_| {
                let hidden_ref = encoder_hidden_states.as_ref();
                let cross_ref = cross_attention_mask.as_ref();
                let input_id_ref = self.input_id.as_ref();
                let pos_id_ref = self.position_id.as_ref();
                let attn_ref = self.attention_mask.as_ref();
                let k_refs = [
                    k_caches[0].as_ref(),
                    k_caches[1].as_ref(),
                    k_caches[2].as_ref(),
                    k_caches[3].as_ref(),
                ];
                let v_refs = [
                    v_caches[0].as_ref(),
                    v_caches[1].as_ref(),
                    v_caches[2].as_ref(),
                    v_caches[3].as_ref(),
                ];
                let inputs = [
                    ("input_id", &input_id_ref),
                    ("position_id", &pos_id_ref),
                    ("encoder_hidden_states", &hidden_ref),
                    ("cross_attention_mask", &cross_ref),
                    ("attention_mask", &attn_ref),
                    (K_CACHE_IN[0], &k_refs[0]),
                    (K_CACHE_IN[1], &k_refs[1]),
                    (K_CACHE_IN[2], &k_refs[2]),
                    (K_CACHE_IN[3], &k_refs[3]),
                    (V_CACHE_IN[0], &v_refs[0]),
                    (V_CACHE_IN[1], &v_refs[1]),
                    (V_CACHE_IN[2], &v_refs[2]),
                    (V_CACHE_IN[3], &v_refs[3]),
                ];
                let out = self.decoder.predict_borrowed(&inputs).map_err(failed)?;
                let logits = out
                    .array("logits")
                    .and_then(|array| array.read_f32_row_major())
                    .map_err(failed)?;
                let next_token = argmax(&logits)?;
                let next_k = [
                    out.array(K_CACHE_OUT[0]).map_err(failed)?.to_owned(),
                    out.array(K_CACHE_OUT[1]).map_err(failed)?.to_owned(),
                    out.array(K_CACHE_OUT[2]).map_err(failed)?.to_owned(),
                    out.array(K_CACHE_OUT[3]).map_err(failed)?.to_owned(),
                ];
                let next_v = [
                    out.array(V_CACHE_OUT[0]).map_err(failed)?.to_owned(),
                    out.array(V_CACHE_OUT[1]).map_err(failed)?.to_owned(),
                    out.array(V_CACHE_OUT[2]).map_err(failed)?.to_owned(),
                    out.array(V_CACHE_OUT[3]).map_err(failed)?.to_owned(),
                ];
                Ok::<_, AsrError>((next_token, next_k, next_v))
            })?;

            prev_next = next_token;
            if step >= prompt.len() - 1 {
                if next_token == EOS_TOKEN {
                    break;
                }
                output_tokens.push(next_token);
            }
            k_caches = next_k;
            v_caches = next_v;
        }
        Ok(detokenize(&self.vocab, &output_tokens))
    }
}

fn zero_caches() -> Result<[OwnedArray; DECODER_LAYERS], String> {
    let shape = [1, KV_HEADS, CACHE_SLOTS, HEAD_DIM];
    Ok([
        Array::zeros_f16(&shape)?.into_owned(),
        Array::zeros_f16(&shape)?.into_owned(),
        Array::zeros_f16(&shape)?.into_owned(),
        Array::zeros_f16(&shape)?.into_owned(),
    ])
}

fn argmax(logits: &[f32]) -> Result<i32, AsrError> {
    let (idx, _) = logits
        .iter()
        .enumerate()
        .filter(|(_, value)| value.is_finite())
        .max_by(|(_, a), (_, b)| a.total_cmp(b))
        .ok_or_else(|| failed("empty or non-finite decoder logits"))?;
    i32::try_from(idx).map_err(|_| failed(format!("decoder token id {idx} overflows i32")))
}

fn language_token(language: Language) -> Option<i32> {
    match language.code() {
        "ar" => Some(28),
        "zh" => Some(50),
        "nl" => Some(60),
        "en" => Some(62),
        "fr" => Some(69),
        "de" => Some(76),
        "el" => Some(77),
        "it" => Some(97),
        "ja" => Some(98),
        "ko" => Some(110),
        "pl" => Some(148),
        "pt" => Some(149),
        "es" => Some(169),
        "vi" => Some(194),
        _ => None,
    }
}

fn prompt_tokens(language: Option<Language>) -> [i32; 6] {
    let lang_id = match language {
        Some(language) => language_token(language).unwrap_or_else(|| {
            tracing::debug!(
                language = language.code(),
                model = "Cohere Transcribe 2 Nano",
                "the model ignores the unsupported language and falls back to auto-detect"
            );
            UNKNOWN_LANGUAGE
        }),
        None => UNKNOWN_LANGUAGE,
    };
    [
        WORD_BOUNDARY_TOKEN,
        START_OF_CONTEXT,
        START_OF_TRANSCRIPT,
        PNC,
        VERBATIM,
        lang_id,
    ]
}

fn encoder_valid_frames(mel_valid_frames: usize, encoder_seq_len: usize) -> usize {
    let mut n = mel_valid_frames;
    for _ in 0..3 {
        n = n.saturating_sub(1) / 2 + 1;
    }
    n.clamp(1, encoder_seq_len.max(1))
}

fn plan_chunks(samples: &[f32], language: Option<Language>) -> Vec<Range<usize>> {
    if samples.len() < MIN_SAMPLES {
        return Vec::new();
    }
    if samples.len() <= MAX_WINDOW_SAMPLES {
        return vec![Range {
            start: 0,
            end: samples.len(),
        }];
    }
    let is_cjk = matches!(language.map(Language::code), Some("zh" | "ja"));
    let (max_chunk, search_window) = if is_cjk {
        (CJK_MAX_CHUNK_SAMPLES, CJK_SEARCH_SAMPLES)
    } else {
        (MAX_WINDOW_SAMPLES, PAUSE_SEARCH_SAMPLES)
    };
    let mut chunks = Vec::new();
    let mut start = 0;
    while samples.len() - start > max_chunk {
        let limit = start + max_chunk;
        let search_start = limit.saturating_sub(search_window).max(start);
        let split = lowest_energy_split(samples, search_start, limit).max(start + 1);
        chunks.push(start..split);
        start = split;
    }
    if samples.len() - start >= MIN_SAMPLES {
        chunks.push(start..samples.len());
    }
    chunks
}

fn lowest_energy_split(samples: &[f32], search_start: usize, limit: usize) -> usize {
    if limit.saturating_sub(search_start) <= ENERGY_WINDOW_SAMPLES {
        return limit;
    }
    let mut best_pos = limit;
    let mut best_energy = f64::INFINITY;
    let mut pos = search_start;
    while pos + ENERGY_WINDOW_SAMPLES <= limit {
        let energy: f64 = samples[pos..pos + ENERGY_WINDOW_SAMPLES]
            .iter()
            .filter(|sample| sample.is_finite())
            .map(|&sample| {
                let sample = f64::from(sample);
                sample * sample
            })
            .sum();
        if energy < best_energy {
            best_energy = energy;
            best_pos = pos + ENERGY_WINDOW_SAMPLES / 2;
        }
        pos += ENERGY_WINDOW_SAMPLES;
    }
    best_pos
}

fn detokenize(vocab: &Vocabulary, ids: &[i32]) -> String {
    let mut out = String::new();
    let mut bytes = Vec::new();
    for &raw_id in ids {
        let Ok(id) = usize::try_from(raw_id) else {
            continue;
        };
        if id <= 4 {
            continue;
        }
        let piece = vocab.piece(id);
        if piece.is_empty() || piece == UNKNOWN || piece.starts_with("<|") {
            continue;
        }
        if let Some(byte) = parse_byte_token(piece) {
            bytes.push(byte);
            continue;
        }
        flush_bytes(&mut bytes, &mut out);
        for ch in piece.chars() {
            out.push(if ch == WORD_BOUNDARY { ' ' } else { ch });
        }
    }
    flush_bytes(&mut bytes, &mut out);
    out.trim().to_owned()
}

fn parse_byte_token(piece: &str) -> Option<u8> {
    let hex = piece.strip_prefix("<0x")?.strip_suffix('>')?;
    if hex.len() != 2 {
        return None;
    }
    u8::from_str_radix(hex, 16).ok()
}

fn flush_bytes(bytes: &mut Vec<u8>, out: &mut String) {
    if bytes.is_empty() {
        return;
    }
    out.push_str(&String::from_utf8_lossy(bytes));
    bytes.clear();
}

fn join_chunks(parts: Vec<String>, language: Option<Language>) -> String {
    let non_empty: Vec<&str> = parts
        .iter()
        .map(|part| part.trim())
        .filter(|part| !part.is_empty())
        .collect();
    if non_empty.is_empty() {
        return String::new();
    }
    let no_spaces = match language.map(Language::code) {
        Some("zh" | "ja") => true,
        Some(_) => false,
        None => {
            let mut cjk = 0usize;
            let mut spaced = 0usize;
            for part in &non_empty {
                for ch in part.chars().filter(|ch| !ch.is_whitespace()) {
                    if is_written_without_spaces(ch) {
                        cjk += 1;
                    } else {
                        spaced += 1;
                    }
                }
            }
            cjk > spaced
        }
    };
    let separator = if no_spaces { "" } else { " " };
    non_empty.join(separator)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lang(code: &str) -> Language {
        Language::from_code(code).unwrap_or_else(|| panic!("unknown language {code}"))
    }

    #[test]
    fn prompt_tokens_cover_all_supported_languages_auto_and_fallback() {
        let expected = [
            ("ar", 28),
            ("zh", 50),
            ("nl", 60),
            ("en", 62),
            ("fr", 69),
            ("de", 76),
            ("el", 77),
            ("it", 97),
            ("ja", 98),
            ("ko", 110),
            ("pl", 148),
            ("pt", 149),
            ("es", 169),
            ("vi", 194),
        ];
        for (code, token) in expected {
            assert_eq!(
                prompt_tokens(Some(lang(code))),
                [13_764, 7, 4, 5, 221, token],
                "{code}"
            );
        }
        assert_eq!(prompt_tokens(None), [13_764, 7, 4, 5, 221, 21]);
        assert_eq!(prompt_tokens(Some(lang("ru"))), [13_764, 7, 4, 5, 221, 21]);
    }

    #[test]
    fn encoder_valid_frames_matches_three_stride_two_layers() {
        assert_eq!(encoder_valid_frames(1, 438), 1);
        assert_eq!(encoder_valid_frames(160, 438), 20);
        assert_eq!(encoder_valid_frames(1_000, 438), 125);
        assert_eq!(encoder_valid_frames(3_500, 438), 438);
        assert_eq!(encoder_valid_frames(4_000, 438), 438);
    }

    #[test]
    fn plan_chunks_handles_short_single_window_and_pause_aligned_long_audio() {
        assert!(plan_chunks(&[0.0; MIN_SAMPLES - 1], None).is_empty());
        assert_eq!(
            plan_chunks(&[0.0; MAX_WINDOW_SAMPLES], None),
            [Range {
                start: 0,
                end: MAX_WINDOW_SAMPLES,
            }]
        );

        let mut long = vec![0.4f32; 700_000];
        // Embed a silent pause inside [480_000..560_000)
        long[512_000..520_000].fill(0.0);
        let chunks = plan_chunks(&long, Some(lang("en")));
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].start, 0);
        assert!(
            (512_000..=520_000).contains(&chunks[0].end),
            "{:?}",
            chunks[0]
        );
        assert_eq!(chunks[1], chunks[0].end..700_000);

        // Long CJK audio uses 20 s max chunks when language is zh/ja
        let cjk = plan_chunks(&vec![0.4f32; 700_000], Some(lang("ja")));
        assert!(cjk.len() >= 3, "{cjk:?}");
        for range in &cjk {
            assert!(range.len() <= CJK_MAX_CHUNK_SAMPLES, "{range:?}");
            assert!(range.len() >= MIN_SAMPLES, "{range:?}");
        }

        // Trailing sliver shorter than MIN_SAMPLES is dropped without panicking
        let mut with_sliver = vec![0.4f32; MAX_WINDOW_SAMPLES + 100];
        with_sliver[MAX_WINDOW_SAMPLES - 3_200..MAX_WINDOW_SAMPLES - 1_600].fill(0.0);
        let sliver_chunks = plan_chunks(&with_sliver, None);
        assert!(!sliver_chunks.is_empty());
        for range in &sliver_chunks {
            assert!(
                (MIN_SAMPLES..=MAX_WINDOW_SAMPLES).contains(&range.len()),
                "{range:?}"
            );
        }
    }

    #[test]
    fn detokenize_strips_specials_and_decodes_byte_fallback() {
        let mut pieces = vec![String::new(); 30];
        pieces[0] = "<unk>".to_owned();
        pieces[3] = "<|endoftext|>".to_owned();
        pieces[4] = "<|startoftranscript|>".to_owned();
        pieces[5] = "<|pnc|>".to_owned();
        pieces[6] = "▁Troy".to_owned();
        pieces[7] = "▁Barnes".to_owned();
        // 日本 = E6 97 A5 E6 9C AC
        pieces[8] = "<0xE6>".to_owned();
        pieces[9] = "<0x97>".to_owned();
        pieces[10] = "<0xA5>".to_owned();
        pieces[11] = "<0xE6>".to_owned();
        pieces[12] = "<0x9C>".to_owned();
        pieces[13] = "<0xAC>".to_owned();
        pieces[14] = "!".to_owned();
        // Standalone invalid byte sequence falls back with replacement char cleanly
        pieces[15] = "<0xFF>".to_owned();
        let vocab = Vocabulary::new(pieces);

        assert_eq!(detokenize(&vocab, &[-1, 0, 4, 5, 6, 7, 3]), "Troy Barnes");
        assert_eq!(detokenize(&vocab, &[8, 9, 10, 11, 12, 13, 14]), "日本!");
        assert_eq!(detokenize(&vocab, &[15]), "\u{FFFD}");
        assert_eq!(detokenize(&vocab, &[4, 5, 3]), "");
    }

    #[test]
    fn join_chunks_respects_cjk_and_spaced_languages() {
        let en = vec![
            "Troy Barnes.".to_owned(),
            "".to_owned(),
            "Greendale.".to_owned(),
        ];
        assert_eq!(
            join_chunks(en.clone(), Some(lang("en"))),
            "Troy Barnes. Greendale."
        );
        assert_eq!(join_chunks(en, None), "Troy Barnes. Greendale.");

        let ko = vec!["안녕하세요.".to_owned(), "반갑습니다.".to_owned()];
        assert_eq!(join_chunks(ko, Some(lang("ko"))), "안녕하세요. 반갑습니다.");

        let ja = vec!["こんにちは".to_owned(), "世界".to_owned()];
        assert_eq!(join_chunks(ja.clone(), Some(lang("ja"))), "こんにちは世界");
        assert_eq!(join_chunks(ja, None), "こんにちは世界");
    }

    #[test]
    fn unloaded_cohere_engine_errors_and_refuses_preview() {
        let mut engine = CohereEngine::new(PathBuf::from("/nonexistent"));
        assert!(!engine.supports_preview());
        assert_eq!(engine.min_samples(), MIN_SAMPLES);
        assert_eq!(
            engine.transcribe(&[0.0; 1_600], None),
            Err(AsrError::NotReady)
        );
        assert!(matches!(
            engine.preview(&[0.0; 1_600], None),
            Err(AsrError::Unsupported { .. })
        ));
    }
}
