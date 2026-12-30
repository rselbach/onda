//! Minimal stdin/stdout JSON-RPC worker for local GGUF transcript cleanup.
//!
//! Runs in its own process so its vendored `llama.cpp` / `ggml` never
//! collides with `transcribe-cpp` in the main Onda binary, and so exiting or
//! killing the process reclaims 100% of weights, KV cache, and Metal memory.

use std::io::{self, BufRead, Write};
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::llama_backend::LlamaBackendBuilder;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::LlamaModel;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::token::LlamaToken;
use onda_cleanup_local::{HelperRequest, HelperResponse, PromptParts, prompt_parts};

const CONTEXT_SIZE: u32 = 2048;
const BATCH_SIZE: usize = 512;
const MAX_OUTPUT_TOKENS: usize = 1024;
const MIN_OUTPUT_TOKENS: usize = 64;
const OUTPUT_SLACK_TOKENS: usize = 48;
const MAX_THREADS: i32 = 8;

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

fn tokenize_prompt(model: &LlamaModel, parts: &PromptParts) -> (Vec<LlamaToken>, usize) {
    let vocab = model.vocab();
    let mut tokens = Vec::new();
    tokens.extend(vocab.tokenize(parts.system_head.as_bytes(), false, true));
    if let Some(app) = &parts.app_name {
        tokens.extend(vocab.tokenize(PromptParts::APP_PREFIX.as_bytes(), false, true));
        let spaced_app = format!(" {app}");
        tokens.extend(vocab.tokenize(spaced_app.as_bytes(), false, false));
        if !PromptParts::APP_SUFFIX.is_empty() {
            tokens.extend(vocab.tokenize(PromptParts::APP_SUFFIX.as_bytes(), false, true));
        }
    }
    tokens.extend(vocab.tokenize(parts.mid.as_bytes(), false, true));
    let before_transcript = tokens.len();
    tokens.extend(vocab.tokenize(parts.transcript.as_bytes(), false, false));
    let transcript_tokens = tokens.len().saturating_sub(before_transcript);
    tokens.extend(vocab.tokenize(parts.tail.as_bytes(), false, true));
    (tokens, transcript_tokens)
}

fn run_request(
    model: &LlamaModel,
    ctx: &mut LlamaContext<'_>,
    request: &HelperRequest,
) -> Result<String, String> {
    let deadline = Instant::now() + Duration::from_millis(request.timeout_ms.max(1_000));
    let parts = prompt_parts(&request.transcript, request.app_name.as_deref());
    let (prompt_tokens, transcript_tokens) = tokenize_prompt(model, &parts);

    let max_new =
        (transcript_tokens * 2 + OUTPUT_SLACK_TOKENS).clamp(MIN_OUTPUT_TOKENS, MAX_OUTPUT_TOKENS);
    if prompt_tokens.len() + MIN_OUTPUT_TOKENS >= CONTEXT_SIZE as usize {
        return Err("Transcript exceeds local cleanup context window.".to_owned());
    }
    let available = (CONTEXT_SIZE as usize).saturating_sub(prompt_tokens.len() + 1);
    let max_tokens = max_new.min(available);

    ctx.clear_kv_cache();

    let mut batch = LlamaBatch::new(BATCH_SIZE, 1);
    let mut pos = 0i32;
    let total = prompt_tokens.len();
    for chunk in prompt_tokens.chunks(BATCH_SIZE) {
        if Instant::now() >= deadline {
            return Err("The request timed out.".to_owned());
        }
        batch.clear();
        for &token in chunk {
            let is_last = (pos as usize) + 1 == total;
            batch
                .add(token, pos, &[0], is_last)
                .map_err(|error| format!("batch add failed: {error}"))?;
            pos += 1;
        }
        ctx.decode(&mut batch)
            .map_err(|error| format!("prompt decode failed: {error}"))?;
    }

    let vocab = model.vocab();
    let mut sampler = LlamaSampler::greedy();
    let mut raw_output = Vec::new();
    let mut generated = 0usize;
    let mut finished = false;

    while generated < max_tokens {
        if Instant::now() >= deadline {
            return Err("The request timed out.".to_owned());
        }
        let token = sampler.sample(ctx, batch.n_tokens() - 1);
        sampler.accept(token);

        if vocab.is_eog(token) {
            finished = true;
            break;
        }
        vocab.token_to_piece_into(token, &mut raw_output, false, None);
        if raw_output.ends_with(b"<|im_end|>") {
            let trimmed = raw_output.len() - b"<|im_end|>".len();
            raw_output.truncate(trimmed);
            finished = true;
            break;
        }

        batch.clear();
        batch
            .add(token, pos, &[0], true)
            .map_err(|error| format!("batch add failed: {error}"))?;
        pos += 1;
        generated += 1;

        ctx.decode(&mut batch)
            .map_err(|error| format!("decode failed: {error}"))?;
    }

    if !finished {
        return Err("Local cleanup output reached the token limit.".to_owned());
    }

    Ok(String::from_utf8_lossy(&raw_output).trim().to_owned())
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

    let threads = default_threads();
    let ctx_params = LlamaContextParams::default()
        .with_n_ctx(NonZeroU32::new(CONTEXT_SIZE))
        .with_n_batch(BATCH_SIZE as u32)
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
            Some(request) => match run_request(&model, &mut ctx, &request) {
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
