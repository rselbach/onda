//! Resampling from the device rate to 16 kHz mono (AUD-1, AUD-7).

use tracing::warn;

use crate::AudioError;

/// Streaming resampler from one device rate to 16 kHz mono.
///
/// Accepts buffers of any size, aligns output with input, and
/// [`Resampler::flush`] pushes the filter tail out so the output holds exactly
/// `ceil(input × 16000 / rate)` samples. The windowed-sinc DSP lives in Blood.
pub(crate) struct Resampler {
    handle: u64,
}

impl Resampler {
    /// A resampler from `input_rate` Hz.
    pub(crate) fn new(input_rate: u32) -> Result<Self, AudioError> {
        let handle = crate::blood::resampler_new(u64::from(input_rate));
        if handle == 0 {
            warn!(input_rate, "could not create the resampler");
            return Err(AudioError::ConverterUnavailable);
        }
        Ok(Self { handle })
    }

    /// Resamples `input` (mono, device rate) and appends finished samples to
    /// `out`. A partial chunk waits for the next call or [`Resampler::flush`].
    pub(crate) fn process(&mut self, input: &[f32], out: &mut Vec<f32>) -> Result<(), AudioError> {
        let count = crate::blood::resampler_process_count(self.handle, input.len());
        let start = out.len();
        out.resize(start + count, 0.0);
        crate::blood::resampler_process(self.handle, input, &mut out[start..]);
        Ok(())
    }

    /// Pushes the held partial chunk and the filter tail into `out`, then
    /// resets for a new stream (AUD-7).
    pub(crate) fn flush(&mut self, out: &mut Vec<f32>) -> Result<(), AudioError> {
        let count = crate::blood::resampler_flush_count(self.handle);
        let start = out.len();
        out.resize(start + count, 0.0);
        crate::blood::resampler_flush(self.handle, &mut out[start..]);
        Ok(())
    }

    /// Drops held input and filter state for a new stream.
    pub(crate) fn reset(&mut self) {
        crate::blood::resampler_reset(self.handle);
    }
}

impl Drop for Resampler {
    fn drop(&mut self) {
        crate::blood::resampler_free(self.handle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, frequency: f64, frames: usize) -> Vec<f32> {
        (0..frames)
            .map(|i| {
                let t = i as f64 / f64::from(rate);
                (0.5 * (2.0 * std::f64::consts::PI * frequency * t).sin()) as f32
            })
            .collect()
    }

    // feeds `input` in uneven buffers, like a device would, then flushes.
    fn resample(rate: u32, input: &[f32]) -> Vec<f32> {
        let mut resampler = Resampler::new(rate).expect("resampler");
        let mut out = Vec::new();
        let sizes = [480, 512, 1, 333, 4_096, 7];
        let mut rest = input;
        for size in sizes.iter().cycle() {
            if rest.is_empty() {
                break;
            }
            let (head, tail) = rest.split_at((*size).min(rest.len()));
            resampler.process(head, &mut out).expect("process");
            rest = tail;
        }
        resampler.flush(&mut out).expect("flush");
        out
    }

    #[test]
    fn output_length_is_the_exact_rate_ratio_aud_1_aud_7() {
        struct Case {
            name: &'static str,
            rate: u32,
            frames: usize,
            want: usize,
        }
        let cases = [
            Case {
                name: "48 kHz second",
                rate: 48_000,
                frames: 48_000,
                want: 16_000,
            },
            Case {
                name: "44.1 kHz second",
                rate: 44_100,
                frames: 44_100,
                want: 16_000,
            },
            Case {
                name: "48 kHz rounds up rather than dropping a sample",
                rate: 48_000,
                frames: 1_024,
                want: 342,
            },
            Case {
                name: "shorter than one chunk still comes out",
                rate: 48_000,
                frames: 100,
                want: 34,
            },
            Case {
                name: "16 kHz passes through",
                rate: 16_000,
                frames: 12_345,
                want: 12_345,
            },
            Case {
                name: "8 kHz upsamples",
                rate: 8_000,
                frames: 4_000,
                want: 8_000,
            },
            Case {
                name: "96 kHz downsamples",
                rate: 96_000,
                frames: 96_000,
                want: 16_000,
            },
            Case {
                name: "nothing in, nothing out",
                rate: 48_000,
                frames: 0,
                want: 0,
            },
        ];
        for tc in cases {
            let got = resample(tc.rate, &vec![0.1; tc.frames]);
            assert_eq!(got.len(), tc.want, "{}", tc.name);
        }
    }

    #[test]
    fn output_is_aligned_with_input_including_the_tail_aud_7() {
        let cases = [("48 kHz", 48_000), ("44.1 kHz", 44_100)];
        for (name, rate) in cases {
            let frames = rate as usize / 2;
            let got = resample(rate, &sine(rate, 440.0, frames));
            let want = sine(16_000, 440.0, got.len());
            // skip the edges, where the abrupt start and end ring
            let edge = 64;
            let worst = got[edge..got.len() - edge]
                .iter()
                .zip(&want[edge..want.len() - edge])
                .map(|(g, w)| (g - w).abs())
                .fold(0.0_f32, f32::max);
            // a one-sample slip at 440 Hz would err by about 0.086; the 44.1 kHz
            // pair sits a fifth of a sample off (11 µs), about 0.016
            assert!(worst < 0.03, "{name}: worst error {worst}");
            // the tail flush keeps the last few milliseconds of signal
            let tail = &got[got.len() - edge..got.len() - 8];
            let tail_peak = tail.iter().fold(0.0_f32, |p, s| p.max(s.abs()));
            assert!(tail_peak > 0.3, "{name}: tail peak {tail_peak}");
        }
    }

    #[test]
    fn flush_resets_for_the_next_stream() {
        let mut resampler = Resampler::new(48_000).expect("resampler");
        for round in 0..2 {
            let mut out = Vec::new();
            resampler.process(&[0.2; 4_800], &mut out).expect("process");
            resampler.flush(&mut out).expect("flush");
            assert_eq!(out.len(), 1_600, "round {round}");
        }
    }

    #[test]
    fn a_zero_rate_cannot_build_a_converter() {
        assert!(matches!(
            Resampler::new(0),
            Err(AudioError::ConverterUnavailable)
        ));
    }

    #[test]
    fn process_error_subtracts_dropped_samples_from_fed() {
        let mut resampler = Resampler::new(48_000).expect("resampler");
        let chunk_len = 1_024;
        let mut out = Vec::new();
        resampler
            .process(&vec![0.1; chunk_len + 100], &mut out)
            .expect("initial chunk");
        let first = out.len();
        assert!(first > 0);

        resampler
            .process(&vec![0.1; chunk_len], &mut out)
            .expect("next chunk");
        resampler.flush(&mut out).expect("flush");
        let want = ((chunk_len * 2 + 100) as f64 * 16_000.0 / 48_000.0).ceil() as usize;
        assert_eq!(out.len(), want);
        assert!(out.len() > first);
    }
}
