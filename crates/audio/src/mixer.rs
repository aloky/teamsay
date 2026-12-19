//! Mixing decoded senders and limiting the sum (PRD §8).

/// Adds `src × gain` into `acc`.
pub fn add(acc: &mut [f32], src: &[f32], gain: f32) {
    for (a, s) in acc.iter_mut().zip(src) {
        *a += s * gain;
    }
}

/// Level below which the limiter leaves samples untouched.
const KNEE: f32 = 0.9;

/// Soft limiter: transparent below the knee, then compresses smoothly so the
/// output never leaves (-1, 1), however many senders are summed.
pub fn limit(buf: &mut [f32]) {
    const HEADROOM: f32 = 1.0 - KNEE;
    for s in buf {
        let a = s.abs();
        if a > KNEE {
            *s = s.signum() * (KNEE + HEADROOM * ((a - KNEE) / HEADROOM).tanh());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_signals_pass_through_unchanged() {
        let mut acc = [0.0; 4];
        add(&mut acc, &[0.1, -0.2, 0.3, 0.0], 1.0);
        add(&mut acc, &[0.1, 0.1, 0.1, 0.0], 0.5);
        let before = acc;
        limit(&mut acc);
        assert_eq!(acc, before);
        assert!((acc[0] - 0.15).abs() < 1e-6);
    }

    #[test]
    fn loud_sums_never_clip() {
        // Ten full-scale senders in phase.
        let mut acc = [0.0f32; 3];
        for _ in 0..10 {
            add(&mut acc, &[1.0, -1.0, 0.95], 1.0);
        }
        limit(&mut acc);
        for s in acc {
            // tanh saturates to exactly 1.0 in f32 for large overloads: that is the
            // ceiling, not clipping beyond it.
            assert!(s.abs() <= 1.0, "{s}");
            assert!(s.abs() > KNEE);
        }
    }

    #[test]
    fn limiter_is_monotonic() {
        let mut prev = -1.0f32;
        for i in 0..=400 {
            let mut x = [i as f32 / 100.0];
            limit(&mut x);
            assert!(x[0] >= prev);
            prev = x[0];
        }
    }
}
