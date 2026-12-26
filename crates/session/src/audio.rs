//! A running audio pipeline: devices, encoder, playout and PTT threads.
//!
//! Can be stopped and started again with other settings while connected: the
//! network side keeps its channels and the new pipeline takes them over.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::thread::JoinHandle;

use teamsay_audio::capture::CaptureStats;
use teamsay_audio::playback::PlaybackStats;
use teamsay_audio::{capture, codec, devices, playback};

use crate::pipeline::{
    self, Activity, EncoderConfig, Gate, Incoming, Outgoing, Output, PlayoutControl, Sink, Stats,
};
use crate::ptt::{self, PttKey};

#[derive(Debug, Clone, PartialEq)]
pub struct AudioSettings {
    /// Part of the input device name; default device if `None`.
    pub input: Option<String>,
    /// Part of the output device name; default device if `None`.
    pub output: Option<String>,
    /// Push-to-talk key; `None`: the microphone opens by voice or is always open.
    pub ptt: Option<PttKey>,
    /// Without a key: open while it is louder than this, in dBFS; `None` = always.
    pub voice: Option<f32>,
    /// Noise suppression.
    pub denoise: bool,
    /// Echo cancellation.
    pub echo: bool,
    /// Jitter buffer depth in 20 ms frames.
    pub jitter_frames: usize,
    pub bitrate: i32,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            input: None,
            output: None,
            ptt: Some(PttKey::Key(device_query::Keycode::CapsLock)),
            voice: None,
            denoise: false,
            echo: false,
            jitter_frames: 2,
            bitrate: codec::DEFAULT_BITRATE,
        }
    }
}

impl AudioSettings {
    /// What changes at once, also while the pipeline runs.
    pub fn tune(&self, gate: &Gate) {
        let voice = self.voice.filter(|_| self.ptt.is_none());
        let open = self.ptt.is_none() && voice.is_none();
        gate.set_threshold(voice.unwrap_or_default());
        gate.voice.store(voice.is_some(), Ordering::Relaxed);
        gate.open.store(open, Ordering::Relaxed);
        gate.denoise.store(self.denoise, Ordering::Relaxed);
        gate.echo.store(self.echo, Ordering::Relaxed);
    }

    /// `other` needs a restart: other devices or another key.
    pub fn needs_restart(&self, other: &Self) -> bool {
        (&self.input, &self.output, self.ptt, self.jitter_frames)
            != (&other.input, &other.output, other.ptt, other.jitter_frames)
            || self.bitrate != other.bitrate
    }
}

/// State shared between the pipeline threads and the UI. Survives restarts.
#[derive(Debug, Default, Clone)]
pub struct Shared {
    pub stats: Arc<Stats>,
    pub gate: Arc<Gate>,
    pub control: Arc<PlayoutControl>,
    pub activity: Arc<Activity>,
}

/// What the streams tell about themselves.
struct Devices(Arc<CaptureStats>, Arc<PlaybackStats>);

impl Devices {
    fn lost(&self) -> bool {
        self.0.lost.load(Ordering::Relaxed) || self.1.lost.load(Ordering::Relaxed)
    }
}

pub struct Audio {
    stop: Arc<AtomicBool>,
    encoder: Option<JoinHandle<()>>,
    playout: Option<JoinHandle<Receiver<Incoming>>>,
    ptt: Option<JoinHandle<()>>,
    // Dropping a stream stops its device; kept on the creating thread.
    _mic: cpal::Stream,
    _spk: cpal::Stream,
    devices: Devices,
    pub input_name: String,
    pub output_name: String,
}

