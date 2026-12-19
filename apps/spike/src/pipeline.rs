//! Encoder and playout threads.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError};
use std::time::{Duration, Instant};

use bytes::Bytes;
use teamsay_audio::codec::{VoiceDecoder, VoiceEncoder};
use teamsay_audio::jitter::{JitterBuffer, Pop};
use teamsay_audio::resample::FrameResampler;
use teamsay_audio::{FRAME, level, mixer};

/// Counters shown in the status line.
#[derive(Debug, Default)]
pub struct Stats {
    pub sent: AtomicU64,
    pub received: AtomicU64,
    pub fec: AtomicU64,
    pub plc: AtomicU64,
    pub late: AtomicU64,
    /// Received frames dropped because the playout thread was behind.
    pub incoming_dropped: AtomicU64,
    /// Capture backlog dropped to keep latency bounded.
    pub capture_skipped: AtomicU64,
    pub speakers: AtomicU32,
    /// f32 bits of the last frame's peak level in dBFS.
    pub mic_peak_db: AtomicU32,
    pub transmitting: AtomicBool,
}

impl Stats {
    pub fn mic_peak_db(&self) -> f32 {
        f32::from_bits(self.mic_peak_db.load(Ordering::Relaxed))
    }
}

/// One encoded frame from the local microphone.
pub struct Outgoing {
    pub epoch: u16,
    pub sequence: u32,
    pub timestamp: u32,
    pub payload: Bytes,
}

/// One received frame, already attributed to a sender.
pub struct Incoming {
    pub sender: u32,
    pub epoch: u16,
    pub sequence: u32,
    pub payload: Bytes,
}

pub enum Sink {
    /// To the network task.
    Net(tokio::sync::mpsc::Sender<Outgoing>),
    /// Straight to the local playout thread (no network), as sender 0.
    Local(SyncSender<Incoming>),
}

pub struct EncoderConfig {
    pub device_rate: u32,
    pub bitrate: i32,
}

/// Reads the capture ring, resamples to 48 kHz frames, encodes while `transmit` is
/// set. Frames captured while not transmitting are measured and discarded, so a
/// PTT press starts from fresh audio. Each press starts a new stream epoch.
pub fn spawn_encoder(
    mut capture: rtrb::Consumer<f32>,
    cfg: EncoderConfig,
    transmit: Arc<AtomicBool>,
    sink: Sink,
    stats: Arc<Stats>,
    stop: Arc<AtomicBool>,
) -> anyhow::Result<std::thread::JoinHandle<()>> {
    let mut resampler = FrameResampler::new(cfg.device_rate)?;
    let mut encoder = VoiceEncoder::new(cfg.bitrate)?;
    Ok(std::thread::Builder::new()
        .name("encoder".into())
        .spawn(move || {
            let mut frame = [0.0f32; FRAME];
            let mut epoch: u16 = 0;
            let mut sequence: u32 = 0;
            let mut timestamp: u32 = 0;
            let mut was_on = false;
            while !stop.load(Ordering::Relaxed) {
                let need = resampler.input_needed();
                let available = capture.slots();
                if available < need {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                }
                // More than three frames behind: drop the oldest audio rather than
                // let latency grow.
                if available > need * 4 {
                    let skip = available - need;
                    if let Ok(chunk) = capture.read_chunk(skip) {
                        chunk.commit_all();
                    }
                    stats
                        .capture_skipped
                        .fetch_add(skip as u64, Ordering::Relaxed);
                    continue;
                }
                let Ok(chunk) = capture.read_chunk(need) else {
                    continue;
                };
                let (a, b) = chunk.as_slices();
                let input = resampler.input_buffer();
                input[..a.len()].copy_from_slice(a);
                input[a.len()..].copy_from_slice(b);
                chunk.commit_all();
                if resampler.process(&mut frame).is_err() {
                    continue;
                }
                stats
                    .mic_peak_db
                    .store(level::peak_dbfs(&frame).to_bits(), Ordering::Relaxed);
                timestamp = timestamp.wrapping_add(FRAME as u32);

                let on = transmit.load(Ordering::Relaxed);
                stats.transmitting.store(on, Ordering::Relaxed);
                if on && !was_on {
                    epoch = epoch.wrapping_add(1);
                    let _ = encoder.reset();
                }
                was_on = on;
                if !on {
                    continue;
                }
                let Ok(packet) = encoder.encode(&frame) else {
                    continue;
                };
                sequence = sequence.wrapping_add(1);
                let payload = Bytes::copy_from_slice(packet);
                let sent = match &sink {
                    Sink::Net(tx) => tx
                        .try_send(Outgoing {
                            epoch,
                            sequence,
                            timestamp,
                            payload,
                        })
                        .is_ok(),
                    Sink::Local(tx) => !matches!(
                        tx.try_send(Incoming {
                            sender: 0,
                            epoch,
                            sequence,
                            payload,
                        }),
                        Err(TrySendError::Full(_))
                    ),
                };
                if sent {
                    stats.sent.fetch_add(1, Ordering::Relaxed);
                }
            }
        })?)
}

