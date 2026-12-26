//! Encoder and playout threads.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use teamsay_audio::codec::{VoiceDecoder, VoiceEncoder};
use teamsay_audio::denoise::Denoiser;
use teamsay_audio::echo::EchoCanceller;
use teamsay_audio::jitter::{JitterBuffer, Pop};
use teamsay_audio::leveler::Leveler;
use teamsay_audio::playback::PlaybackStats;
use teamsay_audio::resample::{FrameResampler, OutputResampler};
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
    /// Open while something louder than the threshold is heard.
    pub voice: AtomicBool,
    /// f32 bits: the threshold of `voice` in dBFS.
    threshold: AtomicU32,
    /// Microphone muted: overrides everything else.
    pub muted: AtomicBool,
    /// Noise suppression.
    pub denoise: AtomicBool,
    /// Echo cancellation.
    pub echo: AtomicBool,
}

impl Gate {
    pub fn set_threshold(&self, db: f32) {
        self.threshold.store(db.to_bits(), Ordering::Relaxed);
    }

    fn threshold(&self) -> f32 {
        f32::from_bits(self.threshold.load(Ordering::Relaxed))
    }

    /// `heard`: see [`Ear`].
    fn is_open(&self, heard: bool) -> bool {
        let r = |a: &AtomicBool| a.load(Ordering::Relaxed);
        !r(&self.muted) && (r(&self.ptt) || r(&self.open) || (heard && r(&self.voice)))
    }
}

/// Frames for which the microphone stays open after the last loud one (400 ms): the
/// pauses between words are not cut out.
const HOLD: u32 = 20;
/// Frames sent from before the first loud one: words begin quietly.
const LEAD: usize = 2;

/// With noise suppression a sound also has to be this likely a voice to open the
/// microphone: keyboards are loud too.
const VOICE: f32 = 0.5;

/// Decides whether a person is talking, by loudness.
#[derive(Default)]
struct Ear {
    hold: u32,
}

impl Ear {
    fn hears(&mut self, peak: f32, threshold: f32) -> bool {
        if peak >= threshold {
            self.hold = HOLD;
        } else {
            self.hold = self.hold.saturating_sub(1);
        }
        self.hold > 0
    }
}

/// When each remote sender was last heard and how loudly (peak, dBFS), for "is speaking"
/// indicators. The volume chosen for them here does not count.
#[derive(Debug, Default)]
pub struct Activity {
    last: Mutex<HashMap<u32, (Instant, f32)>>,
}

impl Activity {
    /// How loudly, if heard within the last 250 ms.
    pub fn loudness(&self, sender: u32) -> Option<f32> {
        let (when, db) = self.last.lock().ok()?.get(&sender).copied()?;
        (when.elapsed() < Duration::from_millis(250)).then_some(db)
    }

    pub fn is_speaking(&self, sender: u32) -> bool {
        self.loudness(sender).is_some()
    }

