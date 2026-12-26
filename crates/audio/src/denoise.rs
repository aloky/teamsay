//! Noise suppression with RNNoise, a small neural network that runs on this computer.

use nnnoiseless::DenoiseState;

use crate::FRAME;

/// RNNoise takes 10 ms at a time.
const PART: usize = DenoiseState::FRAME_SIZE;
const _: () = assert!(FRAME.is_multiple_of(PART));
/// It wants samples as large as 16-bit ones.
const SCALE: f32 = 32768.0;

/// Leaves the voice and takes away what is around it: fans, keyboards, the street.
/// Delays the sound by 10 ms.
pub struct Denoiser {
    state: Box<DenoiseState<'static>>,
}

impl Default for Denoiser {
    fn default() -> Self {
        Self {
            state: DenoiseState::new(),
        }
    }
}

impl Denoiser {
    /// Returns how likely it is that somebody talks, 0 to 1.
    pub fn process(&mut self, frame: &mut [f32; FRAME]) -> f32 {
        let mut input = [0.0f32; PART];
        let mut voice = 0.0f32;
        for part in frame.as_chunks_mut::<PART>().0 {
            for (i, s) in input.iter_mut().zip(part.iter()) {
                *i = s * SCALE;
            }
            voice = voice.max(self.state.process_frame(part, &input));
            for s in part {
                *s /= SCALE;
            }
        }
        voice
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Loudness of the last two of three seconds, before and after.
    fn through(mut sound: impl FnMut(usize) -> f32) -> (f32, f32) {
        let mut d = Denoiser::default();
        let (mut before, mut after) = (0.0f32, 0.0f32);
        for n in 0..150 {
            let mut frame: [f32; FRAME] = std::array::from_fn(|i| sound(n * FRAME + i));
            let sum = |f: &[f32]| f.iter().map(|s| s * s).sum::<f32>();
            if n >= 50 {
                before += sum(&frame);
            }
            d.process(&mut frame);
            if n >= 50 {
                after += sum(&frame);
            }
        }
        (before, after)
    }

    /// White noise, the same every time.
    fn noise() -> impl FnMut() -> f32 {
        let mut x = 0x2545_f491u32;
        move || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as f32 / u32::MAX as f32 * 2.0 - 1.0
        }
    }

    #[test]
    fn noise_is_taken_away_and_a_voice_is_not() {
        let mut hiss = noise();
        let (before, after) = through(|_| 0.02 * hiss());
        assert!(after < before / 10.0, "{before} -> {after}");

        // A vowel said again and again: a pitch with overtones that fades in and out.
        let mut hiss = noise();
        let (before, after) = through(|i| {
            let t = i as f32 / crate::SAMPLE_RATE as f32;
            let pitch = 120.0 + 10.0 * (t * 9.0).sin();
            let said = (t * 4.0 * std::f32::consts::PI).sin().max(0.0);
            let tone: f32 = (1..30)
                .map(|h| {
                    let f = pitch * h as f32;
                    let formant = |at: f32, wide: f32| (-((f - at) / wide).powi(2)).exp();
                    let loud = formant(700.0, 150.0) + 0.6 * formant(1200.0, 200.0) + 0.05;
                    loud * (120.0 * h as f32 * t * std::f32::consts::TAU).sin()
                })
                .sum();
            0.1 * said * tone + 0.001 * hiss()
        });
        assert!(after > before / 2.0, "{before} -> {after}");
    }
}
