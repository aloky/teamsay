//! Speaker output: mono 48 kHz ring → device callback, copied to every channel.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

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
}

pub struct Playback {
    /// Keep alive on the thread that created it; dropping it stops playback.
    pub stream: cpal::Stream,
    /// Mono 48 kHz samples for the device.
    pub samples: rtrb::Producer<f32>,
    pub device_name: String,
    pub stats: Arc<PlaybackStats>,
}

/// Opens `device` at 48 kHz with its default channel count. On WASAPI the shared-mode
/// engine converts to the device's mix rate, so 48 kHz is always accepted.
pub fn start(device: &cpal::Device) -> Result<Playback, AudioError> {
    let supported = device.default_output_config()?;
    let config = cpal::StreamConfig {
        channels: supported.channels(),
        sample_rate: SAMPLE_RATE,
        buffer_size: cpal::BufferSize::Default,
    };
    // Four frames of room; the playout thread keeps it far less full than that.
    let (producer, consumer) = rtrb::RingBuffer::new(FRAME * 4);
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
        move |_err| {
            err_stats.errors.fetch_add(1, Ordering::Relaxed);
        },
        None,
    )?;
    Ok(stream)
}
