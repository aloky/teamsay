# ADR-0008: P0 measurements — voice path latency, loss, client CPU and RAM

Status: measured · Date: 2026-12-19

## Context
PRD §16 P0 asks for two clients over CPAL/Opus/QUIC datagrams, a latency measurement
and a check of PTT and GUI on Windows; §20 asks for an ADR with measurements and
forbids presenting targets as achieved. The acoustic mouth-to-ear test (`teamsay-spike
latency`, ADR-0004) needs a person with speakers next to the microphone; this ADR adds
what can be measured without one, and says what is still missing.

## Method
**`teamsay-spike bench ADDR FINGERPRINT`** (`apps/spike/src/bench.rs`): two users in
one channel on a real `teamsay-server`. The audio devices are replaced by virtual ones
that run at real-time pace in 10 ms blocks, like a sound card callback:

```text
virtual mic (pulse every 500 ms) → encoder thread (real) → QUIC → server → QUIC
  → playout thread (real: jitter buffer, Opus decode/FEC/PLC, mixer) → virtual speaker
```

Both virtual devices share one clock, so every pulse gives one latency. Included: the
10 ms input block, 20 ms frame, Opus look-ahead, network, relay, jitter buffer, playout
queue. **Not included**: device and driver latency beyond one 10 ms block on each side
(WASAPI buffering, ADC/DAC) and air; the virtual microphone runs at 48 kHz, so the
16 → 48 kHz resampler of the test microphone is not included either.

**Network impairment** (`apps/spike/src/impair.rs`): `--delay-ms D --jitter-ms J
--loss-pct L` puts a UDP proxy between both clients and the server. Each datagram on
each hop is dropped with probability L or delayed by D + uniform(0, J). Voice crosses
two hops (speaker → server → listener), so each client's RTT is ≈ 2·D and
mouth-to-ear network time ≈ 2·D; end-to-end loss ≈ 2·L. The proxy uses its own
thread with a spin-wait: Tokio's and Condvar's timers follow the ~15 ms Windows
system tick, which first added ~15 ms per hop to every packet (found and fixed; a test
checks two 20 ms hops arrive within 40–45 ms).

Setup: AMD Ryzen 7 7800X3D (8 cores / 16 threads), Windows 10 Pro 19045, NVIDIA GPU,
release builds, server on localhost, jitter buffer 2 frames (default), Opus 32 kbit/s.
Each run: 2 s warm-up, then 20 s = 40 pulses, 1100 frames.

## Results: latency and loss

| Network (per client RTT, end-to-end loss, per-hop jitter) | p50 of 3 runs | p95 of 3 runs | Frames lost after FEC (PLC) |
|---|---|---|---|
| Local, no impairment | 76.6 / 76.6 / 76.6 ms | 76.6 / 76.6 / 76.6 ms | 0 |
| RTT 40 ms, ~1 %, 0–5 ms | 116.6 / 116.5 / 116.6 ms | 116.6 / **146.5** / 116.6 ms | 0 |
| RTT 80 ms, ~5 %, 0–10 ms | 186.6 / 156.5 / 156.5 ms | 186.6 / 156.5 / 156.8 ms | 0.4–3 % |
| RTT 150 ms, ~10 %, 0–20 ms | 236.6 / 256.6 / 236.5 ms | 236.6 / 256.8 / 236.8 ms | 1–6 % |

- Latency ≈ **76.6 ms + one-way network + 0–20 ms**. 76.6 ms matches the budget: 10 ms
  block + 20 ms frame + ~6.5 ms Opus look-ahead + 40 ms jitter buffer.
- Within a run latency is constant: the jitter buffer has a fixed depth, so its delay
  is set by the arrival of the first packet; runs differ by one frame (20 ms) for that
  reason. No packet arrived too late for the buffer ("late" 0) in any run.
- One of 12 runs (RTT 40) had 3 underruns at the virtual speaker; latency then stayed
  30 ms higher for the rest of the run (p95 146.5 ms). Cause not found yet: the playout
  thread was late by ≥ 20 ms, which also happens with a real device. Kept in the
  table, not discarded.
- FEC recovers most single losses: at ~10 % loss 1–6 % of frames still need PLC.

**PRD §13 target** (mouth-to-ear p95 ≤ 150 ms at RTT ≤ 40 ms, loss ≤ 1 %): the part
measured here is 116.6 ms (146.5 ms in the run with underruns). Device latency must be
added; ADR-0004 found device buffers of ~10 ms each on the test machine, but driver
and converter latency is unknown. **The target is not confirmed**; it needs the
acoustic test. The main lever if it misses is the fixed 40 ms jitter buffer
(adaptive 40–120 ms buffer: P2; 1 frame on good networks would save 20 ms).

## Results: desktop client CPU and RAM
The desktop client (window or tray) in the bench's channel, hearing one speaker (the
bench sender, continuous). CPU = process CPU time over 30 s ÷ wall time;
RAM = private working set (Task Manager).

| State | CPU, % of one core | % of all 16 threads | RAM |
|---|---:|---:|---:|
| Window open, connected, nobody talks | 3.1 % | 0.20 % | 17.7 MiB |
| Window open, one speaker | 3.9 % | 0.24 % | 18.8 MiB |
| In tray, one speaker | 0.68 % | 0.04 % | 2.5 MiB |

PRD §13 asks ≤ 5 % of a 4-core reference PC with one speaker. The test machine is much
faster than such a PC; **not verified on reference hardware**.

Found on the way (ADR-0006): with vsync on, the NVIDIA driver busy-waits inside
SwapBuffers, and the window cost ~10 % of a core while idle. Vsync is now off and the
shell caps frames at 60 fps instead (egui requests back-to-back frames during hover
animations; uncapped that was 1000–2500 frames per second while the mouse moved over
the window).

## Still open for P0
- **Acoustic mouth-to-ear** with real devices: `teamsay-spike latency ADDR FINGERPRINT`
  with speakers next to the microphone (needs a person and a quiet room).
- **PTT while a game runs** (elevated, exclusive fullscreen): by hand.
- The cause of the playout underrun in one run.
