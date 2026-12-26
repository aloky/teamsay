//! Speaker output: mono ring at the device rate → device callback, copied to every channel.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};

use crate::{AudioError, FRAME, SAMPLE_RATE};

#[derive(Debug, Default)]
pub struct PlaybackStats {
    /// Frames delivered to the most recent callback (device buffer size).
    pub callback_frames: AtomicU32,
    /// Callbacks that ran out of samples. The playout thread always supplies
    /// audio (silence included), so any underrun is a real glitch.
    pub underruns: AtomicU64,
    pub errors: AtomicU64,
    /// The device is gone or has changed: the stream is silent until opened again.
    pub lost: AtomicBool,
}

pub struct Playback {
    /// Keep alive on the thread that created it; dropping it stops playback.
    pub stream: cpal::Stream,
    /// Mono samples at `device_rate`.
    pub samples: rtrb::Producer<f32>,
    pub device_rate: u32,
    pub device_name: String,
    pub stats: Arc<PlaybackStats>,
}

/// Opens `device` with its default channel count. On WASAPI the shared-mode engine converts
/// to the device's mix rate, so 48 kHz is always accepted. On macOS cpal would switch the
/// device itself to 48 kHz, for all programs, and fail with "Sample rate update timed out"
/// where the device does not follow: there it is opened at the rate it has.
pub fn start(device: &cpal::Device) -> Result<Playback, AudioError> {
    crate::open(|| try_start(device))
}

fn try_start(device: &cpal::Device) -> Result<Playback, AudioError> {
    let supported = device.default_output_config()?;
    let device_rate = if cfg!(target_os = "macos") {
        supported.sample_rate()
    } else {
        SAMPLE_RATE
    };
    let config = cpal::StreamConfig {
        channels: supported.channels(),
        sample_rate: device_rate,
        buffer_size: cpal::BufferSize::Default,
    };
    // At least four frames of room; the playout thread keeps it far less full than that.
    let room = (device_rate as usize / 50).max(FRAME) * 4;
    let (producer, consumer) = rtrb::RingBuffer::new(room);
    let stats = Arc::new(PlaybackStats::default());

    let stream = match supported.sample_format() {
        SampleFormat::F32 => build::<f32>(device, &config, consumer, &stats)?,
        SampleFormat::I16 => build::<i16>(device, &config, consumer, &stats)?,
        SampleFormat::I32 => build::<i32>(device, &config, consumer, &stats)?,
        SampleFormat::U16 => build::<u16>(device, &config, consumer, &stats)?,
        other => return Err(AudioError::UnsupportedFormat(other.to_string())),
    };
    stream.play()?;

    Ok(Playback {
        stream,
        samples: producer,
        device_rate,
        device_name: device.to_string(),
        stats,
    })
}

fn build<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut consumer: rtrb::Consumer<f32>,
    stats: &Arc<PlaybackStats>,
) -> Result<cpal::Stream, AudioError>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    let cb_stats = Arc::clone(stats);
    let err_stats = Arc::clone(stats);
    let stream = device.build_output_stream::<T, _, _>(
        *config,
        move |data: &mut [T], _| {
            // Realtime: no allocation, no locks. Missing samples play as silence.
            cb_stats
                .callback_frames
                .store((data.len() / channels) as u32, Ordering::Relaxed);
            let mut starved = false;
            for frame in data.chunks_exact_mut(channels) {
                let sample = consumer.pop().unwrap_or_else(|_| {
                    starved = true;
                    0.0
                });
                frame.fill(T::from_sample_(sample));
            }
            if starved {
                cb_stats.underruns.fetch_add(1, Ordering::Relaxed);
            }
        },
        move |err| {
            err_stats.errors.fetch_add(1, Ordering::Relaxed);
            if crate::is_fatal(&err) {
                err_stats.lost.store(true, Ordering::Relaxed);
            }
        },
        None,
    )?;
    Ok(stream)
}
