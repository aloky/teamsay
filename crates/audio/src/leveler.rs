//! Plays everybody about equally loud, whatever their microphone.

use crate::FRAME;

/// How loud a voice should be, dBFS (RMS of a frame in the middle of a word).
const TARGET: f32 = -23.0;
/// Never changed by more than this, dB.
const MOST: f32 = 12.0;
/// Quieter frames are pauses or noise and say nothing about the voice.
const QUIET: f32 = -52.0;
/// So far below the voice is a pause between words, dB.
const PAUSE: f32 = 12.0;
/// Frames of speech after which the voice is known (one second).
const KNOWN: u32 = 50;

/// The gain for one sender.
#[derive(Debug, Default)]
pub struct Leveler {
    /// How loud the voice is, dBFS.
    voice: f32,
    /// Frames of speech so far, up to `KNOWN`.
    heard: u32,
    /// dB, at the end of the last frame.
    gain: f32,
}

impl Leveler {
    /// Changes the frame; without `on` slowly back to how it was sent.
    pub fn process(&mut self, frame: &mut [f32; FRAME], on: bool) {
        let power = frame.iter().map(|s| s * s).sum::<f32>() / FRAME as f32;
        let loud = 10.0 * (power + 1e-10).log10();
        if loud > QUIET && (self.heard == 0 || loud > self.voice - PAUSE) {
            self.heard = (self.heard + 1).min(KNOWN);
            // The mean of the beginning, then slowly along.
            let part = 1.0 / self.heard as f32;
            self.voice += (loud - self.voice) * part;
        }
        let wanted = if on && self.heard > 0 {
            // At first a little: one word is not the whole voice.
            let sure = self.heard as f32 / KNOWN as f32;
            (TARGET - self.voice).clamp(-MOST, MOST) * sure
        } else {
            0.0
        };
        // Up slowly, down at once: too loud is worse than too quiet.
        let step = (wanted - self.gain).clamp(-1.5, 0.3);
        let factor = |db: f32| 10.0f32.powf(db / 20.0);
        let (from, to) = (factor(self.gain), factor(self.gain + step));
        self.gain += step;
        if from == 1.0 && to == 1.0 {
            return;
        }
        for (i, s) in frame.iter_mut().enumerate() {
            *s *= from + (to - from) * i as f32 / FRAME as f32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Words of a tone this loud, with pauses; returns how loud the last second is played.
    fn played(leveler: &mut Leveler, amplitude: f32, seconds: usize, on: bool) -> f32 {
        let (mut sum, mut n) = (0.0, 0);
        for k in 0..seconds * 50 {
            let talks = k % 25 < 18;
            let a = if talks { amplitude } else { 0.0005 };
            let mut frame: [f32; FRAME] =
                std::array::from_fn(|i| a * (i as f32 * 0.02 * std::f32::consts::TAU).sin());
            leveler.process(&mut frame, on);
            assert!(frame.iter().all(|s| s.is_finite()));
            if talks && k >= (seconds - 1) * 50 {
                sum += frame.iter().map(|s| s * s).sum::<f32>();
                n += FRAME;
            }
        }
        10.0 * (sum / n as f32).log10()
    }

    #[test]
    fn quiet_and_loud_people_come_closer_together() {
        // RMS -36 and -9 dBFS.
        let quiet = played(&mut Leveler::default(), 0.022, 8, true);
        let loud = played(&mut Leveler::default(), 0.5, 8, true);
        assert!((quiet - -24.3).abs() < 1.0, "{quiet}");
        assert!((loud - -21.0).abs() < 1.0, "{loud}");
        // Somebody at the right volume stays there.
        let fine = played(&mut Leveler::default(), 0.1, 8, true);
        assert!((fine - TARGET).abs() < 0.5, "{fine}");
    }

    #[test]
    fn noise_is_not_made_louder_and_off_changes_nothing() {
        let noise = played(&mut Leveler::default(), 0.002, 5, true);
        assert!((noise - -57.0).abs() < 0.5, "{noise}");
        let mut l = Leveler::default();
        played(&mut l, 0.022, 8, true);
        let off = played(&mut l, 0.022, 8, false);
        assert!((off - -36.2).abs() < 0.5, "{off}");
    }
}
