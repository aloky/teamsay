//! Opus voice encoder/decoder with the PRD §8 starting parameters.

use opus::{Application, Bitrate, Channels, Signal};
use teamsay_protocol::voice::MAX_OPUS_PAYLOAD;

use crate::{AudioError, FRAME, SAMPLE_RATE};

/// Initial bitrate: PRD §8 says 24–32 kbit/s, to be refined by measurement.
pub const DEFAULT_BITRATE: i32 = 32_000;

pub struct VoiceEncoder {
    enc: opus::Encoder,
    out: Vec<u8>,
}

impl VoiceEncoder {
    pub fn new(bitrate: i32) -> Result<Self, AudioError> {
        let mut enc = opus::Encoder::new(SAMPLE_RATE, Channels::Mono, Application::Voip)?;
        enc.set_bitrate(Bitrate::Bits(bitrate))?;
        enc.set_signal(Signal::Voice)?;
        // In-band FEC lets the receiver rebuild a lost frame from the next one.
        enc.set_inband_fec(true)?;
        enc.set_packet_loss_perc(5)?;
        Ok(Self {
            enc,
            out: vec![0; MAX_OPUS_PAYLOAD],
        })
    }

    /// Encodes one 20 ms frame; the result always fits a voice datagram.
    pub fn encode(&mut self, pcm: &[f32; FRAME]) -> Result<&[u8], AudioError> {
        let n = self.enc.encode_float(pcm, &mut self.out)?;
        Ok(&self.out[..n])
    }

    /// Starts a new talk spurt without carrying over prediction state.
    pub fn reset(&mut self) -> Result<(), AudioError> {
        Ok(self.enc.reset_state()?)
    }
}

pub struct VoiceDecoder {
    dec: opus::Decoder,
}

impl VoiceDecoder {
    pub fn new() -> Result<Self, AudioError> {
        Ok(Self {
            dec: opus::Decoder::new(SAMPLE_RATE, Channels::Mono)?,
        })
    }

    pub fn decode(&mut self, packet: &[u8], out: &mut [f32; FRAME]) -> Result<(), AudioError> {
        self.dec.decode_float(packet, out, false)?;
        Ok(())
    }

    /// Rebuilds the frame *before* `next_packet` from its in-band FEC data.
    pub fn decode_fec(
        &mut self,
        next_packet: &[u8],
        out: &mut [f32; FRAME],
    ) -> Result<(), AudioError> {
        self.dec.decode_float(next_packet, out, true)?;
        Ok(())
    }

    /// Packet loss concealment for a frame with no data at all.
    pub fn conceal(&mut self, out: &mut [f32; FRAME]) -> Result<(), AudioError> {
        self.dec.decode_float(&[], out, false)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(frame_index: usize) -> [f32; FRAME] {
        let mut f = [0.0; FRAME];
        for (i, s) in f.iter_mut().enumerate() {
            let t = (frame_index * FRAME + i) as f32 / SAMPLE_RATE as f32;
            *s = (2.0 * std::f32::consts::PI * 440.0 * t).sin() * 0.3;
        }
        f
    }

    fn energy(f: &[f32]) -> f32 {
        f.iter().map(|s| s * s).sum::<f32>() / f.len() as f32
    }

    #[test]
    fn round_trip_keeps_the_signal_and_fits_a_datagram() {
        let mut enc = VoiceEncoder::new(DEFAULT_BITRATE).unwrap();
        let mut dec = VoiceDecoder::new().unwrap();
        let mut out = [0.0; FRAME];
        for i in 0..20 {
            let packet = enc.encode(&tone(i)).unwrap().to_vec();
            assert!(!packet.is_empty() && packet.len() <= MAX_OPUS_PAYLOAD);
            // ~32 kbit/s at 50 frames/s is ~80 bytes; allow VBR headroom.
            assert!(packet.len() < 200, "frame of {} bytes", packet.len());
            dec.decode(&packet, &mut out).unwrap();
        }
        let e_in = energy(&tone(19));
        let e_out = energy(&out);
        assert!(
            e_out > e_in * 0.5 && e_out < e_in * 1.5,
            "{e_out} vs {e_in}"
        );
    }

    #[test]
    fn fec_and_plc_produce_audio_for_a_lost_frame() {
        let mut enc = VoiceEncoder::new(DEFAULT_BITRATE).unwrap();
        let mut dec = VoiceDecoder::new().unwrap();
        let mut out = [0.0; FRAME];
        let packets: Vec<Vec<u8>> = (0..12)
            .map(|i| enc.encode(&tone(i)).unwrap().to_vec())
            .collect();
        for p in &packets[..10] {
            dec.decode(p, &mut out).unwrap();
        }
        // Frame 10 lost: rebuild from frame 11's FEC.
        dec.decode_fec(&packets[11], &mut out).unwrap();
        assert!(
            energy(&out) > energy(&tone(10)) * 0.2,
            "FEC output too quiet"
        );
        dec.decode(&packets[11], &mut out).unwrap();
        // Nothing at all: concealment still yields a plausible continuation.
        dec.conceal(&mut out).unwrap();
        assert!(energy(&out) > 0.0);
    }
}
