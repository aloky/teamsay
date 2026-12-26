# ADR-0023: Noise suppression

Status: accepted · Date: 2026-12-26

## Context
Fans and keyboards reach everybody in the channel, and open a microphone that opens by voice.

## Decision
- **RNNoise** through `nnnoiseless`, its version in Rust: no C code to build, and the network is part of
  the program. The sound does not leave the computer.
- It works **before the loudness is measured**, so the meter, the threshold and the microphone check
  all show what others get. It also listens while the push-to-talk key is up, so that it knows the noise when
  the key is pressed. Not while muted.
- RNNoise also says how likely a voice is. "When I talk" opens the microphone only from 50 % on.
- **On by default**, also for those who update. A switch in the settings turns it off, for music.

## Limits
- 10 ms more delay.
- Other people talking in the room are voices too and stay.
- Sharp hiss is only made quieter.
- No echo cancellation (added in ADR-0027).

## Verification
A generated voice at -28 dBFS, mixed with generated noise, on one computer (level in the pauses):

| Noise | Before | After |
|---|---|---|
| Fan | -39 dB | -74 dB |
| Hiss | -45 dB | -56 dB |
| Key strokes | -33 dB | -43 dB |

- The voice lost 0.2 dB. The processor needed 0.4 % of one core.
- "When I talk" with key strokes: open in vain in 14 of 330 frames, without the 50 % rule in 329. It lost
  up to 5 of 424 frames of speech.
- Not measured with real microphones yet.
