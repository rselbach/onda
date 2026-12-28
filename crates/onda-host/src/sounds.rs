//! Shared start and stop cue playback (SND-1..SND-3).
//!
//! Both platforms embed the same 16-bit PCM WAV cues and play them through
//! `cpal` on a dedicated thread. Each cue opens a short-lived stream so an
//! idle output device is never kept awake.

use std::io::Cursor;
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use anyhow::Context;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use onda_app::ports::{Cue, SoundPlayer};

const START_WAV: &[u8] = include_bytes!("../../../assets/sounds/dictation_start.wav");
const STOP_WAV: &[u8] = include_bytes!("../../../assets/sounds/dictation_stop.wav");

/// How long a stream stays open past its cue's length so buffered audio finishes.
const LINGER: Duration = Duration::from_millis(500);

/// Cross-platform cue player backed by embedded WAV clips and `cpal`.
pub struct Sounds {
    cues: mpsc::Sender<Cue>,
}

impl Sounds {
    /// Starts the background cue playback thread.
    pub fn start() -> Self {
        let (cues, inbox) = mpsc::channel();
        let clips = Clips::load(START_WAV, STOP_WAV);
        let spawned = std::thread::Builder::new()
            .name("onda-sounds".into())
            .spawn(move || run(&clips, &inbox));
        if let Err(error) = spawned {
            tracing::warn!(%error, "could not start sound playback");
        }
        Self { cues }
    }
}

impl SoundPlayer for Sounds {
    fn play(&self, cue: Cue) {
        if self.cues.send(cue).is_err() {
            tracing::debug!("sound playback is not running");
        }
    }
}

struct Playing {
    cue: Cue,
    _stream: cpal::Stream,
    heard: Instant,
}

fn run(clips: &Clips, inbox: &mpsc::Receiver<Cue>) {
    let mut playing: Vec<Playing> = Vec::new();
    loop {
        let now = Instant::now();
        playing.retain(|sound| sound.heard > now);
        let next = match playing.iter().map(|sound| sound.heard).min() {
            Some(heard) => inbox.recv_timeout(heard - now),
            None => inbox.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let cue = match next {
            Ok(cue) => cue,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        // A cue that is still sounding starts over (SND-1).
        playing.retain(|sound| sound.cue != cue);
        let Some(clip) = clips.of(cue) else { continue };
        match play(cue, clip) {
            Ok(sound) => playing.push(sound),
            Err(error) => {
                tracing::warn!(?cue, error = %format!("{error:#}"), "could not play a sound cue");
            }
        }
    }
}

fn play(cue: Cue, clip: &Clip) -> anyhow::Result<Playing> {
    let device = cpal::default_host()
        .default_output_device()
        .context("no audio output")?;
    let config = cpal::StreamConfig {
        channels: clip.channels,
        sample_rate: clip.rate,
        buffer_size: cpal::BufferSize::Default,
    };
    let samples = Arc::clone(&clip.samples);
    let mut next = 0;
    let stream = device.build_output_stream::<i16, _, _>(
        config,
        // Realtime callback: no locks and no allocations.
        move |out: &mut [i16], _| {
            let rest = &samples[next..];
            let (sound, silence) = out.split_at_mut(rest.len().min(out.len()));
            sound.copy_from_slice(&rest[..sound.len()]);
            silence.fill(0);
            next += sound.len();
        },
        |error| {
            if error.kind() != cpal::ErrorKind::Xrun {
                tracing::warn!(%error, "sound cue playback failed");
            }
        },
        None,
    )?;
    stream.play()?;
    Ok(Playing {
        cue,
        _stream: stream,
        heard: Instant::now() + clip.length() + LINGER,
    })
}

struct Clips {
    start: Option<Clip>,
    stop: Option<Clip>,
}

impl Clips {
    fn load(start_bytes: &[u8], stop_bytes: &[u8]) -> Self {
        let load = |cue, bytes| match Clip::from_bytes(bytes) {
            Ok(clip) => Some(clip),
            Err(error) => {
                tracing::warn!(?cue, error = %format!("{error:#}"), "sound cue will stay silent");
                None
            }
        };
        Self {
            start: load(Cue::Start, start_bytes),
            stop: load(Cue::Stop, stop_bytes),
        }
    }

    fn of(&self, cue: Cue) -> Option<&Clip> {
        match cue {
            Cue::Start => self.start.as_ref(),
            Cue::Stop => self.stop.as_ref(),
        }
    }
}

struct Clip {
    channels: u16,
    rate: u32,
    samples: Arc<[i16]>,
}

impl Clip {
    fn from_bytes(bytes: &[u8]) -> anyhow::Result<Self> {
        let mut reader =
            hound::WavReader::new(Cursor::new(bytes)).context("could not read embedded cue")?;
        let spec = reader.spec();
        anyhow::ensure!(
            spec.sample_format == hound::SampleFormat::Int && spec.bits_per_sample == 16,
            "embedded cue is not 16-bit PCM"
        );
        let samples = reader
            .samples::<i16>()
            .collect::<Result<Arc<[i16]>, _>>()
            .context("could not decode embedded cue")?;
        Ok(Self {
            channels: spec.channels,
            rate: spec.sample_rate,
            samples,
        })
    }

    fn length(&self) -> Duration {
        let frames = self.samples.len() / usize::from(self.channels.max(1));
        Duration::from_secs_f64(frames as f64 / f64::from(self.rate.max(1)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_cues_hold_valid_pcm_audio() {
        for (cue, bytes) in [(Cue::Start, START_WAV), (Cue::Stop, STOP_WAV)] {
            let clip = Clip::from_bytes(bytes).unwrap();
            assert_eq!((clip.channels, clip.rate), (1, 44_100), "{cue:?}");
            assert_eq!(clip.samples.len(), 10_804, "{cue:?}");
            assert_eq!(clip.length(), Duration::from_secs_f64(10_804.0 / 44_100.0));
            let peak = clip.samples.iter().map(|s| s.unsigned_abs()).max().unwrap();
            assert!(peak > 3_000, "{cue:?} is close to silent: peak {peak}");
        }
    }

    #[test]
    fn broken_cue_bytes_report_an_error() {
        let broken = Clip::from_bytes(b"Troy Barnes").err().unwrap();
        assert!(format!("{broken:#}").contains("could not read embedded cue"));
    }

    #[test]
    fn missing_cue_clips_do_not_stop_playback() {
        let (cues, inbox) = mpsc::channel();
        let worker = std::thread::spawn(move || run(&Clips::load(&[], &[]), &inbox));
        cues.send(Cue::Start).unwrap();
        cues.send(Cue::Stop).unwrap();
        drop(cues);
        worker.join().unwrap();
    }
}
