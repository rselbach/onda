//! Minimal stdin/stdout JSON-RPC worker for local GGUF transcript cleanup.
//!
//! Runs a ModernBERT / Ettin factored word-level edit tagger in its own
//! process so its vendored `llama.cpp` / `ggml` never collides with
//! `transcribe-cpp` in the main Onda binary, and so exiting or killing the
//! process reclaims 100% of weights and Metal memory.

use std::io::{self, BufRead, Write};
use std::num::NonZeroU32;
use std::path::PathBuf;

use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::context::params::{LlamaContextParams, LlamaPoolingType};
use llama_cpp_2::llama_backend::LlamaBackendBuilder;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::LlamaModel;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::token::LlamaToken;
use onda_cleanup_local::{
    HelperRequest, HelperResponse, WordTagRow, render_tagged, sanitize_app_name,
};

const CONTEXT_SIZE: u32 = 1024;
const MAX_THREADS: i32 = 8;
const HEAD_SIZES: [usize; 8] = [40, 13, 5, 3, 3, 3, 5, 7];
const TOTAL_LOGITS: usize = 79;

fn parse_args() -> Result<(PathBuf, bool), String> {
    let mut args = std::env::args_os().skip(1);
    let mut model = None;
    let mut verbose = false;
    while let Some(arg) = args.next() {
        if arg == "--model" {
            model = Some(
                args.next()
                    .map(PathBuf::from)
                    .ok_or_else(|| "missing value after --model".to_owned())?,
            );
        } else if arg == "--verbose" {
            verbose = true;
        }
    }
    let model =
        model.ok_or_else(|| "usage: onda-cleanup-helper --model <path-to-gguf>".to_owned())?;
    Ok((model, verbose))
}

fn default_threads() -> i32 {
    let cpus = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(4);
    i32::try_from(cpus)
        .unwrap_or(MAX_THREADS)
        .clamp(1, MAX_THREADS)
}

fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }

    let bytes: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if !bytes.len().is_multiple_of(4) {
        return Err("invalid base64 length in tagger head".to_owned());
    }
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    for chunk in bytes.as_chunks::<4>().0 {
        let a = val(chunk[0]).ok_or_else(|| "invalid base64 char".to_owned())?;
        let b = val(chunk[1]).ok_or_else(|| "invalid base64 char".to_owned())?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2]).ok_or_else(|| "invalid base64 char".to_owned())?;
            out.push((b << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val(chunk[3]).ok_or_else(|| "invalid base64 char".to_owned())?;
                out.push((c << 6) | d);
            }
        }
    }
    Ok(out)
}

fn f16_to_f32(bits: u16) -> f32 {
    let sign = u32::from(bits >> 15) << 31;
    let exp = u32::from((bits >> 10) & 0x1f);
    let mant = u32::from(bits & 0x03ff);
    let f_bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            let mut m = mant;
            let mut e: i32 = -14;
            while (m & 0x0400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x03ff;
            let exp32 = u32::try_from(e + 127).unwrap_or(0);
            sign | (exp32 << 23) | (m << 13)
        }
    } else if exp == 31 {
        sign | (0xff << 23) | (mant << 13)
    } else {
        sign | ((exp + 112) << 23) | (mant << 13)
    };
    f32::from_bits(f_bits)
}

struct TaggerHead {
    hidden: usize,
    weights: Vec<f32>, // [TOTAL_LOGITS, hidden] row-major
    bias: Vec<f32>,    // [TOTAL_LOGITS]
}

impl TaggerHead {
    fn from_model(model: &LlamaModel) -> Result<Self, String> {
        let version = model
            .meta_val_str("onda.tagger.version")
            .map_err(|e| format!("missing onda.tagger.version metadata: {e}"))?;
        if version != "1" {
            return Err(format!("unsupported onda.tagger.version: {version}"));
        }
        let b64 = model
            .meta_val_str("onda.tagger.head_f16_b64")
            .map_err(|e| format!("missing onda.tagger.head_f16_b64 metadata: {e}"))?;
        let raw = decode_base64(&b64)?;
        if raw.len() < 8 {
            return Err("truncated tagger head blob".to_owned());
        }
        let logits = u32::from_le_bytes(raw[0..4].try_into().unwrap()) as usize;
        let hidden = u32::from_le_bytes(raw[4..8].try_into().unwrap()) as usize;
        let model_embd = usize::try_from(model.n_embd()).unwrap_or(0);
        if logits != TOTAL_LOGITS {
            return Err(format!(
                "unexpected tagger logits: got {logits}, want {TOTAL_LOGITS}"
            ));
        }
        if hidden != model_embd {
            return Err(format!(
                "tagger hidden size {hidden} does not match model n_embd {model_embd}"
            ));
        }
        let w_bytes = logits * hidden * 2;
        let b_bytes = logits * 4;
        if raw.len() != 8 + w_bytes + b_bytes {
            return Err(format!(
                "invalid tagger head blob length: got {}, want {}",
                raw.len(),
                8 + w_bytes + b_bytes
            ));
        }

        let mut weights = Vec::with_capacity(logits * hidden);
        for &pair in raw[8..8 + w_bytes].as_chunks::<2>().0 {
            weights.push(f16_to_f32(u16::from_le_bytes(pair)));
        }
        let mut bias = Vec::with_capacity(logits);
        for &quad in raw[8 + w_bytes..].as_chunks::<4>().0 {
            bias.push(f32::from_le_bytes(quad));
        }

        Ok(Self {
            hidden,
            weights,
            bias,
        })
    }

