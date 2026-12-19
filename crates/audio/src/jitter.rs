//! Per-sender jitter buffer (PRD §8).
//!
//! P0: fixed target depth (default 2 frames = 40 ms). The adaptive 40–120 ms buffer
//! is P2. One playout tick takes one 20 ms frame.
//!
//! A new `stream_epoch` (the sender started a new talk spurt or stream) resets the
//! buffer, which then waits for `target` frames before playing again.

use teamsay_protocol::seq;
use teamsay_protocol::voice::MAX_OPUS_PAYLOAD;

/// Slots in the reorder window: 32 × 20 ms = 640 ms.
const WINDOW: usize = 32;
/// Consecutive empty ticks after which a sender is considered silent (200 ms).
const IDLE_AFTER: u32 = 10;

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
}

struct Slot {
    seq: u32,
    filled: bool,
    data: Vec<u8>,
}

pub struct JitterBuffer {
    slots: Vec<Slot>,
    target: usize,
    epoch: Option<u16>,
    /// Next sequence to play (or lowest seen while prebuffering).
    next: u32,
    playing: bool,
    empty_ticks: u32,
    pub stats: JitterStats,
}

impl JitterBuffer {
    /// `target`: frames to collect before playout starts (≥ 1).
    pub fn new(target: usize) -> Self {
        assert!((1..WINDOW).contains(&target));
        Self {
            slots: (0..WINDOW)
                .map(|_| Slot {
                    seq: 0,
                    filled: false,
                    data: Vec::with_capacity(MAX_OPUS_PAYLOAD),
                })
                .collect(),
            target,
            epoch: None,
            next: 0,
            playing: false,
            empty_ticks: 0,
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

    pub fn push(&mut self, epoch: u16, seq: u32, payload: &[u8]) {
        if self.epoch != Some(epoch) {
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
        let slot = &mut self.slots[seq as usize % WINDOW];
        if slot.filled && slot.seq == seq {
            self.stats.duplicate += 1;
            return;
        }
        slot.seq = seq;
        slot.filled = true;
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

    /// Takes the frame for this tick. Copies packet bytes into `out` for `Frame`/`Fec`.
    pub fn pop(&mut self, out: &mut Vec<u8>) -> Pop {
        if !self.playing {
            if self.epoch.is_none() || self.buffered() < self.target {
                return Pop::Idle;
            }
            self.playing = true;
            self.empty_ticks = 0;
        }

        let cur = self.next;
        self.next = cur.wrapping_add(1);
        out.clear();

        if self.has(cur) {
            let slot = &mut self.slots[cur as usize % WINDOW];
            slot.filled = false;
            out.extend_from_slice(&slot.data);
            self.empty_ticks = 0;
            return Pop::Frame;
        }

        if self.buffered() == 0 {
            self.empty_ticks += 1;
            if self.empty_ticks >= IDLE_AFTER {
                // Sender stopped: wait for a full prebuffer before playing again.
                self.playing = false;
                return Pop::Idle;
            }
            return Pop::Lost;
        }

        self.empty_ticks = 0;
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
        let p = jb.pop(&mut out);
        let seq = (out.len() == 4).then(|| u32::from_be_bytes(out[..4].try_into().unwrap()));
        (p, seq)
    }

    #[test]
    fn prebuffers_then_plays_in_order() {
        let mut jb = JitterBuffer::new(2);
        assert_eq!(pop(&mut jb), (Pop::Idle, None));
        jb.push(1, 10, &pkt(10));
        assert_eq!(
            pop(&mut jb),
            (Pop::Idle, None),
            "waits for the target depth"
        );
        jb.push(1, 11, &pkt(11));
        assert_eq!(pop(&mut jb), (Pop::Frame, Some(10)));
        assert_eq!(pop(&mut jb), (Pop::Frame, Some(11)));
    }

    #[test]
    fn reorders_within_the_window() {
        let mut jb = JitterBuffer::new(2);
        jb.push(1, 6, &pkt(6));
        jb.push(1, 5, &pkt(5));
        jb.push(1, 7, &pkt(7));
        assert_eq!(pop(&mut jb), (Pop::Frame, Some(5)));
        assert_eq!(pop(&mut jb), (Pop::Frame, Some(6)));
        assert_eq!(pop(&mut jb), (Pop::Frame, Some(7)));
    }

    #[test]
    fn missing_frame_uses_fec_from_the_next_or_conceals() {
        let mut jb = JitterBuffer::new(1);
        jb.push(1, 0, &pkt(0));
        jb.push(1, 2, &pkt(2));
        jb.push(1, 5, &pkt(5));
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
        jb.push(1, 0, &pkt(0));
        jb.push(1, 1, &pkt(1));
        jb.push(1, 1, &pkt(1));
        assert_eq!(jb.stats.duplicate, 1);
        assert_eq!(pop(&mut jb), (Pop::Frame, Some(0)));
        jb.push(1, 0, &pkt(0));
        assert_eq!(jb.stats.late, 1);
        assert_eq!(pop(&mut jb), (Pop::Frame, Some(1)));
    }

    #[test]
    fn goes_idle_after_silence_and_restarts_on_new_epoch() {
        let mut jb = JitterBuffer::new(2);
        jb.push(1, 0, &pkt(0));
        jb.push(1, 1, &pkt(1));
        pop(&mut jb);
        pop(&mut jb);
        for _ in 0..IDLE_AFTER - 1 {
            assert_eq!(pop(&mut jb).0, Pop::Lost, "short gap is concealed");
        }
        assert_eq!(pop(&mut jb).0, Pop::Idle);
        assert!(!jb.is_playing());

        // Next talk spurt: new epoch, sequence continues elsewhere; prebuffer again.
        jb.push(2, 500, &pkt(500));
        assert_eq!(pop(&mut jb).0, Pop::Idle);
        jb.push(2, 501, &pkt(501));
        assert_eq!(pop(&mut jb), (Pop::Frame, Some(500)));
    }

    #[test]
    fn works_across_sequence_wrap() {
        let mut jb = JitterBuffer::new(2);
        let start = u32::MAX - 1;
        for i in 0..4 {
            let s = start.wrapping_add(i);
            jb.push(1, s, &pkt(s));
        }
        for i in 0..4 {
            assert_eq!(pop(&mut jb), (Pop::Frame, Some(start.wrapping_add(i))));
        }
    }

    #[test]
    fn far_jump_resyncs() {
        let mut jb = JitterBuffer::new(1);
        jb.push(1, 0, &pkt(0));
        assert_eq!(pop(&mut jb), (Pop::Frame, Some(0)));
        jb.push(1, 1000, &pkt(1000));
        assert_eq!(jb.stats.resync, 1);
        assert_eq!(pop(&mut jb), (Pop::Frame, Some(1000)));
    }
}
