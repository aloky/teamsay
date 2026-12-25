//! Encoder and playout threads.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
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
    /// Something was said since this was last cleared: the push-to-talk key held, or an
    /// open microphone louder than a quiet room.
    pub spoke: AtomicBool,
}

/// An open microphone hears a person from here on, dBFS.
const SPEECH_DB: f32 = -40.0;

impl Stats {
    pub fn mic_peak_db(&self) -> f32 {
        f32::from_bits(self.mic_peak_db.load(Ordering::Relaxed))
    }
}

/// Decides whether captured audio is sent. Written by the PTT thread, the UI (mute)
/// and the latency test; read by the encoder once per frame.
#[derive(Debug, Default)]
pub struct Gate {
    /// Push-to-talk key held.
    pub ptt: AtomicBool,
    /// Open microphone (also used by the latency test).
    pub open: AtomicBool,
    /// Microphone muted: overrides everything else.
    pub muted: AtomicBool,
}

impl Gate {
    pub fn is_open(&self) -> bool {
        let r = |a: &AtomicBool| a.load(Ordering::Relaxed);
        !r(&self.muted) && (r(&self.ptt) || r(&self.open))
    }
}

/// When each remote sender was last heard, for "is speaking" indicators.
#[derive(Debug, Default)]
pub struct Activity {
    last: Mutex<HashMap<u32, Instant>>,
}

impl Activity {
    /// Heard within the last 250 ms.
    pub fn is_speaking(&self, sender: u32) -> bool {
        self.last
            .lock()
            .ok()
            .and_then(|m| m.get(&sender).copied())
            .is_some_and(|t| t.elapsed() < Duration::from_millis(250))
    }

    fn mark(&self, senders: &[u32]) {
        // The playout thread must not wait on the UI: skip a frame instead.
        if let Ok(mut m) = self.last.try_lock() {
            let now = Instant::now();
            for &s in senders {
                m.insert(s, now);
            }
        }
    }

    fn forget(&self, keep: impl Fn(u32) -> bool) {
        if let Ok(mut m) = self.last.lock() {
            m.retain(|&s, _| keep(s));
        }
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

/// Sees every captured 48 kHz frame with the position of its first sample, counted
/// in 48 kHz samples since capture started (skipped backlog included). Runs on the
/// encoder thread before the transmit gate is read, so it may change the gate for
/// the frame it is looking at.
pub type FrameTap = Box<dyn FnMut(&[f32; FRAME], u64) + Send>;

/// Run-time controls of the playout thread.
#[derive(Debug)]
pub struct PlayoutControl {
    /// f32 bits: gain applied to every received sender.
    gain: AtomicU32,
    /// Set to play [`CLICK`] once, mixed after the receive path.
    click: AtomicBool,
}

impl Default for PlayoutControl {
    fn default() -> Self {
        Self {
            gain: AtomicU32::new(1.0f32.to_bits()),
            click: AtomicBool::new(false),
        }
    }
}

impl PlayoutControl {
    /// Gain applied to every received sender; 0 while deafened.
    pub fn set_gain(&self, gain: f32) {
        self.gain.store(gain.to_bits(), Ordering::Relaxed);
    }

    fn gain(&self) -> f32 {
        f32::from_bits(self.gain.load(Ordering::Relaxed))
    }

    pub fn click(&self) {
        self.click.store(true, Ordering::Relaxed);
    }
}

/// 5 ms, 2 kHz tone burst with a Hann envelope: short, and well inside the band of
/// small speakers and 16 kHz microphones.
fn click_waveform() -> Vec<f32> {
    let n = 240;
    (0..n)
        .map(|i| {
            let t = i as f32 / teamsay_audio::SAMPLE_RATE as f32;
            let env = 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (n - 1) as f32).cos();
            0.8 * env * (2.0 * std::f32::consts::PI * 2000.0 * t).sin()
        })
        .collect()
}

/// Reads the capture ring, resamples to 48 kHz frames, encodes while `gate` is
/// open. Frames captured while not transmitting are measured and discarded, so a
/// PTT press starts from fresh audio. Each press starts a new stream epoch.
pub fn spawn_encoder(
    mut capture: rtrb::Consumer<f32>,
    cfg: EncoderConfig,
    gate: Arc<Gate>,
    sink: Sink,
    stats: Arc<Stats>,
    stop: Arc<AtomicBool>,
    mut tap: Option<FrameTap>,
) -> anyhow::Result<std::thread::JoinHandle<()>> {
    let mut resampler = FrameResampler::new(cfg.device_rate)?;
    let mut encoder = VoiceEncoder::new(cfg.bitrate)?;
    let device_rate = u64::from(cfg.device_rate);
    Ok(std::thread::Builder::new()
        .name("encoder".into())
        .spawn(move || {
            let mut frame = [0.0f32; FRAME];
            let mut epoch: u16 = 0;
            let mut sequence: u32 = 0;
            let mut timestamp: u32 = 0;
            let mut was_on = false;
            // Position of the next frame in 48 kHz samples.
            let mut position: u64 = 0;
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
                    position += skip as u64 * u64::from(teamsay_audio::SAMPLE_RATE) / device_rate;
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
                let peak = level::peak_dbfs(&frame);
                stats.mic_peak_db.store(peak.to_bits(), Ordering::Relaxed);
                timestamp = timestamp.wrapping_add(FRAME as u32);
                if let Some(tap) = tap.as_mut() {
                    tap(&frame, position);
                }
                position += FRAME as u64;

                let on = gate.is_open();
                stats.transmitting.store(on, Ordering::Relaxed);
                if on && !was_on {
                    epoch = epoch.wrapping_add(1);
                    let _ = encoder.reset();
                }
                was_on = on;
                if !on {
                    continue;
                }
                if peak > SPEECH_DB || gate.ptt.load(Ordering::Relaxed) {
                    stats.spoke.store(true, Ordering::Relaxed);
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
/// Returns `incoming` when stopped, so a restarted audio pipeline can take it over.
pub fn spawn_playout(
    mut output: rtrb::Producer<f32>,
    incoming: Receiver<Incoming>,
    jitter_frames: usize,
    stats: Arc<Stats>,
    stop: Arc<AtomicBool>,
    control: Arc<PlayoutControl>,
    activity: Arc<Activity>,
) -> std::thread::JoinHandle<Receiver<Incoming>> {
    std::thread::Builder::new()
        .name("playout".into())
        .spawn(move || {
            let capacity = output.buffer().capacity();
            let mut speakers: HashMap<u32, Speaker> = HashMap::new();
            let mut packet = Vec::new();
            let mut pcm = [0.0f32; FRAME];
            let mut mix = [0.0f32; FRAME];
            let mut last_gc = Instant::now();
            let click = click_waveform();
            let mut click_at: Option<usize> = None;
            let mut heard: Vec<u32> = Vec::new();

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
                let gain = control.gain();
                heard.clear();
                for (&id, s) in speakers.iter_mut() {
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
                        mixer::add(&mut mix, &pcm, gain);
                        active += 1;
                        heard.push(id);
                    }
                }
                if !heard.is_empty() {
                    activity.mark(&heard);
                }
                if control.click.swap(false, Ordering::Relaxed) {
                    click_at = Some(0);
                }
                if let Some(at) = click_at {
                    let n = (click.len() - at).min(FRAME);
                    mixer::add(&mut mix[..n], &click[at..at + n], 1.0);
                    click_at = (at + n < click.len()).then_some(at + n);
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
                    activity.forget(|id| speakers.contains_key(&id));
                }
            }
            incoming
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
