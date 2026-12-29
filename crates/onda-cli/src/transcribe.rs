//! `transcribe`: run a WAV through a speech engine and time it (M3).
//!
//! `--bench` measures preview latency (ASR-17): it decodes 1, 5, 10, and
//! 15 s prefixes repeatedly and prints the median and p95. `--stream`
//! replays a live dictation instead, paced like the session's preview loop
//! with audio arriving in real time, then compares the final decode with
//! an offline decode.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use onda_asr::SpeechEngine;
use onda_asr_gguf::{GgufEngine, manifest};
use onda_domain::languages::{Language, LanguageSetting};
use onda_domain::models::ModelId;
use onda_domain::preview::{PREVIEW_INTERVAL, PREVIEW_MIN_SAMPLES};
use onda_models::ModelManager;

use crate::models::parse_model;

const SAMPLE_RATE: u32 = 16_000;
const BENCH_PREFIXES: [usize; 4] = [1, 5, 10, 15];
const BENCH_WARMUP: usize = 3;
const BENCH_RUNS: usize = 30;

/// `transcribe` options.
#[derive(clap::Args)]
pub struct Args {
    /// 16 kHz WAV file.
    wav: PathBuf,
    /// Model id.
    #[arg(long, default_value = "parakeet-tdt-v2", value_parser = parse_model)]
    model: ModelId,
    /// Language code passed to the engine (ASR-11); `auto` passes none.
    #[arg(long, default_value = "auto", value_parser = parse_language)]
    language: LanguageSetting,
    /// Also measure preview-decode latency.
    #[arg(long)]
    bench: bool,
    /// Also replay live previews at the recording cadence, then the final decode.
    #[arg(long)]
    stream: bool,
}

fn parse_language(code: &str) -> Result<LanguageSetting, String> {
    LanguageSetting::parse(code).ok_or_else(|| format!("unknown language '{code}'"))
}

pub fn run(args: &Args, models_dir: &Path) -> Result<()> {
    let samples = read_wav(&args.wav)?;
    let audio_seconds = samples.len() as f64 / f64::from(SAMPLE_RATE);
    let language = args.language.engine_language();
    let (manager, _events) = ModelManager::new(models_dir, manifest)?;
    let Some(mut engine) = GgufEngine::new(args.model, &manager.model_dir(args.model)) else {
        bail!("{} has no engine yet", args.model);
    };
    if (args.bench || args.stream) && !engine.supports_preview() {
        bail!("{} does not support live preview", args.model);
    }
    eprintln!("Verifying model...");
    manager.verify_contents(args.model)?;

    let min_samples = engine.min_samples();
    if samples.len() < min_samples {
        bail!(
            "{} is too short ({} samples; minimum {min_samples})",
            args.wav.display(),
            samples.len()
        );
    }

    let started = Instant::now();
    engine.load(&mut |progress| {
        eprintln!("  {:>3.0}% {}", progress.fraction * 100.0, progress.status)
    })?;
    println!("load: {:.2} s", started.elapsed().as_secs_f64());

    let started = Instant::now();
    let text = engine.transcribe(&samples, language)?;
    let decode = started.elapsed().as_secs_f64();
    println!("audio: {audio_seconds:.2} s");
    println!("decode: {:.1} ms", decode * 1e3);
    if audio_seconds > 0.0 {
        println!("real-time factor: {:.4}", decode / audio_seconds);
    } else {
        println!("real-time factor: n/a");
    }
    println!("transcript: {text}");

    if args.bench {
        bench(&mut engine, &samples, language)?;
    }
    if args.stream {
        stream(&mut engine, &samples, language, &text)?;
    }
    Ok(())
}

// reads a 16 kHz WAV as mono f32, averaging channels
fn read_wav(path: &Path) -> Result<Vec<f32>> {
    let mut reader = hound::WavReader::open(path).with_context(|| path.display().to_string())?;
    let spec = reader.spec();
    if spec.sample_rate != SAMPLE_RATE {
        bail!(
            "{} is {} Hz; convert it first: afconvert -f WAVE -d LEI16@16000 -c 1 in.wav out.wav",
            path.display(),
            spec.sample_rate
        );
    }
    if spec.channels == 0 {
        bail!("{} has 0 audio channels", path.display());
    }
    let interleaved: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>(),
        hound::SampleFormat::Int => {
            if !(1..=32).contains(&spec.bits_per_sample) {
                bail!(
                    "{} has unsupported {}-bit PCM samples",
                    path.display(),
                    spec.bits_per_sample
                );
            }
            let scale = (1u64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|sample| sample.map(|s| s as f32 / scale))
                .collect::<Result<_, _>>()
        }
    }
    .with_context(|| path.display().to_string())?;
    let channels = usize::from(spec.channels);
    Ok(interleaved
        .chunks(channels)
        .map(|frame| frame.iter().sum::<f32>() / frame.len() as f32)
        .collect())
}

fn percentile(sorted: &[Duration], p: f64) -> Duration {
    let index = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[index.min(sorted.len() - 1)]
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1e3
}

fn feed_preview_prefix(
    engine: &mut impl SpeechEngine,
    prefix: &[f32],
    language: Option<Language>,
) -> Result<()> {
    let step = onda_asr_gguf::PREVIEW_FEED_SAMPLES;
    let mut end = 0;
    while end < prefix.len() {
        end = (end + step).min(prefix.len());
        engine.preview(&prefix[..end], language)?;
    }
    Ok(())
}

