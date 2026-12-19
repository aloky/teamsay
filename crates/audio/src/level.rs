//! Signal level for the microphone meter.

/// Peak level of `samples` in dBFS; `-inf`-like floor at -100 dB for silence.
pub fn peak_dbfs(samples: &[f32]) -> f32 {
    let peak = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    if peak <= 1e-5 {
        -100.0
    } else {
        20.0 * peak.log10()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels() {
        assert_eq!(peak_dbfs(&[0.0; 10]), -100.0);
        assert!((peak_dbfs(&[1.0, -0.2]) - 0.0).abs() < 1e-6);
        assert!((peak_dbfs(&[0.5]) + 6.0206).abs() < 1e-3);
    }
}
