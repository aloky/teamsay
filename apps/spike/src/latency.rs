//! Mouth-to-ear latency by acoustic loopback.
//!
//! The speaker must be audible to the microphone (headset earcup held to its mic,
//! or speakers next to the mic). One trial:
//!
//! 1. Wait for quiet, open the transmit gate, play a click directly on the speaker.
//! 2. The mic hears the click at `t1` (direct path).
//! 3. That captured click travels the whole voice path (resample, Opus, network,
//!    jitter buffer, decode, mix) and plays on the speaker again; the mic hears it at
//!    `t2`.
//! 4. `t2 − t1` is one pass mouth → ear: input device + pipeline + network + output
//!    device + air. Both times come from the microphone's sample clock, so no clock
//!    pairing is involved.
//!
//! The acoustic path attenuates, so the receive gain is set from the direct click's
//! level to bring the echo back to a detectable level. The gate closes as soon as the
//! echo is detected, so the loop cannot ring on.

use teamsay_audio::SAMPLE_RATE;

const RATE: u64 = SAMPLE_RATE as u64;
const fn ms(v: u64) -> u64 {
    v * RATE / 1000
}

/// Quiet needed before a trial starts.
const QUIET_BEFORE: u64 = ms(800);
/// Noise-floor calibration at start.
const CALIBRATE: u64 = ms(1000);
/// Window after `t1` over which the direct click's peak is measured.
const PEAK_WINDOW: u64 = ms(15);
/// Continuous quiet after the direct click before the echo detector arms.
const TAIL_QUIET: u64 = ms(20);
/// Give up on a stage after this long.
const STAGE_TIMEOUT: u64 = ms(1500);
/// Pause after a trial, so stray echoes die out.
const COOLDOWN: u64 = ms(1500);
/// Level the echo is normalised to via receive gain.
const TARGET_LEVEL: f32 = 0.5;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    /// Noise floor measured; detection threshold chosen.
    Calibrated { noise_peak: f32, threshold: f32 },
    /// Open the transmit gate and play the click.
    StartTrial,
    /// Direct click heard; set the receive gain to this.
    DirectHeard { gain: f32 },
    /// Echo heard: one mouth-to-ear pass took this long. Close the gate.
    Measured { ms: f64 },
    /// No click heard (speaker not audible to the mic, or too quiet). Close the gate.
    NoDirect,
    /// Direct click heard, echo not. Close the gate.
    NoEcho,
}

#[derive(Debug, Clone, Copy)]
enum State {
    Calibrating {
        until: u64,
        peak: f32,
    },
    Quiet {
        since: u64,
    },
    WaitDirect {
        deadline: u64,
    },
    Direct {
        t1: u64,
        peak: f32,
        quiet_since: Option<u64>,
        gain_sent: bool,
    },
    Armed {
        t1: u64,
    },
    Cooldown {
        until: u64,
    },
}

pub struct Detector {
    state: State,
    threshold: Option<f32>,
}

impl Detector {
    /// `threshold`: fixed detection level, or `None` to derive it from the noise floor.
    pub fn new(threshold: Option<f32>) -> Self {
        Self {
            state: State::Calibrating {
                until: CALIBRATE,
                peak: 0.0,
            },
            threshold,
        }
    }

    /// Feeds one frame whose first sample is at `position` (48 kHz samples).
    pub fn feed(&mut self, frame: &[f32], position: u64, emit: &mut impl FnMut(Event)) {
        for (i, &s) in frame.iter().enumerate() {
            self.sample(s.abs(), position + i as u64, emit);
        }
    }

    fn sample(&mut self, a: f32, pos: u64, emit: &mut impl FnMut(Event)) {
        let thr = self.threshold.unwrap_or(f32::INFINITY);
        self.state = match self.state {
            State::Calibrating { until, peak } => {
                let peak = peak.max(a);
                if pos < until {
                    State::Calibrating { until, peak }
                } else {
                    let threshold = self.threshold.unwrap_or((peak * 4.0).max(0.01));
                    self.threshold = Some(threshold);
                    emit(Event::Calibrated {
                        noise_peak: peak,
                        threshold,
                    });
                    State::Quiet { since: pos }
                }
            }
            State::Quiet { since } => {
                if a > thr {
                    State::Quiet { since: pos }
                } else if pos - since >= QUIET_BEFORE {
                    emit(Event::StartTrial);
                    State::WaitDirect {
                        deadline: pos + STAGE_TIMEOUT,
                    }
                } else {
                    State::Quiet { since }
                }
            }
            State::WaitDirect { deadline } => {
                if a > thr {
                    State::Direct {
                        t1: pos,
                        peak: a,
                        quiet_since: None,
                        gain_sent: false,
                    }
                } else if pos > deadline {
                    emit(Event::NoDirect);
                    State::Cooldown {
                        until: pos + COOLDOWN,
                    }
                } else {
                    State::WaitDirect { deadline }
                }
            }
            State::Direct {
                t1,
                mut peak,
                quiet_since,
                mut gain_sent,
            } => {
                if pos < t1 + PEAK_WINDOW {
                    peak = peak.max(a);
                } else if !gain_sent {
                    gain_sent = true;
                    emit(Event::DirectHeard {
                        gain: (TARGET_LEVEL / peak).clamp(1.0, 100.0),
                    });
                }
                let quiet_since = if a > thr {
                    None
                } else {
                    quiet_since.or(Some(pos))
                };
                match quiet_since {
                    _ if pos > t1 + STAGE_TIMEOUT => {
                        emit(Event::NoEcho);
                        State::Cooldown {
                            until: pos + COOLDOWN,
                        }
                    }
                    Some(q) if gain_sent && pos - q >= TAIL_QUIET => State::Armed { t1 },
                    _ => State::Direct {
                        t1,
                        peak,
                        quiet_since,
                        gain_sent,
                    },
                }
            }
            State::Armed { t1 } => {
                if a > thr {
                    emit(Event::Measured {
                        ms: (pos - t1) as f64 * 1000.0 / RATE as f64,
                    });
                    State::Cooldown {
                        until: pos + COOLDOWN,
                    }
                } else if pos > t1 + STAGE_TIMEOUT {
                    emit(Event::NoEcho);
                    State::Cooldown {
                        until: pos + COOLDOWN,
                    }
                } else {
                    State::Armed { t1 }
                }
            }
            State::Cooldown { until } => {
                if pos >= until {
                    State::Quiet { since: pos }
                } else {
                    State::Cooldown { until }
                }
            }
        };
    }
}