    fn predict_word(&self, emb: &[f32]) -> WordTagRow {
        let mut scores = [0.0f32; TOTAL_LOGITS];
        for (row, score) in scores.iter_mut().enumerate() {
            let w_row = &self.weights[row * self.hidden..(row + 1) * self.hidden];
            let mut acc = self.bias[row];
            for (&w, &x) in w_row.iter().zip(emb.iter()) {
                acc += w * x;
            }
            *score = acc;
        }

        let mut preds = [0u8; 8];
        let mut offset = 0usize;
        for (h, &size) in HEAD_SIZES.iter().enumerate() {
            let slice = &scores[offset..offset + size];
            let mut best_idx = 0usize;
            let mut best_val = slice[0];
            for (i, &val) in slice.iter().enumerate().skip(1) {
                if val > best_val {
                    best_val = val;
                    best_idx = i;
                }
            }
            preds[h] = u8::try_from(best_idx).unwrap_or(0);
            offset += size;
        }

        WordTagRow {
            op: preds[0],
            itn: preds[1],
            case_id: preds[2],
            space_before: preds[3],
            break_before: preds[4],
            line_prefix: preds[5],
            md_style: preds[6],
            punct_after: preds[7],
        }
    }
}

fn tokenize_words(
    model: &LlamaModel,
    words: &[&str],
    app_name: Option<&str>,
) -> (Vec<LlamaToken>, Vec<Option<usize>>) {
    let vocab = model.vocab();
    let cls = vocab.bos();
    let sep = vocab.sep();

    let prefix = match app_name.and_then(sanitize_app_name) {
        Some(app) => format!("App: {app}"),
        None => "App: None".to_owned(),
    };

    let mut tokens = Vec::with_capacity(words.len() * 2 + 12);
    tokens.push(cls);
    tokens.extend(vocab.tokenize(prefix.as_bytes(), false, false));
    tokens.push(sep);

    let budget = (CONTEXT_SIZE as usize).saturating_sub(1);
    let mut word_tok_indices = Vec::with_capacity(words.len());
    for (idx, word) in words.iter().enumerate() {
        let piece = if idx == 0 {
            (*word).to_owned()
        } else {
            format!(" {word}")
        };
        let mut w_ids = vocab.tokenize(piece.as_bytes(), false, false);
        if w_ids.is_empty() {
            w_ids.push(sep);
        }
        if tokens.len() + w_ids.len() > budget {
            word_tok_indices.push(None);
            continue;
        }
        word_tok_indices.push(Some(tokens.len()));
        tokens.extend(w_ids);
    }
    tokens.push(sep);
    (tokens, word_tok_indices)
}

fn run_request(
    model: &LlamaModel,
    head: &TaggerHead,
    ctx: &mut LlamaContext<'_>,
    request: &HelperRequest,
) -> Result<String, String> {
    let words: Vec<&str> = request.transcript.split_whitespace().collect();
    if words.is_empty() {
        return Ok(String::new());
    }

    let (tokens, word_tok_indices) = tokenize_words(model, &words, request.app_name.as_deref());
    let mut batch = LlamaBatch::new(tokens.len(), 1);
    for (pos, &token) in tokens.iter().enumerate() {
        let pos_i32 = i32::try_from(pos).map_err(|_| "token position overflow".to_owned())?;
        batch
            .add(token, pos_i32, &[0], true)
            .map_err(|error| format!("batch add failed: {error}"))?;
    }

    ctx.clear_kv_cache();
    ctx.decode(&mut batch)
        .map_err(|error| format!("modernbert forward failed: {error}"))?;

    let mut tags = Vec::with_capacity(words.len());
    for tok_idx in word_tok_indices {
        match tok_idx {
            Some(idx) => {
                let idx_i32 = i32::try_from(idx).map_err(|_| "embedding index overflow".to_owned())?;
                let emb = ctx
                    .embeddings_ith(idx_i32)
                    .map_err(|error| format!("missing embedding at {idx}: {error}"))?;
                if emb.len() != head.hidden {
                    return Err(format!(
                        "embedding width {} does not match head {}",
                        emb.len(),
                        head.hidden
                    ));
                }
                tags.push(head.predict_word(emb));
            }
            None => tags.push(WordTagRow::default()),
        }
    }

    render_tagged(&words, &tags).ok_or_else(|| "tagger render failed".to_owned())
}

