//! A running audio pipeline: devices, encoder, playout and PTT threads.
//!
//! Can be stopped and started again with other settings while connected: the
//! network side keeps its channels and the new pipeline takes them over.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::thread::JoinHandle;

use teamsay_audio::{capture, codec, devices, playback};

use crate::pipeline::{
    self, Activity, EncoderConfig, Gate, Incoming, Outgoing, PlayoutControl, Sink, Stats,
};
use crate::ptt::{self, PttKey};

#[derive(Debug, Clone, PartialEq)]
pub struct AudioSettings {
    /// Part of the input device name; default device if `None`.
    pub input: Option<String>,
    /// Part of the output device name; default device if `None`.
    pub output: Option<String>,
    /// Push-to-talk key; `None` = open microphone.
    pub ptt: Option<PttKey>,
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
            jitter_frames: 2,
            bitrate: codec::DEFAULT_BITRATE,
        }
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

pub struct Audio {
    stop: Arc<AtomicBool>,
    encoder: Option<JoinHandle<()>>,
    playout: Option<JoinHandle<Receiver<Incoming>>>,
    ptt: Option<JoinHandle<()>>,
    // Dropping a stream stops its device; kept on the creating thread.
    _mic: cpal::Stream,
    _spk: cpal::Stream,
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
        shared
            .gate
            .open
            .store(settings.ptt.is_none(), Ordering::Relaxed);

        let encoder = match pipeline::spawn_encoder(
            mic.samples,
            EncoderConfig {
                device_rate: mic.device_rate,
                bitrate: settings.bitrate,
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
            spk.samples,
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
            input_name: mic.device_name,
            output_name: spk.device_name,
        })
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