/// min / p50 / p95 / max of measured latencies.
pub fn summary(values: &[f64]) -> Option<(f64, f64, f64, f64)> {
    if values.is_empty() {
        return None;
    }
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    let pct = |p: f64| v[((v.len() - 1) as f64 * p).round() as usize];
    Some((v[0], pct(0.5), pct(0.95), v[v.len() - 1]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use teamsay_audio::FRAME;

    /// Simulates the room: after `StartTrial` a click appears in the mic after
    /// `direct_ms`, and again `loop_ms` later at `echo_level` × the receive gain.
    fn simulate(direct_ms: u64, loop_ms: u64, echo_level: f32, trials: usize) -> Vec<Event> {
        let mut det = Detector::new(None);
        let mut events = Vec::new();
        let mut clicks: Vec<(u64, f32)> = Vec::new(); // (start, level) pending in the mic
        let mut echo_at = 0u64;
        let mut pos = 0u64;
        let mut frame = [0.0f32; FRAME];
        let noise = 0.002;
        while events
            .iter()
            .filter(|e| matches!(e, Event::Measured { .. } | Event::NoEcho | Event::NoDirect))
            .count()
            < trials
        {
            for (i, s) in frame.iter_mut().enumerate() {
                let p = pos + i as u64;
                *s = if p.is_multiple_of(7) {
                    noise
                } else {
                    -noise / 2.0
                };
                for &(start, level) in &clicks {
                    if p >= start && p < start + ms(5) {
                        *s += level * if (p - start) % 24 < 12 { 1.0 } else { -1.0 };
                    }
                }
            }
            let mut new = Vec::new();
            det.feed(&frame, pos, &mut |e| new.push(e));
            for e in new {
                match e {
                    Event::StartTrial => {
                        let t1 = pos + FRAME as u64 + ms(direct_ms);
                        clicks.push((t1, 0.05));
                        echo_at = t1 + ms(loop_ms);
                    }
                    // The echo comes back amplified by the gain chosen from the direct click.
                    Event::DirectHeard { gain } => clicks.push((echo_at, echo_level * gain)),
                    _ => {}
                }
                events.push(e);
            }
            pos += FRAME as u64;
            clicks.retain(|&(start, _)| start + ms(5) > pos);
        }
        events
    }

    #[test]
    fn measures_the_loop_delay() {
        let events = simulate(30, 110, 0.05, 3);
        assert!(matches!(events[0], Event::Calibrated { .. }));
        let measured: Vec<f64> = events
            .iter()
            .filter_map(|e| match e {
                Event::Measured { ms } => Some(*ms),
                _ => None,
            })
            .collect();
        assert_eq!(measured.len(), 3, "{events:?}");
        for m in measured {
            assert!((m - 110.0).abs() < 1.0, "{m}");
        }
        // Direct click at ~0.05 (plus noise) → gain ~10 to bring the echo to 0.5.
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::DirectHeard { gain } if (9.0..=10.5).contains(gain)))
        );
    }

    #[test]
    fn reports_missing_echo_and_missing_click() {
        let events = simulate(30, 110, 0.0, 1);
        assert!(events.contains(&Event::NoEcho), "{events:?}");

        let mut det = Detector::new(Some(0.1));
        let mut events = Vec::new();
        let silent = [0.0f32; FRAME];
        for i in 0..400u64 {
            det.feed(&silent, i * FRAME as u64, &mut |e| events.push(e));
        }
        assert!(events.contains(&Event::NoDirect), "{events:?}");
    }

    #[test]
    fn summary_percentiles() {
        assert_eq!(summary(&[]), None);
        let v: Vec<f64> = (1..=20).map(f64::from).collect();
        assert_eq!(summary(&v), Some((1.0, 11.0, 19.0, 20.0)));
    }
}
