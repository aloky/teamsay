//! Device-rate mono → 48 kHz frames of exactly [`FRAME`] samples, and back.

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};

use crate::{AudioError, FRAME, SAMPLE_RATE};

/// Produces one 20 ms, 48 kHz frame per call from a varying number of input samples.
/// At 48 kHz input it is a plain copy.
pub struct FrameResampler {
    inner: Option<Fft<f32>>,
    input: Vec<f32>,
}

impl FrameResampler {
    pub fn new(input_rate: u32) -> Result<Self, AudioError> {
        let inner = if input_rate == SAMPLE_RATE {
            None
        } else {
            Some(
                Fft::<f32>::new(
                    input_rate as usize,
                    SAMPLE_RATE as usize,
                    FRAME,
                    1,
                    FixedSync::Output,
                )
                .map_err(|e| AudioError::Resampler(e.to_string()))?,
            )
        };
        let cap = inner.as_ref().map_or(FRAME, |r| r.input_frames_max());
        Ok(Self {
            inner,
            input: vec![0.0; cap],
        })
    }

    /// Input samples the next [`process`](Self::process) call needs.
    pub fn input_needed(&self) -> usize {
        self.inner.as_ref().map_or(FRAME, |r| r.input_frames_next())
    }

    /// Buffer to fill with exactly [`input_needed`](Self::input_needed) samples.
    pub fn input_buffer(&mut self) -> &mut [f32] {
        let n = self.input_needed();
        &mut self.input[..n]
    }

    /// Converts the filled input buffer into `out` (one frame).
    pub fn process(&mut self, out: &mut [f32; FRAME]) -> Result<(), AudioError> {
        let Some(r) = self.inner.as_mut() else {
            out.copy_from_slice(&self.input[..FRAME]);
            return Ok(());
        };
        let n = r.input_frames_next();
        let input = InterleavedSlice::new(&self.input[..n], 1, n)
            .map_err(|e| AudioError::Resampler(e.to_string()))?;
        let mut output = InterleavedSlice::new_mut(&mut out[..], 1, FRAME)
            .map_err(|e| AudioError::Resampler(e.to_string()))?;
        r.process_into_buffer(&input, &mut output, None)
            .map_err(|e| AudioError::Resampler(e.to_string()))?;
        Ok(())
    }
}

/// The way back: 48 kHz frames → mono at the rate of the output device.
/// At 48 kHz it is a plain copy.
pub struct OutputResampler {
    inner: Option<Fft<f32>>,
    output: Vec<f32>,
}

impl OutputResampler {
    pub fn new(output_rate: u32) -> Result<Self, AudioError> {
        let inner = if output_rate == SAMPLE_RATE {
            None
        } else {
            Some(
                Fft::<f32>::new(
                    SAMPLE_RATE as usize,
                    output_rate as usize,
                    FRAME,
                    1,
                    FixedSync::Input,
                )
                .map_err(|e| AudioError::Resampler(e.to_string()))?,
            )
        };
        let cap = inner.as_ref().map_or(FRAME, |r| r.output_frames_max());
        Ok(Self {
            inner,
            output: vec![0.0; cap],
        })
    }

    /// Converts one frame; the result is about 20 ms long.
    pub fn process(&mut self, frame: &[f32; FRAME]) -> Result<&[f32], AudioError> {
        let Some(r) = self.inner.as_mut() else {
            self.output.copy_from_slice(frame);
            return Ok(&self.output);
        };
        let cap = self.output.len();
        let input = InterleavedSlice::new(&frame[..], 1, FRAME)
            .map_err(|e| AudioError::Resampler(e.to_string()))?;
        let mut output = InterleavedSlice::new_mut(&mut self.output[..], 1, cap)
            .map_err(|e| AudioError::Resampler(e.to_string()))?;
        let (_, n) = r
            .process_into_buffer(&input, &mut output, None)
            .map_err(|e| AudioError::Resampler(e.to_string()))?;
        Ok(&self.output[..n])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_keeps_length_pitch_and_level() {
        for rate in [
            8_000, 16_000, 24_000, 44_100, 48_000, 88_200, 96_000, 192_000,
        ] {
            let mut r = OutputResampler::new(rate).unwrap();
            let mut out = Vec::new();
            for f in 0..50 {
                let frame = std::array::from_fn(|i| {
                    let t = (f * FRAME + i) as f32 / SAMPLE_RATE as f32;
                    (2.0 * std::f32::consts::PI * 440.0 * t).sin() * 0.5
                });
                out.extend_from_slice(r.process(&frame).unwrap());
            }
            let frame = rate as usize / 50;
            assert!(
                out.len().abs_diff(rate as usize) <= frame,
                "{rate}: {}",
                out.len()
            );
            let steady = &out[4 * frame..];
            let peak = steady.iter().fold(0.0f32, |m, s| m.max(s.abs()));
            assert!((0.45..=0.55).contains(&peak), "{rate}: peak {peak}");
            let crossings = steady
                .windows(2)
                .filter(|w| w[0] < 0.0 && w[1] >= 0.0)
                .count();
            let expected = 440.0 * steady.len() as f32 / rate as f32;
            assert!(
                (crossings as f32 - expected).abs() <= 3.0,
                "{rate}: {crossings} vs {expected}"
            );
        }
    }

    /// Feeds `seconds` of a sine at `rate` and returns the 48 kHz output.
    fn run(rate: u32, freq: f32, seconds: f32) -> Vec<f32> {
        let mut r = FrameResampler::new(rate).unwrap();
        let total = (rate as f32 * seconds) as usize;
        let mut t = 0usize;
        let mut out = Vec::new();
        let mut frame = [0.0; FRAME];
        while t + r.input_needed() <= total {
            for s in r.input_buffer() {
                *s = (2.0 * std::f32::consts::PI * freq * t as f32 / rate as f32).sin() * 0.5;
                t += 1;
            }
            r.process(&mut frame).unwrap();
            out.extend_from_slice(&frame);
        }
        out
    }

    #[test]
    fn passthrough_at_48k() {
        let out = run(48_000, 1000.0, 0.1);
        assert_eq!(out.len(), 5 * FRAME);
        assert!(
            (out[12] - (2.0 * std::f32::consts::PI * 1000.0 * 12.0 / 48_000.0).sin() * 0.5).abs()
                < 1e-6
        );
    }

    #[test]
    fn upsamples_16k_and_keeps_rate_and_level() {
        let seconds = 1.0;
        let out = run(16_000, 440.0, seconds);
        // One second in → about one second out, in whole frames.
        assert!(
            (out.len() as f32 - 48_000.0 * seconds).abs() <= 2.0 * FRAME as f32,
            "{}",
            out.len()
        );
        // Skip the resampler start-up delay, then check the 440 Hz sine survives:
        // level ~0.5 peak and ~440 zero crossings per second.
        let steady = &out[4 * FRAME..];
        let peak = steady.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!((0.45..=0.55).contains(&peak), "peak {peak}");
        let crossings = steady
            .windows(2)
            .filter(|w| w[0] < 0.0 && w[1] >= 0.0)
            .count();
        let expected = 440.0 * steady.len() as f32 / 48_000.0;
        assert!(
            (crossings as f32 - expected).abs() <= 3.0,
            "{crossings} vs {expected}"
        );
    }

    #[test]
    fn handles_44_1k() {
        let out = run(44_100, 1000.0, 0.5);
        assert!(out.len() >= 20 * FRAME);
    }
}