fn write_response(stdout: &mut io::StdoutLock<'_>, response: &HelperResponse) -> io::Result<()> {
    stdout.write_all(response.to_json().as_bytes())?;
    stdout.write_all(b"\n")?;
    stdout.flush()
}

fn main() {
    let (model_path, verbose) = match parse_args() {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };

    let backend = match LlamaBackendBuilder::default()
        .with_stderr_logging(verbose)
        .with_void_logging(!verbose)
        .init()
    {
        Ok(backend) => backend,
        Err(error) => {
            eprintln!("failed to initialize llama backend: {error}");
            std::process::exit(1);
        }
    };

    let gpu_layers = if cfg!(target_os = "macos") {
        u32::MAX
    } else {
        0
    };
    let model_params = LlamaModelParams::default().with_n_gpu_layers(gpu_layers);
    let model = match LlamaModel::load_from_file(&backend, &model_path, &model_params) {
        Ok(model) => model,
        Err(error) => {
            eprintln!("failed to load model: {error}");
            std::process::exit(1);
        }
    };

    let head = match TaggerHead::from_model(&model) {
        Ok(head) => head,
        Err(error) => {
            eprintln!("failed to load tagger head: {error}");
            std::process::exit(1);
        }
    };

    let threads = default_threads();
    let ctx_params = LlamaContextParams::default()
        .with_n_ctx(NonZeroU32::new(CONTEXT_SIZE))
        .with_n_batch(CONTEXT_SIZE)
        .with_n_ubatch(CONTEXT_SIZE)
        .with_embeddings(true)
        .with_pooling_type(LlamaPoolingType::None)
        .with_n_threads(threads)
        .with_n_threads_batch(threads);
    let mut ctx = match model.new_context(&backend, ctx_params) {
        Ok(ctx) => ctx,
        Err(error) => {
            eprintln!("failed to create llama context: {error}");
            std::process::exit(1);
        }
    };

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();

    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let response = match HelperRequest::from_json(trimmed) {
            Some(request) => match run_request(&model, &head, &mut ctx, &request) {
                Ok(text) => HelperResponse {
                    ok: true,
                    text: Some(text),
                    error: None,
                },
                Err(error) => HelperResponse {
                    ok: false,
                    text: None,
                    error: Some(error),
                },
            },
            None => HelperResponse {
                ok: false,
                text: None,
                error: Some("invalid request".to_owned()),
            },
        };
        if write_response(&mut out, &response).is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_decoder_roundtrips_padded_and_unpadded_payloads() {
        assert_eq!(decode_base64("").unwrap(), b"");
        assert_eq!(decode_base64("Zg==").unwrap(), b"f");
        assert_eq!(decode_base64("Zm8=").unwrap(), b"fo");
        assert_eq!(decode_base64("Zm9v").unwrap(), b"foo");
        assert_eq!(decode_base64("VHJveSBCYXJuZXM=").unwrap(), b"Troy Barnes");
        assert!(decode_base64("abc").is_err());
    }

    #[test]
    fn f16_to_f32_decodes_zero_normals_and_subnormals() {
        assert_eq!(f16_to_f32(0x0000), 0.0);
        assert_eq!(f16_to_f32(0x3c00), 1.0);
        assert_eq!(f16_to_f32(0xbc00), -1.0);
        assert_eq!(f16_to_f32(0x3800), 0.5);
        assert_eq!(f16_to_f32(0x3400), 0.25);
        assert!((f16_to_f32(0x0001) - 5.9604645e-8).abs() < 1e-12);
    }

    #[test]
    fn head_sizes_sum_to_total_logits() {
        assert_eq!(HEAD_SIZES.iter().sum::<usize>(), TOTAL_LOGITS);
    }
}
