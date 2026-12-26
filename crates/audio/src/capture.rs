//! Microphone capture: device callback → mono f32 ring at the device rate.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};

use crate::AudioError;

/// Counters written by the capture callback.
#[derive(Debug, Default)]
pub struct CaptureStats {
    /// Samples dropped because the encoder thread fell behind.
    pub overruns: AtomicU64,
    /// Frames delivered by the most recent callback (device buffer size).
    pub callback_frames: AtomicU32,
    pub errors: AtomicU64,
    /// The device is gone or has changed: the stream is silent until opened again.
    pub lost: AtomicBool,
}

pub struct Capture {
    /// Keep alive on the thread that created it; dropping it stops capture.
    /// (`cpal::Stream` is not `Send` on every platform.)
    pub stream: cpal::Stream,
    /// Mono samples at `device_rate`.
    pub samples: rtrb::Consumer<f32>,
    pub device_rate: u32,
    pub device_name: String,
    pub stats: Arc<CaptureStats>,
}

/// Opens `device` in its native format; channels are averaged to mono in the callback.
/// Half a second of buffering absorbs scheduling hiccups of the encoder thread.
pub fn start(device: &cpal::Device) -> Result<Capture, AudioError> {
    crate::open(|| try_start(device))
}

fn try_start(device: &cpal::Device) -> Result<Capture, AudioError> {
    let supported = device.default_input_config()?;
    let config: cpal::StreamConfig = supported.config();
    let device_rate = config.sample_rate;
    let (producer, consumer) = rtrb::RingBuffer::new(device_rate as usize / 2);
    let stats = Arc::new(CaptureStats::default());

    let stream = match supported.sample_format() {
        SampleFormat::F32 => build::<f32>(device, &config, producer, &stats)?,
        SampleFormat::I16 => build::<i16>(device, &config, producer, &stats)?,
        SampleFormat::I32 => build::<i32>(device, &config, producer, &stats)?,
        SampleFormat::U16 => build::<u16>(device, &config, producer, &stats)?,
        other => return Err(AudioError::UnsupportedFormat(other.to_string())),
    };
    stream.play()?;

    Ok(Capture {
        stream,
        samples: consumer,
        device_rate,
        device_name: device.to_string(),
        stats,
    })
}

fn build<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut producer: rtrb::Producer<f32>,
    stats: &Arc<CaptureStats>,
) -> Result<cpal::Stream, AudioError>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = config.channels as usize;
    let scale = 1.0 / channels as f32;
    let cb_stats = Arc::clone(stats);
    let err_stats = Arc::clone(stats);
    let stream = device.build_input_stream::<T, _, _>(
        *config,
        move |data: &[T], _| {
            // Realtime: no allocation, no locks.
            cb_stats
                .callback_frames
                .store((data.len() / channels) as u32, Ordering::Relaxed);
            for frame in data.chunks_exact(channels) {
                let mono = frame.iter().map(|&s| s.to_sample::<f32>()).sum::<f32>() * scale;
                if producer.push(mono).is_err() {
                    cb_stats.overruns.fetch_add(1, Ordering::Relaxed);
                }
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
