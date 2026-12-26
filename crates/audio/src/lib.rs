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