    fn mark(&self, senders: &[(u32, f32)]) {
        // The playout thread must not wait on the UI: skip a frame instead.
        if let Ok(mut m) = self.last.try_lock() {
            let now = Instant::now();
            for &(s, db) in senders {
                m.insert(s, (now, db));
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
    /// When it was received.
    pub came: Instant,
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
    /// What the playout thread plays, for echo cancellation; see [`echo_ring`].
    pub played: Option<rtrb::Consumer<f32>>,
}

/// From the playout thread to the encoder thread: a fifth of a second.
pub fn echo_ring() -> (rtrb::Producer<f32>, rtrb::Consumer<f32>) {
    rtrb::RingBuffer::new(FRAME * 10)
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
    /// Gain of single senders, those not at 1.
    volumes: Mutex<Arc<HashMap<u32, f32>>>,
    /// Everybody about equally loud.
    pub even: AtomicBool,
    /// A [`Sound`] to play once, mixed after the receive path; 0: none.
    sound: AtomicU8,
}

impl Default for PlayoutControl {
    fn default() -> Self {
        Self {
            gain: AtomicU32::new(1.0f32.to_bits()),
            volumes: Mutex::default(),
            even: AtomicBool::new(false),
            sound: AtomicU8::new(0),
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

    /// Gain of single senders; the others play at 1.
    pub fn set_volumes(&self, volumes: HashMap<u32, f32>) {
        *self.volumes.lock().expect("volumes lock") = Arc::new(volumes);
    }

    pub fn play(&self, sound: Sound) {
        self.sound.store(sound as u8, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sound {
    /// For measuring the delay.
    Click = 1,
    /// Somebody has come into the channel: two notes up.
    Come = 2,
    /// Somebody has left it: two notes down.
    Go = 3,
}

impl Sound {
    fn waveform(code: u8) -> Vec<f32> {
        match code {
            0 => Vec::new(),
            1 => click_waveform(),
            2 => notes([587.3, 880.0]),
            _ => notes([587.3, 440.0]),
        }
    }
}

/// Two soft notes, a quarter of a second together.
fn notes(pitches: [f32; 2]) -> Vec<f32> {
    const NOTE: usize = 4_320;
    const RING: usize = 8_640;
    let mut out = vec![0.0f32; NOTE + RING];
    for (n, pitch) in pitches.into_iter().enumerate() {
        for (i, s) in out[n * NOTE..][..RING].iter_mut().enumerate() {
            let t = i as f32 / teamsay_audio::SAMPLE_RATE as f32;
            let swell = (t / 0.006).min(1.0);
            // Silent at the end.
            let fade = (-t * 22.0).exp() * (1.0 - i as f32 / RING as f32);
            let turn = std::f32::consts::TAU * pitch * t;
            *s += 0.11 * swell * fade * (turn.sin() + 0.25 * (2.0 * turn).sin());
        }
    }
    out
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
    let mut played = cfg.played;
    Ok(std::thread::Builder::new()
        .name("encoder".into())
        .spawn(move || {
            let mut frame = [0.0f32; FRAME];
            let mut epoch: u16 = 0;
            let mut sequence: u32 = 0;
            let mut timestamp: u32 = 0;
            let mut was_on = false;
            let mut ear = Ear::default();
            let mut denoiser: Option<Denoiser> = None;
            let mut canceller: Option<EchoCanceller> = None;
            let mut far = [0.0f32; FRAME];
            let mut before: VecDeque<[f32; FRAME]> = VecDeque::with_capacity(LEAD + 1);
            // Position of the next frame in 48 kHz samples.
            let mut position: u64 = 0;
            while !stop.load(Ordering::Relaxed) {
                let need = resampler.input_needed();
                let available = capture.slots();
                if available < need {
                    std::thread::sleep(rest(need - available, cfg.device_rate));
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
                if let Some(tap) = tap.as_mut() {
                    tap(&frame, position);
                }
                position += FRAME as u64;
                let muted = gate.muted.load(Ordering::Relaxed);
                if let Some(played) = played.as_mut() {
                    let on = gate.echo.load(Ordering::Relaxed);
                    if !on {
                        canceller = None;
                    }
                    // What it has learnt about the room is kept while muted.
                    let mut working = on.then(|| canceller.get_or_insert_default());
                    while let Ok(chunk) = played.read_chunk(FRAME) {
                        let (a, b) = chunk.as_slices();
                        far[..a.len()].copy_from_slice(a);
                        far[a.len()..].copy_from_slice(b);
                        chunk.commit_all();
                        if let Some(c) = working.as_mut().filter(|_| !muted) {
                            c.played(&far);
                        }
                    }
                    if let Some(c) = working.filter(|_| !muted) {
                        c.process(&mut frame);
                    }
                }
                // Before the loudness is measured: noise must not open the microphone. It
                // also listens while nothing is sent, to know the noise when a key is pressed.
                let mut voice = 1.0;
                if gate.denoise.load(Ordering::Relaxed) && !muted {
                    voice = denoiser.get_or_insert_default().process(&mut frame);
                } else {
                    denoiser = None;
                }
                let peak = level::peak_dbfs(&frame);
                stats.mic_peak_db.store(peak.to_bits(), Ordering::Relaxed);
                timestamp = timestamp.wrapping_add(FRAME as u32);

                let loud = if voice >= VOICE {
                    peak
                } else {
                    f32::NEG_INFINITY
                };
                let heard = ear.hears(loud, gate.threshold());
                let on = gate.is_open(heard);
                stats.transmitting.store(on, Ordering::Relaxed);
                if on && !was_on {
                    epoch = epoch.wrapping_add(1);
                    let _ = encoder.reset();
                }
                was_on = on;
                let by_voice = gate.voice.load(Ordering::Relaxed);
                if !on {
                    if !by_voice {
                        before.clear();
                    } else {
                        if before.len() == LEAD {
                            before.pop_front();
                        }
                        before.push_back(frame);
                    }
                    continue;
                }
                if by_voice || peak > SPEECH_DB || gate.ptt.load(Ordering::Relaxed) {
                    stats.spoke.store(true, Ordering::Relaxed);
                }
                before.push_back(frame);
                while let Some(frame) = before.pop_front() {
                    let Ok(packet) = encoder.encode(&frame) else {
                        continue;
                    };
                    sequence = sequence.wrapping_add(1);
                    let payload = Bytes::copy_from_slice(packet);
                    let ago = (before.len() * FRAME) as u32;
                    let sent = match &sink {
                        Sink::Net(tx) => tx
                            .try_send(Outgoing {
                                epoch,
                                sequence,
                                timestamp: timestamp.wrapping_sub(ago),
                                payload,
                            })
                            .is_ok(),
                        Sink::Local(tx) => !matches!(
                            tx.try_send(Incoming {
                                sender: 0,
                                epoch,
                                sequence,
                                payload,
                                came: Instant::now(),
                            }),
                            Err(TrySendError::Full(_))
                        ),
                    };
                    if sent {
                        stats.sent.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        })?)
}

/// Where the playout thread writes.
pub struct Output {
    pub samples: rtrb::Producer<f32>,
    /// Rate of `samples`.
    pub device_rate: u32,
    /// Tells how much the device takes at once.
    pub device: Arc<PlaybackStats>,
    /// The same once more, for [`EncoderConfig::played`].
    pub copy: Option<rtrb::Producer<f32>>,
}

struct Speaker {
    jitter: JitterBuffer,
    decoder: VoiceDecoder,
    leveler: Leveler,
    last_heard: Instant,
}

/// Frames below this may be left out to shorten the delay, dBFS.
const SILENT_DB: f32 = -50.0;

impl Speaker {
    /// Decodes the frame for this tick; `false` if there is nothing to play.
    fn next(
        &mut self,
        packet: &mut Vec<u8>,
        pcm: &mut [f32; FRAME],
        now: Instant,
        stats: &Stats,
    ) -> bool {
        match self.jitter.pop(packet, now) {
            Pop::Idle => false,
            Pop::Frame => self.decoder.decode(packet, pcm).is_ok(),
            Pop::Fec => {
                stats.fec.fetch_add(1, Ordering::Relaxed);
                self.decoder.decode_fec(packet, pcm).is_ok()
            }
            Pop::Lost => {
                stats.plc.fetch_add(1, Ordering::Relaxed);
                self.decoder.conceal(pcm).is_ok()
            }
        }
    }
}

/// How long to sleep while `samples` are still to be taken or given by a device. Devices do
/// that every 10 ms or more often, at a moment not known here: so 10 ms less, and then a
/// look every 2 ms.
fn rest(samples: usize, rate: u32) -> Duration {
    let all = Duration::from_secs_f64(samples as f64 / f64::from(rate.max(1)));
    all.saturating_sub(Duration::from_millis(10))
        .clamp(Duration::from_millis(2), Duration::from_millis(20))
}

/// Pulls received frames into per-sender jitter buffers and, paced by the output
/// device, mixes one 20 ms frame whenever less than one frame is queued for playback.
/// Returns `incoming` when stopped, so a restarted audio pipeline can take it over.
pub fn spawn_playout(
    Output {
        samples: mut output,
        device_rate,
        device,
        mut copy,
    }: Output,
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
            let device_frame = device_rate as usize / 50;
            // Fails only for a rate no device has: silence then.
            let mut resampler = OutputResampler::new(device_rate).ok();
            let mut speakers: HashMap<u32, Speaker> = HashMap::new();
            let mut packet = Vec::new();
            let mut pcm = [0.0f32; FRAME];
            let mut mix = [0.0f32; FRAME];
            let mut last_gc = Instant::now();
            let mut sound: Vec<f32> = Vec::new();
            let mut sound_at = 0;
            let mut heard: Vec<(u32, f32)> = Vec::new();
            let mut volumes = Arc::default();

            while !stop.load(Ordering::Relaxed) {
                while let Ok(frame) = incoming.try_recv() {
                    stats.received.fetch_add(1, Ordering::Relaxed);
                    let Some(s) = speaker(&mut speakers, frame.sender, jitter_frames) else {
                        continue;
                    };
                    s.last_heard = Instant::now();
                    s.jitter
                        .push(frame.epoch, frame.sequence, &frame.payload, frame.came);
                }

                let queued = capacity - output.slots();
                // A slow device, such as a headset at 16 kHz, may take more than 20 ms at once.
                let at_once = device.callback_frames.load(Ordering::Relaxed) as usize;
                let enough = at_once.clamp(device_frame, capacity / 2);
                if queued >= enough {
                    std::thread::sleep(rest(queued - enough, device_rate));
                    continue;
                }

                mix.fill(0.0);
                let mut active = 0;
                let gain = control.gain();
                // Never waits on the UI: the old ones are good for another frame.
                if let Ok(v) = control.volumes.try_lock() {
                    volumes = Arc::clone(&v);
                }
                heard.clear();
                let now = Instant::now();
                for (&id, s) in speakers.iter_mut() {
                    let mut ok = s.next(&mut packet, &mut pcm, now, &stats);
                    // Nobody hears that a silent one is missing. It has been decoded all the
                    // same: the next one builds on it.
                    if ok && s.jitter.can_skip() && level::peak_dbfs(&pcm) < SILENT_DB {
                        s.jitter.skipped();
                        ok = s.next(&mut packet, &mut pcm, now, &stats);
                    }
                    if ok {
                        // As loud as they are, not as they are played.
                        heard.push((id, level::peak_dbfs(&pcm)));
                        let even = control.even.load(Ordering::Relaxed);
                        s.leveler.process(&mut pcm, even);
                        let own = volumes.get(&id).copied().unwrap_or(1.0);
                        mixer::add(&mut mix, &pcm, gain * own);
                        active += 1;
                    }
                }
                if !heard.is_empty() {
                    activity.mark(&heard);
                }
                let new = control.sound.swap(0, Ordering::Relaxed);
                if new != 0 {
                    (sound, sound_at) = (Sound::waveform(new), 0);
                }
                let rest = &sound[sound_at..];
                let n = rest.len().min(FRAME);
                mixer::add(&mut mix[..n], &rest[..n], 1.0);
                sound_at += n;
                mixer::limit(&mut mix);
                stats.speakers.store(active, Ordering::Relaxed);
                // Full while nobody reads it: the old sound is of no use then anyway.
                if let Some(Ok(mut chunk)) = copy.as_mut().map(|c| c.write_chunk(FRAME)) {
                    let (a, b) = chunk.as_mut_slices();
                    a.copy_from_slice(&mix[..a.len()]);
                    b.copy_from_slice(&mix[a.len()..]);
                    chunk.commit_all();
                }
                let played = resampler.as_mut().and_then(|r| r.process(&mix).ok());
                let played = played.unwrap_or_default();
                if let Ok(mut chunk) = output.write_chunk(played.len()) {
                    let (a, b) = chunk.as_mut_slices();
                    a.copy_from_slice(&played[..a.len()]);
                    b.copy_from_slice(&played[a.len()..]);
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
                leveler: Leveler::default(),
                last_heard: Instant::now(),
            },
        );
    }
    speakers.get_mut(&id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs the encoder over `loud` frames; returns what it sent.
    fn sent(gate: Gate, loud: &[bool]) -> Vec<Incoming> {
        sent_sound(gate, loud.len(), |frame, i| {
            let a = if loud[frame] { 0.5 } else { 0.001 };
            if i % 48 < 24 { a } else { -a }
        })
    }

    fn sent_sound(
        gate: Gate,
        frames: usize,
        mut sound: impl FnMut(usize, usize) -> f32,
    ) -> Vec<Incoming> {
        let (mut tx, rx) = rtrb::RingBuffer::new(FRAME * (frames + 1));
        let (out, received) = std::sync::mpsc::sync_channel(256);
        let stop = Arc::new(AtomicBool::new(false));
        let cfg = EncoderConfig {
            device_rate: teamsay_audio::SAMPLE_RATE,
            bitrate: teamsay_audio::codec::DEFAULT_BITRATE,
            played: None,
        };
        let stats = Arc::new(Stats::default());
        let thread = spawn_encoder(
            rx,
            cfg,
            Arc::new(gate),
            Sink::Local(out),
            Arc::clone(&stats),
            Arc::clone(&stop),
            None,
        )
        .unwrap();
        for n in 0..frames {
            for i in 0..FRAME {
                tx.push(sound(n, i)).unwrap();
            }
            // Slower than the encoder reads, or it drops the backlog.
            while tx.slots() < FRAME * frames {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        // To the last frame, however busy the computer is; one that is read is also sent.
        while tx.slots() < FRAME * (frames + 1) {
            std::thread::sleep(Duration::from_millis(1));
        }
        stop.store(true, Ordering::Relaxed);
        thread.join().unwrap();
        assert_eq!(stats.capture_skipped.load(Ordering::Relaxed), 0);
        received.try_iter().collect()
    }

    fn by_voice() -> Gate {
        let gate = Gate::default();
        gate.voice.store(true, Ordering::Relaxed);
        gate.set_threshold(-40.0);
        gate
    }

    #[test]
    fn a_voice_opens_the_microphone_from_its_beginning_until_a_pause() {
        let mut talk = vec![false; 10];
        talk.extend([true; 5]);
        talk.extend([false; 5]);
        talk.extend([true; 5]);
        talk.extend([false; 40]);
        talk.extend([true; 1]);
        let v = sent(by_voice(), &talk);
        let hold = HOLD as usize - 1;
        let first = v.iter().filter(|f| f.epoch == 1).count();
        // A short pause does not close it; what was said just before is there.
        assert!(
            (LEAD + 15 + hold..=LEAD + 16 + hold).contains(&first),
            "{first}"
        );
        assert_eq!(v.iter().filter(|f| f.epoch == 2).count(), LEAD + 1);
        assert!(v.windows(2).all(|w| w[1].sequence == w[0].sequence + 1));
    }

    #[test]
    fn suppressed_noise_does_not_open_the_microphone() {
        let hiss = |gate| {
            let mut x = 0x2545_f491u32;
            // At its loudest -37 dBFS; the microphone opens at -40.
            let sound = |_, _| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (x as f32 / u32::MAX as f32 - 0.5) * 0.028
            };
            sent_sound(gate, 200, sound).len()
        };
        assert!(hiss(by_voice()) >= 195);
        let gate = by_voice();
        gate.denoise.store(true, Ordering::Relaxed);
        // The network needs a moment to know the noise.
        let sent = hiss(gate);
        assert!(sent < 60, "{sent}");
    }

    /// The microphone hears what is played, a little later; returns how loud that is after
    /// two seconds, dBFS.
    fn echo_left(cancel: bool) -> f32 {
        const FRAMES: usize = 150;
        // Different every time, like speech, but not as long to compute.
        let mut x = 0x2545_f491u32;
        let played: Vec<f32> = (0..FRAMES * FRAME)
            .map(|i| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                let loud = (i as f32 / 4_000.0).sin().max(0.0);
                loud * (x as f32 / u32::MAX as f32 - 0.5) * 0.4
            })
            .collect();
        let gate = Gate::default();
        gate.open.store(true, Ordering::Relaxed);
        gate.echo.store(cancel, Ordering::Relaxed);
        let (mut mic, rx) = rtrb::RingBuffer::new(FRAME * 4);
        let (mut far, far_rx) = echo_ring();
        let (out, _received) = std::sync::mpsc::sync_channel(FRAMES);
        let stop = Arc::new(AtomicBool::new(false));
        let stats = Arc::new(Stats::default());
        let cfg = EncoderConfig {
            device_rate: teamsay_audio::SAMPLE_RATE,
            bitrate: teamsay_audio::codec::DEFAULT_BITRATE,
            played: Some(far_rx),
        };
        let thread = spawn_encoder(
            rx,
            cfg,
            Arc::new(gate),
            Sink::Local(out),
            Arc::clone(&stats),
            Arc::clone(&stop),
            None,
        )
        .unwrap();
        let mut loudest = f32::NEG_INFINITY;
        for n in 0..FRAMES {
            for &s in &played[n * FRAME..(n + 1) * FRAME] {
                far.push(s).unwrap();
            }
            for i in n * FRAME..(n + 1) * FRAME {
                let echo = i.checked_sub(2_400).map_or(0.0, |i| 0.5 * played[i]);
                mic.push(echo).unwrap();
            }
            while mic.slots() < FRAME * 4 {
                std::thread::sleep(Duration::from_millis(1));
            }
            std::thread::sleep(Duration::from_millis(2));
            if n > 100 {
                loudest = loudest.max(stats.mic_peak_db());
            }
        }
        stop.store(true, Ordering::Relaxed);
        thread.join().unwrap();
        loudest
    }

    #[test]
    fn what_is_played_does_not_come_back_through_the_microphone() {
        let (with, without) = (echo_left(false), echo_left(true));
        assert!(with > -25.0 && without < with - 20.0, "{with} -> {without}");
    }

    #[test]
    fn threads_sleep_only_as_long_as_no_device_may_need_them() {
        let ms = |n| Duration::from_millis(n);
        assert_eq!(rest(960, 48_000), ms(10));
        assert_eq!(rest(480, 48_000), ms(2));
        assert_eq!(rest(0, 48_000), ms(2));
        assert_eq!(rest(100_000, 48_000), ms(20));
    }

    #[test]
    fn silence_and_a_muted_microphone_send_nothing() {
        assert!(sent(by_voice(), &[false; 20]).is_empty());
        let gate = by_voice();
        gate.muted.store(true, Ordering::Relaxed);
        assert!(sent(gate, &[true; 20]).is_empty());
    }
}
