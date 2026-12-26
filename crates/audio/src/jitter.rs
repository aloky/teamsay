//! Per-sender jitter buffer (PRD §8).
//!
//! One playout tick takes one 20 ms frame. The delay follows the network (ADR-0029):
//!
//! - Nothing is there when a frame is due: the buffer waits for it instead of giving it up.
//!   What comes then is played, 20 ms later for every tick waited.
//! - Every frame of the last seconds has waited longer than it had to: the caller may leave
//!   out one that is silent ([`JitterBuffer::can_skip`]).
//! - Never more than [`MOST`] frames wait: after a longer stall the oldest are left out.
//!
//! A new `stream_epoch` (the sender started a new talk spurt or stream) resets the
//! buffer, which then waits for `target` frames before playing again.

use std::time::{Duration, Instant};

use teamsay_protocol::seq;
use teamsay_protocol::voice::MAX_OPUS_PAYLOAD;

/// Slots in the reorder window: 32 × 20 ms = 640 ms.
const WINDOW: usize = 32;
/// Consecutive empty ticks after which a sender is considered silent (200 ms).
const IDLE_AFTER: u32 = 10;
/// Frames that wait at most: 120 ms.
pub const MOST: usize = 6;
/// How long every frame has to have waited before one may be left out: a frame and a
/// little for the network and the clocks.
const SPARE: Duration = Duration::from_millis(30);
/// For how many frames in a row, 5 s; more after leaving one out was a mistake, up to 1 min.
const PATIENCE: u32 = 250;
const MOST_PATIENCE: u32 = 3_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pop {
    /// Nothing to play: prebuffering or the sender is silent.
    Idle,
    /// `out` holds the frame's Opus packet.
    Frame,
    /// The frame is missing but the next one is here: `out` holds the *next*
    /// packet, decode it with FEC to rebuild this frame.
    Fec,
    /// The frame is missing: conceal it.
    Lost,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct JitterStats {
    pub late: u64,
    pub duplicate: u64,
    pub resync: u64,
    /// Left out to shorten the delay.
    pub skipped: u64,
}

struct Slot {
    seq: u32,
    filled: bool,
    came: Instant,
    data: Vec<u8>,
}

pub struct JitterBuffer {
    slots: Vec<Slot>,
    /// Frames to collect before a talk spurt starts, `least` at least.
    target: usize,
    least: usize,
    epoch: Option<u16>,
    /// Next sequence to play (or lowest seen while prebuffering).
    next: u32,
    playing: bool,
    empty_ticks: u32,
    /// Frames played since the delay last changed, and the shortest time one of them waited.
    calm: u32,
    waited: Duration,
    patience: u32,
    /// A frame was left out since the network last was late.
    shortened: bool,
    pub stats: JitterStats,
}

impl JitterBuffer {
    /// `least`: frames to collect before playout starts (≥ 1); more on a bad network.
    pub fn new(least: usize) -> Self {
        assert!((1..WINDOW).contains(&least));
        let now = Instant::now();
        Self {
            slots: (0..WINDOW)
                .map(|_| Slot {
                    seq: 0,
                    filled: false,
                    came: now,
                    data: Vec::with_capacity(MAX_OPUS_PAYLOAD),
                })
                .collect(),
            target: least,
            least,
            epoch: None,
            next: 0,
            playing: false,
            empty_ticks: 0,
            calm: 0,
            waited: Duration::MAX,
            patience: PATIENCE,
            shortened: false,
            stats: JitterStats::default(),
        }
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    fn reset(&mut self, epoch: u16, seq: u32) {
        for s in &mut self.slots {
            s.filled = false;
        }
        self.epoch = Some(epoch);
        self.next = seq;
        self.playing = false;
        self.empty_ticks = 0;
    }

    /// The delay is measured anew.
    fn watch(&mut self) {
        (self.calm, self.waited) = (0, Duration::MAX);
    }

    /// `came`: when the frame was received.
    pub fn push(&mut self, epoch: u16, seq: u32, payload: &[u8], came: Instant) {
        if self.epoch != Some(epoch) {
            // Short talk spurts have no time to leave out a frame: the next one starts sooner.
            if self.calm >= 50 && self.waited >= SPARE {
                self.target = (self.target - 1).max(self.least);
            }
            self.watch();
            self.reset(epoch, seq);
        }
        let d = seq::distance(seq, self.next);
        if d < 0 {
            if self.playing {
                self.stats.late += 1;
                return;
            }
            // Still prebuffering: an earlier frame arrived after a later one.
            if (-d) as usize >= WINDOW {
                self.stats.resync += 1;
                self.reset(epoch, seq);
            } else {
                self.next = seq;
            }
        } else if d as usize >= WINDOW {
            // Far ahead of the playout point: the stream jumped; start over.
            self.stats.resync += 1;
            self.reset(epoch, seq);
        }
        if self.playing && self.empty_ticks > 0 {
            // The network was late, not the sender silent.
            let most = MOST.max(self.least);
            self.target = (self.target + self.empty_ticks as usize).min(most);
            if std::mem::take(&mut self.shortened) {
                self.patience = (self.patience * 2).min(MOST_PATIENCE);
            }
            self.empty_ticks = 0;
            self.watch();
        }
        let slot = &mut self.slots[seq as usize % WINDOW];
        if slot.filled && slot.seq == seq {
            self.stats.duplicate += 1;
            return;
        }
        slot.seq = seq;
        slot.filled = true;
        slot.came = came;
        slot.data.clear();
        slot.data.extend_from_slice(payload);
    }

    fn has(&self, seq: u32) -> bool {
        let s = &self.slots[seq as usize % WINDOW];
        s.filled && s.seq == seq
    }

    /// Frames buffered from the playout point onwards.
    pub fn buffered(&self) -> usize {
        (0..WINDOW as u32)
            .filter(|&i| self.has(self.next.wrapping_add(i)))
            .count()
    }

    /// Every frame has waited longer than needed for a while: if the one just taken is silent,
    /// another one may be taken in its place.
    pub fn can_skip(&self) -> bool {
        let frames = (self.waited.as_millis() / SPARE.as_millis()).max(1) as u32;
        // Sooner if there is much to leave out.
        self.playing && self.waited >= SPARE && self.calm >= self.patience / frames.min(5)
    }

    /// The frame just taken is not played.
    pub fn skipped(&mut self) {
        self.stats.skipped += 1;
        self.shortened = true;
        self.target = (self.target - 1).max(self.least);
        self.watch();
    }

    /// Takes the frame for this tick. Copies packet bytes into `out` for `Frame`/`Fec`.
    pub fn pop(&mut self, out: &mut Vec<u8>, now: Instant) -> Pop {
        if !self.playing {
            if self.epoch.is_none() || self.buffered() < self.target {
                return Pop::Idle;
            }
            self.playing = true;
            self.empty_ticks = 0;
        }

        out.clear();
        let most = MOST.max(self.least);
        while self.buffered() > most {
            if self.has(self.next) {
                self.stats.skipped += 1;
            }
            self.slots[self.next as usize % WINDOW].filled = false;
            self.next = self.next.wrapping_add(1);
        }

        let cur = self.next;
        if self.has(cur) {
            self.next = cur.wrapping_add(1);
            let slot = &mut self.slots[cur as usize % WINDOW];
            slot.filled = false;
            out.extend_from_slice(&slot.data);
            let waited = now.saturating_duration_since(slot.came);
            if self.calm >= self.patience && self.waited < SPARE {
                // What was long ago does not count any more.
                self.watch();
            }
            self.waited = self.waited.min(waited);
            self.calm += 1;
            self.empty_ticks = 0;
            return Pop::Frame;
        }

        if self.buffered() == 0 {
            // It may still come: `next` stays.
            self.empty_ticks += 1;
            if self.empty_ticks >= IDLE_AFTER {
                // Sender stopped: wait for a full prebuffer before playing again.
                self.playing = false;
                return Pop::Idle;
            }
            return Pop::Lost;
        }

        self.empty_ticks = 0;
        self.next = cur.wrapping_add(1);
        let next = self.next;
        if self.has(next) {
            out.extend_from_slice(&self.slots[next as usize % WINDOW].data);
            Pop::Fec
        } else {
            Pop::Lost
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkt(seq: u32) -> Vec<u8> {
        seq.to_be_bytes().to_vec()
    }

    fn pop(jb: &mut JitterBuffer) -> (Pop, Option<u32>) {
        let mut out = Vec::new();
        let p = jb.pop(&mut out, Instant::now());
        let seq = (out.len() == 4).then(|| u32::from_be_bytes(out[..4].try_into().unwrap()));
        (p, seq)
    }

    #[test]
    fn prebuffers_then_plays_in_order() {
        let mut jb = JitterBuffer::new(2);
        assert_eq!(pop(&mut jb), (Pop::Idle, None));
        jb.push(1, 10, &pkt(10), Instant::now());
        assert_eq!(
            pop(&mut jb),
            (Pop::Idle, None),
            "waits for the target depth"
        );
        jb.push(1, 11, &pkt(11), Instant::now());
        assert_eq!(pop(&mut jb), (Pop::Frame, Some(10)));
        assert_eq!(pop(&mut jb), (Pop::Frame, Some(11)));
    }

    #[test]
    fn reorders_within_the_window() {
        let mut jb = JitterBuffer::new(2);
        jb.push(1, 6, &pkt(6), Instant::now());
        jb.push(1, 5, &pkt(5), Instant::now());
        jb.push(1, 7, &pkt(7), Instant::now());
        assert_eq!(pop(&mut jb), (Pop::Frame, Some(5)));
        assert_eq!(pop(&mut jb), (Pop::Frame, Some(6)));
        assert_eq!(pop(&mut jb), (Pop::Frame, Some(7)));
    }

    #[test]
    fn missing_frame_uses_fec_from_the_next_or_conceals() {
        let mut jb = JitterBuffer::new(1);
        jb.push(1, 0, &pkt(0), Instant::now());
        jb.push(1, 2, &pkt(2), Instant::now());
        jb.push(1, 5, &pkt(5), Instant::now());
        assert_eq!(pop(&mut jb), (Pop::Frame, Some(0)));
        assert_eq!(pop(&mut jb), (Pop::Fec, Some(2)), "1 rebuilt from 2");
        assert_eq!(pop(&mut jb), (Pop::Frame, Some(2)), "2 still played itself");
        assert_eq!(pop(&mut jb), (Pop::Lost, None), "3 and 4 missing, 5 ahead");
        assert_eq!(pop(&mut jb), (Pop::Fec, Some(5)));
        assert_eq!(pop(&mut jb), (Pop::Frame, Some(5)));
    }

    #[test]
    fn late_and_duplicate_frames_are_dropped() {
        let mut jb = JitterBuffer::new(1);
        jb.push(1, 0, &pkt(0), Instant::now());
        jb.push(1, 1, &pkt(1), Instant::now());
        jb.push(1, 1, &pkt(1), Instant::now());
        assert_eq!(jb.stats.duplicate, 1);
        assert_eq!(pop(&mut jb), (Pop::Frame, Some(0)));
        jb.push(1, 0, &pkt(0), Instant::now());
        assert_eq!(jb.stats.late, 1);
        assert_eq!(pop(&mut jb), (Pop::Frame, Some(1)));
    }

    #[test]
    fn goes_idle_after_silence_and_restarts_on_new_epoch() {
        let mut jb = JitterBuffer::new(2);
        jb.push(1, 0, &pkt(0), Instant::now());
        jb.push(1, 1, &pkt(1), Instant::now());
        pop(&mut jb);
        pop(&mut jb);
        for _ in 0..IDLE_AFTER - 1 {
            assert_eq!(pop(&mut jb).0, Pop::Lost, "short gap is concealed");
        }
        assert_eq!(pop(&mut jb).0, Pop::Idle);
        assert!(!jb.is_playing());

        // Next talk spurt: new epoch, sequence continues elsewhere; prebuffer again.
        jb.push(2, 500, &pkt(500), Instant::now());
        assert_eq!(pop(&mut jb).0, Pop::Idle);
        jb.push(2, 501, &pkt(501), Instant::now());
        assert_eq!(pop(&mut jb), (Pop::Frame, Some(500)));
    }

    #[test]
    fn works_across_sequence_wrap() {
        let mut jb = JitterBuffer::new(2);
        let start = u32::MAX - 1;
        for i in 0..4 {
            let s = start.wrapping_add(i);
            jb.push(1, s, &pkt(s), Instant::now());
        }
        for i in 0..4 {
            assert_eq!(pop(&mut jb), (Pop::Frame, Some(start.wrapping_add(i))));
        }
    }

    #[test]
    fn far_jump_resyncs() {
        let mut jb = JitterBuffer::new(1);
        jb.push(1, 0, &pkt(0), Instant::now());
        assert_eq!(pop(&mut jb), (Pop::Frame, Some(0)));
        jb.push(1, 1000, &pkt(1000), Instant::now());
        assert_eq!(jb.stats.resync, 1);
        assert_eq!(pop(&mut jb), (Pop::Frame, Some(1000)));
    }

    /// Plays `ticks` frames of 20 ms; the one with number `i` comes `late(i)` ms after it was
    /// sent. All is silent, so that frames may be left out. Returns the buffer, how many ticks
    /// had nothing to play, and how long the last frame has waited.
    fn play(ticks: u32, late: impl Fn(u32) -> u64) -> (JitterBuffer, u32, Duration) {
        let start = Instant::now();
        let ms = |n: u64| start + Duration::from_millis(n);
        let mut coming: Vec<_> = (0..ticks)
            .map(|i| (u64::from(i) * 20 + late(i), i))
            .collect();
        coming.sort_unstable();
        let mut coming = coming.into_iter().peekable();
        let mut jb = JitterBuffer::new(2);
        let (mut out, mut gaps, mut delay) = (Vec::new(), 0, Duration::ZERO);
        for tick in 0..ticks {
            // In the middle between two frames.
            let now = u64::from(tick) * 20 + 10;
            while let Some((came, i)) = coming.next_if(|(came, _)| *came <= now) {
                jb.push(1, i, &pkt(i), ms(came));
            }
            let mut p = jb.pop(&mut out, ms(now));
            if p == Pop::Frame && jb.can_skip() {
                jb.skipped();
                p = jb.pop(&mut out, ms(now));
            }
            match p {
                Pop::Frame => {
                    let seq = u32::from_be_bytes(out[..4].try_into().unwrap());
                    delay = Duration::from_millis(now - u64::from(seq) * 20);
                }
                Pop::Idle => {}
                _ => gaps += 1,
            }
        }
        (jb, gaps, delay)
    }

    #[test]
    fn a_good_network_gets_a_short_delay() {
        let (jb, gaps, delay) = play(1_000, |_| 0);
        assert_eq!((gaps, jb.stats.skipped), (0, 1));
        assert_eq!(delay, Duration::from_millis(10));
    }

    #[test]
    fn a_bad_network_gets_a_longer_delay_and_then_no_more_gaps() {
        // Up to 70 ms late, without order.
        let late = |i: u32| u64::from(i.wrapping_mul(2_654_435_761) >> 16) % 70;
        let (jb, gaps, delay) = play(5_000, late);
        assert!(gaps < 15, "{gaps}");
        assert!(jb.stats.late < 15, "{}", jb.stats.late);
        assert!((60..=130).contains(&delay.as_millis()), "{delay:?}");
    }

    #[test]
    fn a_frame_that_comes_late_is_played_late() {
        let mut jb = JitterBuffer::new(1);
        jb.push(1, 0, &pkt(0), Instant::now());
        assert_eq!(pop(&mut jb), (Pop::Frame, Some(0)));
        assert_eq!(pop(&mut jb).0, Pop::Lost);
        assert_eq!(pop(&mut jb).0, Pop::Lost);
        jb.push(1, 1, &pkt(1), Instant::now());
        assert_eq!(pop(&mut jb), (Pop::Frame, Some(1)));
        assert_eq!(jb.stats.late, 0);
    }

    #[test]
    fn a_long_stall_does_not_leave_a_long_delay() {
        // Nothing comes for 400 ms, then all of it at once.
        let late = |i: u32| {
            if (100..120).contains(&i) {
                u64::from(120 - i) * 20
            } else {
                0
            }
        };
        let (_, _, soon) = play(140, late);
        assert!(soon <= Duration::from_millis(130), "{soon:?}");
        let (_, _, later) = play(2_000, late);
        assert!(later <= Duration::from_millis(30), "{later:?}");
    }

    #[test]
    fn the_next_talk_spurt_starts_with_what_was_learnt() {
        let mut jb = JitterBuffer::new(2);
        for i in 0..2 {
            jb.push(1, i, &pkt(i), Instant::now());
        }
        for _ in 0..4 {
            pop(&mut jb);
        }
        // Two ticks too late.
        jb.push(1, 2, &pkt(2), Instant::now());
        for i in 3..6 {
            jb.push(2, i, &pkt(i), Instant::now());
        }
        assert_eq!(pop(&mut jb).0, Pop::Idle, "three are not enough now");
        jb.push(2, 6, &pkt(6), Instant::now());
        assert_eq!(pop(&mut jb), (Pop::Frame, Some(3)));
    }
}