fn bench(engine: &mut GgufEngine, samples: &[f32], language: Option<Language>) -> Result<()> {
    println!("preview latency ({BENCH_RUNS} runs after {BENCH_WARMUP} warm-up):");
    for seconds in BENCH_PREFIXES {
        let Some(prefix) = samples.get(..seconds * SAMPLE_RATE as usize) else {
            println!("  {seconds:>2} s: skipped, the recording is shorter");
            continue;
        };
        for _ in 0..BENCH_WARMUP {
            engine.reset_preview();
            feed_preview_prefix(engine, prefix, language)?;
        }
        let mut times = Vec::with_capacity(BENCH_RUNS);
        for _ in 0..BENCH_RUNS {
            // a streaming engine would otherwise see no new audio
            engine.reset_preview();
            let started = Instant::now();
            feed_preview_prefix(engine, prefix, language)?;
            times.push(started.elapsed());
        }
        engine.reset_preview();
        times.sort();
        println!(
            "  {seconds:>2} s: median {:.1} ms, p95 {:.1} ms",
            ms(percentile(&times, 0.5)),
            ms(percentile(&times, 0.95))
        );
    }
    Ok(())
}

// previews paced as the session's loop runs them while audio arrives in
// real time: each decode takes the recording so far, and the next starts
// one interval later or as soon as a slow decode returns. The preview
// still running when the audio ends delays the final decode.
fn stream(
    engine: &mut GgufEngine,
    samples: &[f32],
    language: Option<Language>,
    offline: &str,
) -> Result<()> {
    let rate = f64::from(SAMPLE_RATE);
    let mut times = Vec::new();
    let mut last_preview = String::new();
    let mut stop_wait = Duration::ZERO;
    let mut clock = 0.0;
    engine.reset_preview();
    loop {
        let len = (clock * rate) as usize;
        if len >= samples.len() {
            break;
        }
        let next_tick = clock + PREVIEW_INTERVAL.as_secs_f64();
        if len >= PREVIEW_MIN_SAMPLES {
            let started = Instant::now();
            last_preview = engine.preview(&samples[..len], language)?;
            let elapsed = started.elapsed();
            times.push(elapsed);
            clock += elapsed.as_secs_f64();
            let overrun = clock - samples.len() as f64 / rate;
            if overrun > 0.0 {
                stop_wait = Duration::from_secs_f64(overrun);
                break;
            }
        }
        clock = clock.max(next_tick);
    }
    let started = Instant::now();
    let text = engine.transcribe(samples, language)?;
    let final_decode = started.elapsed();
    let mut sorted = times.clone();
    sorted.sort();
    if sorted.is_empty() {
        println!("stream: the recording is too short for a preview");
    } else {
        println!(
            "stream: {} previews, median {:.1} ms, p95 {:.1} ms, max {:.1} ms, total {:.0} ms",
            sorted.len(),
            ms(percentile(&sorted, 0.5)),
            ms(percentile(&sorted, 0.95)),
            ms(percentile(&sorted, 1.0)),
            ms(times.iter().sum())
        );
    }
    println!("stream last preview: {last_preview}");
    println!("stream wait for the last preview: {:.1} ms", ms(stop_wait));
    println!("stream final decode: {:.1} ms", ms(final_decode));
    println!("stream transcript: {text}");
    println!(
        "stream final matches offline: {}",
        if text == offline { "yes" } else { "no" }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feed_preview_prefix_steps_through_full_prefix_in_bounded_chunks() {
        struct RecordingEngine(Vec<usize>);

        impl SpeechEngine for RecordingEngine {
            fn load(
                &mut self,
                _: &mut dyn FnMut(onda_asr::LoadProgress),
            ) -> Result<(), onda_asr::AsrError> {
                Ok(())
            }
            fn unload(&mut self) {}
            fn supports_preview(&self) -> bool {
                true
            }
            fn transcribe(
                &mut self,
                _: &[f32],
                _: Option<Language>,
            ) -> Result<String, onda_asr::AsrError> {
                Ok(String::new())
            }
            fn preview(
                &mut self,
                samples: &[f32],
                _: Option<Language>,
            ) -> Result<String, onda_asr::AsrError> {
                self.0.push(samples.len());
                Ok(String::new())
            }
            fn reset_preview(&mut self) {}
        }

        let step = onda_asr_gguf::PREVIEW_FEED_SAMPLES;
        let prefix = vec![0.0_f32; 5 * SAMPLE_RATE as usize];
        let mut engine = RecordingEngine(Vec::new());
        feed_preview_prefix(&mut engine, &prefix, None).unwrap();
        assert_eq!(engine.0.last().copied(), Some(prefix.len()));
        assert!(engine.0.len() > 1);
        let mut prev = 0;
        for len in engine.0 {
            assert!(len > prev && len - prev <= step, "{len} after {prev}");
            prev = len;
        }
    }

    #[test]
    fn read_wav_rejects_unsupported_pcm_bit_depth() {
        let temp = tempfile::tempdir().unwrap();
        let wav = temp.path().join("bad-bits.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: SAMPLE_RATE,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(&wav, spec).unwrap();
        writer.write_sample(0_i16).unwrap();
        writer.finalize().unwrap();

        let mut raw = std::fs::read(&wav).unwrap();
        // Bytes 34..36 in a standard canonical PCM header store bits_per_sample.
        raw[34..36].copy_from_slice(&0_u16.to_le_bytes());
        std::fs::write(&wav, raw).unwrap();
        assert!(read_wav(&wav).is_err());
    }
}