struct Speaker {
    jitter: JitterBuffer,
    decoder: VoiceDecoder,
    last_heard: Instant,
}

/// Pulls received frames into per-sender jitter buffers and, paced by the output
/// device, mixes one 20 ms frame whenever less than one frame is queued for playback.
pub fn spawn_playout(
    mut output: rtrb::Producer<f32>,
    incoming: Receiver<Incoming>,
    jitter_frames: usize,
    stats: Arc<Stats>,
    stop: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("playout".into())
        .spawn(move || {
            let capacity = output.buffer().capacity();
            let mut speakers: HashMap<u32, Speaker> = HashMap::new();
            let mut packet = Vec::new();
            let mut pcm = [0.0f32; FRAME];
            let mut mix = [0.0f32; FRAME];
            let mut last_gc = Instant::now();

            while !stop.load(Ordering::Relaxed) {
                while let Ok(frame) = incoming.try_recv() {
                    stats.received.fetch_add(1, Ordering::Relaxed);
                    let Some(s) = speaker(&mut speakers, frame.sender, jitter_frames) else {
                        continue;
                    };
                    s.last_heard = Instant::now();
                    s.jitter.push(frame.epoch, frame.sequence, &frame.payload);
                }

                let queued = capacity - output.slots();
                if queued >= FRAME {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                }

                mix.fill(0.0);
                let mut active = 0;
                for s in speakers.values_mut() {
                    let ok = match s.jitter.pop(&mut packet) {
                        Pop::Idle => continue,
                        Pop::Frame => s.decoder.decode(&packet, &mut pcm).is_ok(),
                        Pop::Fec => {
                            stats.fec.fetch_add(1, Ordering::Relaxed);
                            s.decoder.decode_fec(&packet, &mut pcm).is_ok()
                        }
                        Pop::Lost => {
                            stats.plc.fetch_add(1, Ordering::Relaxed);
                            s.decoder.conceal(&mut pcm).is_ok()
                        }
                    };
                    if ok {
                        mixer::add(&mut mix, &pcm, 1.0);
                        active += 1;
                    }
                }
                mixer::limit(&mut mix);
                stats.speakers.store(active, Ordering::Relaxed);
                if let Ok(mut chunk) = output.write_chunk(FRAME) {
                    let (a, b) = chunk.as_mut_slices();
                    a.copy_from_slice(&mix[..a.len()]);
                    b.copy_from_slice(&mix[a.len()..]);
                    chunk.commit_all();
                }

                if last_gc.elapsed() > Duration::from_secs(5) {
                    last_gc = Instant::now();
                    let late: u64 = speakers.values().map(|s| s.jitter.stats.late).sum();
                    stats.late.store(late, Ordering::Relaxed);
                    speakers.retain(|_, s| s.last_heard.elapsed() < Duration::from_secs(30));
                }
            }
        })
        .expect("spawn playout thread")
}

fn speaker(
    speakers: &mut HashMap<u32, Speaker>,
    id: u32,
    jitter_frames: usize,
) -> Option<&mut Speaker> {
    if !speakers.contains_key(&id) {
        // Bound decoder count (PRD §8).
        if speakers.len() >= 64 {
            return None;
        }
        speakers.insert(
            id,
            Speaker {
                jitter: JitterBuffer::new(jitter_frames),
                decoder: VoiceDecoder::new().ok()?,
                last_heard: Instant::now(),
            },
        );
    }
    speakers.get_mut(&id)
}