impl Audio {
    /// Opens the devices and starts the threads. On failure `incoming` is handed
    /// back so the caller can try again.
    pub fn start(
        settings: &AudioSettings,
        outgoing: tokio::sync::mpsc::Sender<Outgoing>,
        incoming: Receiver<Incoming>,
        shared: &Shared,
    ) -> Result<Self, (anyhow::Error, Receiver<Incoming>)> {
        let opened = (|| -> anyhow::Result<_> {
            let mic = capture::start(&devices::input(settings.input.as_deref())?)?;
            let spk = playback::start(&devices::output(settings.output.as_deref())?)?;
            Ok((mic, spk))
        })();
        let (mic, spk) = match opened {
            Ok(v) => v,
            Err(e) => return Err((e, incoming)),
        };
        let stop = Arc::new(AtomicBool::new(false));
        settings.tune(&shared.gate);
        let (to_echo, played) = pipeline::echo_ring();

        let encoder = match pipeline::spawn_encoder(
            mic.samples,
            EncoderConfig {
                device_rate: mic.device_rate,
                bitrate: settings.bitrate,
                played: Some(played),
            },
            Arc::clone(&shared.gate),
            Sink::Net(outgoing),
            Arc::clone(&shared.stats),
            Arc::clone(&stop),
            None,
        ) {
            Ok(h) => h,
            Err(e) => return Err((e, incoming)),
        };
        let playout = pipeline::spawn_playout(
            Output {
                samples: spk.samples,
                device_rate: spk.device_rate,
                device: Arc::clone(&spk.stats),
                copy: Some(to_echo),
            },
            incoming,
            settings.jitter_frames,
            Arc::clone(&shared.stats),
            Arc::clone(&stop),
            Arc::clone(&shared.control),
            Arc::clone(&shared.activity),
        );
        let ptt = settings
            .ptt
            .map(|key| ptt::spawn(key, Arc::clone(&shared.gate), Arc::clone(&stop)));

        Ok(Self {
            stop,
            encoder: Some(encoder),
            playout: Some(playout),
            ptt,
            _mic: mic.stream,
            _spk: spk.stream,
            devices: Devices(mic.stats, spk.stats),
            input_name: mic.device_name,
            output_name: spk.device_name,
        })
    }

    /// A device is gone or has changed: nothing more comes from it until a new start.
    pub fn lost(&self) -> bool {
        self.devices.lost()
    }

    /// Stops the threads and devices; returns the receive channel.
    pub fn stop(mut self) -> Receiver<Incoming> {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.encoder.take() {
            let _ = h.join();
        }
        if let Some(h) = self.ptt.take() {
            let _ = h.join();
        }
        self.playout
            .take()
            .expect("playout runs until stop")
            .join()
            .expect("playout thread panicked")
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// The user hears their own microphone the way others would: through the codec and with
/// the same threshold, but without the network.
pub struct MicCheck {
    stop: Arc<AtomicBool>,
    pub stats: Arc<Stats>,
    gate: Arc<Gate>,
    _mic: cpal::Stream,
    _spk: cpal::Stream,
    devices: Devices,
}

impl MicCheck {
    /// `settings.ptt` is not looked at: without `voice` everything is heard.
    pub fn start(settings: &AudioSettings) -> anyhow::Result<Self> {
        let mic = capture::start(&devices::input(settings.input.as_deref())?)?;
        let spk = playback::start(&devices::output(settings.output.as_deref())?)?;
        let shared = Shared::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::sync_channel(64);
        pipeline::spawn_encoder(
            mic.samples,
            EncoderConfig {
                device_rate: mic.device_rate,
                bitrate: settings.bitrate,
                // The user is to hear themselves.
                played: None,
            },
            Arc::clone(&shared.gate),
            Sink::Local(tx),
            Arc::clone(&shared.stats),
            Arc::clone(&stop),
            None,
        )?;
        pipeline::spawn_playout(
            Output {
                samples: spk.samples,
                device_rate: spk.device_rate,
                device: Arc::clone(&spk.stats),
                copy: None,
            },
            rx,
            settings.jitter_frames,
            Arc::default(),
            Arc::clone(&stop),
            shared.control,
            shared.activity,
        );
        let check = Self {
            stop,
            stats: shared.stats,
            gate: shared.gate,
            _mic: mic.stream,
            _spk: spk.stream,
            devices: Devices(mic.stats, spk.stats),
        };
        check.set_voice(settings.voice);
        check.set_denoise(settings.denoise);
        Ok(check)
    }

    /// A device is gone or has changed: nothing more comes from it until a new start.
    pub fn lost(&self) -> bool {
        self.devices.lost()
    }

    /// As in [`AudioSettings::voice`].
    pub fn set_voice(&self, voice: Option<f32>) {
        self.gate.set_threshold(voice.unwrap_or_default());
        self.gate.voice.store(voice.is_some(), Ordering::Relaxed);
        self.gate.open.store(voice.is_none(), Ordering::Relaxed);
    }

    /// As in [`AudioSettings::denoise`].
    pub fn set_denoise(&self, denoise: bool) {
        self.gate.denoise.store(denoise, Ordering::Relaxed);
    }
}

impl Drop for MicCheck {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
