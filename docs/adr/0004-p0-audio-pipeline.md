# ADR-0004: P0 audio pipeline and push-to-talk

Status: accepted for P0 (spike) · Date: 2026-12-19

## Context
PRD §8 defines the voice path; PRD §16 P0 asks to check CPAL, Opus and PTT on Windows
and to measure latency. PRD §7.2: audio callbacks must not block, allocate or lock.

## Decision

### Threads
```text
capture callback ─ring(rtrb)→ encoder thread ─→ network task (Tokio) ─QUIC→ relay
playback callback ←ring(rtrb)─ playout thread ←─ network task ←QUIC─ relay
```
- **Callbacks** (CPAL) only downmix/copy samples into or out of lock-free SPSC rings.
  No allocation, locks or I/O.
- **Encoder thread**: device rate → 48 kHz mono 20 ms frames (rubato FFT resampler,
  fixed output size), peak meter, PTT gate, Opus encode. Audio captured while not
  transmitting is dropped, so a PTT press starts with fresh audio. A capture backlog
  above ~4 frames is skipped to keep latency bounded.
- **Playout thread**: per-sender jitter buffer + Opus decoder (≤ 64 senders), mixer,
  soft limiter. Paced by the output device: it produces one frame whenever less than
  one frame is queued, so the output clock drives playout.
- **Network task**: encodes/decodes datagrams (ADR-0001); drops instead of blocking
  when a queue is full.

### Parameters (PRD §8 starting values)
- Opus: VOIP, mono, 48 kHz, 20 ms, 32 kbit/s, signal=voice, in-band FEC on,
  expected loss 5 %. Encoder state reset at each talk spurt.
- Each PTT press starts a new `stream_epoch`; the receiver re-prebuffers.
- Jitter buffer: fixed depth, default 2 frames (40 ms), `--jitter-frames`. 640 ms
  reorder window. Missing frame → FEC from the next packet if present, else PLC.
  200 ms without data → sender idle.
- Output opened at 48 kHz: WASAPI shared mode converts to the mix rate. On macOS it is
  opened at the rate of the device and the playout thread resamples (since 0.8.1). Input opened in
  its native format and resampled.

### Libraries
| Need | Crate | Why |
|---|---|---|
| Device I/O | cpal 0.18 | PRD stack; WASAPI on Windows |
| Opus | opus 0.4 (libopus via opusic-sys) | PRD stack; builds with CMake 4 without workarounds |
| Callback ↔ thread rings | rtrb 0.4 | realtime-safe SPSC, no allocation after creation |
| Resampling | rubato 5 (FFT, fixed output) | PRD stack; one 960-sample frame per call |
| PTT | device_query 4 | polls key state (GetAsyncKeyState): no hook, no focus needed |

### Push-to-talk
Key state polled every 5 ms (≤ 5 ms added press latency). Keys by name (`CapsLock`,
`LAlt`, `F13`, …) or `Mouse1`–`Mouse5`. `--open` transmits continuously (VAD is P3).

## Findings
- The default microphone on the test machine (Razer Kiyo) only offers **16 kHz**, so
  resampling is needed in P0, not later. The HyperX headset offers 48 kHz.
- The libopus bundled with opus 0.3 needed `CMAKE_POLICY_VERSION_MINIMUM=3.5` under
  CMake 4; opus 0.4 does not, so the override was removed.

## Measurements
Machine: AMD Ryzen 7 7800X3D, Windows 10 Pro 19045, release build, server on localhost,
input Razer Kiyo (16 kHz → 48 kHz), output via HDMI monitor.

| Run | Result |
|---|---|
| 2 clients via relay, open mic, ~8 s | sent 388, received 389*, FEC 0, PLC 0, late 0, 1–2 output underruns at start-up only |
| Local loopback (no network), 4 s | 186 frames sent and played, no loss |

\* counters sampled at slightly different moments.

**Latency budget** (computed from buffer sizes the devices reported, not measured):
input buffer 10 ms + frame accumulation and Opus look-ahead 26.5 ms + jitter buffer
40 ms + playout queue ≤ 20 ms + output buffer 10 ms ≈ **106 ms**, plus network (relay on
loopback: p95 0.23 ms, server ADR-0003), resampler delay and device-internal latency,
which software cannot see. This suggests the PRD §13 target (≤ 150 ms p95 at RTT ≤ 40 ms)
is reachable, but it is **not measured** yet.

## Not done / open
- **Mouth-to-ear measurement** with an acoustic or cable loopback (PRD §13, §15).
  The voice path without devices is measured in [ADR-0008](0008-p0-measurements.md).
- PTT while a game runs elevated or in exclusive fullscreen — test by hand.
- Clock drift between sender microphone and receiver output is not compensated. With
  PTT each spurt restarts the buffer; long open-mic sessions will slowly gain or lose
  jitter depth. Adaptive jitter buffer (40–120 ms) with drift handling is P2.
- Device hotplug and default-device changes (PRD §15) — P3.
- Reconnect after a connection loss (US-05) — the spike exits; P1.
- VAD, gain, noise suppression — P3 and later.
