//! Echo cancellation: takes what the speakers play out of what the microphone hears. AEC3 of
//! WebRTC, the one in browsers, in Rust (ADR-0027).

use sonora::config::EchoCanceller as Aec3;
use sonora::{AudioProcessing, Config, StreamConfig};

use crate::{FRAME, SAMPLE_RATE};

/// It takes 10 ms at a time.
const PART: usize = SAMPLE_RATE as usize / 100;
const _: () = assert!(FRAME.is_multiple_of(PART));

/// Delays the sound by 9 ms. Finds out by itself how much later the echo comes.
pub struct EchoCanceller {
    apm: AudioProcessing,
}

impl Default for EchoCanceller {
    fn default() -> Self {
        let mono = StreamConfig::new(SAMPLE_RATE, 1);
        let config = Config {
            echo_canceller: Some(Aec3::default()),
            ..Config::default()
        };
        Self {
            apm: AudioProcessing::builder()
                .config(config)
                .capture_config(mono)
                .render_config(mono)
                .build(),
        }
    }
}

impl EchoCanceller {
    /// Goes to the speakers now or a little later.
    pub fn played(&mut self, frame: &[f32; FRAME]) {
        let mut unused = [0.0f32; PART];
        for part in frame.as_chunks::<PART>().0 {
            // Fails only for other sizes than those above.
            let _ = self.apm.process_render_f32(&[part], &mut [&mut unused]);
        }
    }

    /// Comes from the microphone.
    pub fn process(&mut self, frame: &mut [f32; FRAME]) {
        let mut input = [0.0f32; PART];
        for part in frame.as_chunks_mut::<PART>().0 {
            input.copy_from_slice(part);
            if self
                .apm
                .process_capture_f32(&[&input], &mut [part])
                .is_err()
            {
                part.copy_from_slice(&input);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A vowel said again and again, with a pitch that wanders.
    fn said(i: usize, pitch: f32) -> f32 {
        let t = i as f32 / SAMPLE_RATE as f32;
        let loud = (t * 4.0 * std::f32::consts::PI).sin().max(0.0);
        let phase = pitch * t + 1.5 * (t * 3.0).sin();
        let tone: f32 = (1..30)
            .map(|h| {
                let f = pitch * h as f32;
                let formant = |at: f32, wide: f32| (-((f - at) / wide).powi(2)).exp();
                let part = formant(700.0, 150.0) + 0.6 * formant(1200.0, 200.0) + 0.05;
                part * (phase * h as f32 * std::f32::consts::TAU).sin()
            })
            .sum();
        0.05 * loud * tone
    }

    #[test]
    fn an_echo_is_taken_away_and_a_voice_is_not() {
        let mut aec = EchoCanceller::default();
        // The echo comes 90 ms later, and once more from the wall.
        let echo = |i: usize| {
            let from = |ms: usize| i.checked_sub(ms * 48).map_or(0.0, |i| said(i, 110.0));
            0.5 * from(90) + 0.2 * from(113)
        };
        let sum = |f: &[f32]| f.iter().map(|s| s * s).sum::<f32>();
        let (mut before, mut after) = (0.0, 0.0);
        for n in 0..250 {
            aec.played(&std::array::from_fn(|i| said(n * FRAME + i, 110.0)));
            let mut frame: [f32; FRAME] = std::array::from_fn(|i| echo(n * FRAME + i));
            if n >= 100 {
                before += sum(&frame);
            }
            aec.process(&mut frame);
            if n >= 100 {
                after += sum(&frame);
            }
        }
        assert!(after < before / 100.0, "{before} -> {after}");

        // Now the others are silent and the user talks.
        let (mut before, mut after) = (0.0, 0.0);
        for n in 0..150 {
            aec.played(&[0.0; FRAME]);
            let mut frame: [f32; FRAME] = std::array::from_fn(|i| said(n * FRAME + i, 170.0));
            if n >= 50 {
                before += sum(&frame);
            }
            aec.process(&mut frame);
            if n >= 50 {
                after += sum(&frame);
            }
        }
        assert!(after > before / 2.0, "{before} -> {after}");
    }
}
