//! TeamSay audio pipeline (PRD §8).
//!
//! ```text
//! mic → [capture callback] → ring → [encoder thread] resample 48 kHz mono
//!     → echo cancellation → noise suppression → Opus
//! datagram → [playout thread] jitter buffer per sender → Opus decode/FEC/PLC
//!          → equal loudness → mix → limiter → ring → [playback callback] → speakers
//! ```
//!
//! Audio callbacks only move samples between lock-free rings: no locks, no
//! allocation, no I/O (PRD §7.2). All other work runs on ordinary threads.

pub mod capture;
pub mod codec;
pub mod denoise;
pub mod devices;
pub mod echo;
pub mod jitter;
pub mod level;
pub mod leveler;
pub mod mixer;
pub mod playback;
pub mod resample;

/// Pipeline sample rate.
pub const SAMPLE_RATE: u32 = teamsay_protocol::SAMPLE_RATE;
/// Samples per 20 ms frame at 48 kHz, mono.
pub const FRAME: usize = teamsay_protocol::FRAME_SAMPLES as usize;

#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    #[error("no audio device matches {0:?}")]
    NoDevice(String),
    #[error("audio device error: {0}")]
    Device(#[from] cpal::Error),
    #[error("unsupported sample format {0}")]
    UnsupportedFormat(String),
    #[error("opus error: {0}")]
    Opus(#[from] opus::Error),
    #[error("resampler error: {0}")]
    Resampler(String),
}

/// The stream has ended for good and has to be opened again. Other errors are glitches, or
/// tell that it goes on with another device.
fn is_fatal(e: &cpal::Error) -> bool {
    use cpal::ErrorKind as K;
    matches!(
        e.kind(),
        K::DeviceNotAvailable | K::StreamInvalidated | K::HostUnavailable
    )
}

/// Opens a device, on macOS with a second and third try. The rate of a Bluetooth headset
/// changes there while its microphone starts: what was read a moment ago no longer fits,
/// and `attempt` has to read it again.
fn open<T>(mut attempt: impl FnMut() -> Result<T, AudioError>) -> Result<T, AudioError> {
    let retries = if cfg!(target_os = "macos") { 2 } else { 0 };
    for _ in 0..retries {
        match attempt() {
            Err(AudioError::Device(_)) => {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            done => return done,
        }
    }
    attempt()
}

#[cfg(test)]
mod tests {
    use super::FRAME;

    /// Not a test: what each step costs for one frame of 20 ms, in microseconds. Run it with
    /// `--release`.
    #[test]
    #[ignore = "measures"]
    fn speed_of_every_step() {
        const FRAMES: u32 = 1000;
        let mut x = 0x2545_f491u32;
        let mut noise = || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x as f32 / u32::MAX as f32 - 0.5) * 0.2
        };
        let sound: Vec<[f32; FRAME]> = (0..FRAMES)
            .map(|_| std::array::from_fn(|_| noise()))
            .collect();
        let time = |name: &str, step: &mut dyn FnMut(&mut [f32; FRAME])| {
            let mut frames = sound.clone();
            let start = std::time::Instant::now();
            frames.iter_mut().for_each(step);
            println!("{name}: {} us", (start.elapsed() / FRAMES).as_micros());
        };
        let mut echo = super::echo::EchoCanceller::default();
        time("echo", &mut |f| {
            echo.played(&f.clone());
            echo.process(f);
        });
        let mut quiet = super::echo::EchoCanceller::default();
        time("echo, nothing played", &mut |f| {
            quiet.played(&[0.0; FRAME]);
            quiet.process(f);
        });
        let mut denoiser = super::denoise::Denoiser::default();
        time("noise", &mut |f| {
            denoiser.process(f);
        });
        let mut encoder = super::codec::VoiceEncoder::new(super::codec::DEFAULT_BITRATE).unwrap();
        let mut packets = Vec::new();
        time("encode", &mut |f| {
            packets.push(encoder.encode(f).unwrap().to_vec());
        });
        let mut decoder = super::codec::VoiceDecoder::new().unwrap();
        let mut at = packets.iter();
        time("decode", &mut |f| {
            decoder.decode(at.next().unwrap(), f).unwrap();
        });
        let mut resampler = super::resample::FrameResampler::new(44_100).unwrap();
        time("resample", &mut |f| {
            resampler.input_buffer().fill(0.1);
            resampler.process(f).unwrap();
        });
    }
}
