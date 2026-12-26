//! When to start the audio again after its device was lost (ADR-0028).

use std::time::{Duration, Instant};

/// A Bluetooth headset changes its rate more than once: let it finish.
const FIRST: Duration = Duration::from_millis(500);
/// Doubled with every try up to 16 seconds.
const DOUBLED: u32 = 5;
/// Running this long, the next loss is a new story.
const WELL: Duration = Duration::from_secs(30);

#[derive(Debug, Default)]
pub struct Revival {
    tries: u32,
    at: Option<Instant>,
    well_since: Option<Instant>,
    /// The user has been told that there is no audio.
    pub told: bool,
}

impl Revival {
    /// Whether to start the audio now. To be asked regularly.
    pub fn due(&mut self, running: bool, now: Instant) -> bool {
        if running {
            self.at = None;
            let since = *self.well_since.get_or_insert(now);
            if now.saturating_duration_since(since) >= WELL {
                self.tries = 0;
            }
            return false;
        }
        self.well_since = None;
        let wait = FIRST * 2u32.pow(self.tries.min(DOUBLED));
        if now < *self.at.get_or_insert(now + wait) {
            return false;
        }
        self.at = None;
        self.tries += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Seconds at which it is due within `seconds`; `running` tells the state at a time.
    fn dues(
        r: &mut Revival,
        start: Instant,
        seconds: u64,
        running: impl Fn(f32) -> bool,
    ) -> Vec<f32> {
        (0..seconds * 10)
            .map(|i| Duration::from_millis(i * 100))
            .filter(|&t| r.due(running(t.as_secs_f32()), start + t))
            .map(|t| t.as_secs_f32())
            .collect()
    }

    #[test]
    fn tries_less_and_less_often_but_never_gives_up() {
        let at = dues(&mut Revival::default(), Instant::now(), 120, |_| false);
        assert!((0.4..0.7).contains(&at[0]), "{at:?}");
        assert!(at.windows(2).all(|w| w[1] - w[0] < 16.5), "{at:?}");
        assert!((8..=11).contains(&at.len()), "{at:?}");
    }

    #[test]
    fn a_device_lost_again_and_again_does_not_start_a_storm() {
        // Every start works for a second only.
        let mut r = Revival::default();
        let start = Instant::now();
        let mut lost_at = 0.0;
        let mut starts = 0;
        for i in 0..1200u64 {
            let t = i as f32 / 10.0;
            if r.due(t < lost_at, start + Duration::from_millis(i * 100)) {
                starts += 1;
                lost_at = t + 1.0;
            }
        }
        assert!((5..=12).contains(&starts), "{starts}");
    }

    #[test]
    fn is_quick_again_after_running_well() {
        let mut r = Revival::default();
        let start = Instant::now();
        dues(&mut r, start, 60, |_| false);
        let start = start + Duration::from_secs(60);
        let at = dues(&mut r, start, 42, |t| t < 40.0);
        assert!((40.4..40.7).contains(&at[0]), "{at:?}");
    }
}
