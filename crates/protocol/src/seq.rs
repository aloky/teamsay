//! Wrapping-aware comparison of `u32` counters (sequence numbers, 48 kHz timestamps).
//!
//! Both counters wrap: at 50 frames/s a `u32` sequence wraps after ~2.7 years,
//! but a 48 kHz timestamp wraps after ~24.8 hours, so wrap handling is mandatory.

/// Signed distance from `b` to `a`, assuming they are less than 2^31 apart.
/// Positive when `a` is newer than `b`.
#[inline]
pub fn distance(a: u32, b: u32) -> i32 {
    a.wrapping_sub(b) as i32
}

/// `true` when `a` comes strictly after `b` in wrapping order.
#[inline]
pub fn is_newer(a: u32, b: u32) -> bool {
    distance(a, b) > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_order() {
        assert!(is_newer(2, 1));
        assert!(!is_newer(1, 2));
        assert!(!is_newer(5, 5));
        assert_eq!(distance(10, 7), 3);
        assert_eq!(distance(7, 10), -3);
    }

    #[test]
    fn across_wrap() {
        assert!(is_newer(0, u32::MAX));
        assert!(is_newer(3, u32::MAX - 2));
        assert!(!is_newer(u32::MAX, 0));
        assert_eq!(distance(1, u32::MAX), 2);
        assert_eq!(distance(u32::MAX, 1), -2);
    }

    #[test]
    fn timestamp_wraps_after_one_day() {
        let near_wrap = u32::MAX - 959;
        let next = near_wrap.wrapping_add(crate::FRAME_SAMPLES);
        assert_eq!(next, 0);
        assert_eq!(distance(next, near_wrap), crate::FRAME_SAMPLES as i32);
    }
}
