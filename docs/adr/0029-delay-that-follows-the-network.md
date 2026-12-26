# ADR-0029: The voice delay follows the network; only what changes is drawn

Date: 2026-12-26. Status: accepted. Replaces the fixed 40 ms buffer of
[ADR-0004](0004-p0-audio-pipeline.md) and adds to [ADR-0016](0016-drawing-without-a-graphics-driver.md).

## Context

Every voice waited 40 ms so that late packets could still be played. Where packets come more
unevenly than that, on Wi-Fi or mobile networks, words were chopped. After a stall of the network all
that had been held up was played, and the delay stayed that long until the person paused.

The window was drawn as a whole for every frame, however little of it had changed.

## Decision

Voice (`crates/audio/src/jitter.rs`):

- If no frame is there when one is due, the buffer waits for it and conceals the gap. What comes then is
  played, so the delay grows by as much as the network was late.
- If every frame of the last 5 s has waited for 30 ms or more, one that is quieter than -50 dBFS is
  left out. If that was too early, the next try waits twice as long, up to a minute.
- At most 6 frames (120 ms) wait. After a longer stall the oldest are left out.
- A talk spurt starts with the depth learnt before, at least the 40 ms as until now.
- The two audio threads sleep until 10 ms before a device can need them, then look every 2 ms.
  Before, they always looked every 2 ms.

Window (`apps/desktop/src/raster.rs`):

- For squares of 32 pixels a number is made of all triangles that touch them. Only where it differs from the
  last frame are pixels drawn. Not on macOS, where every frame gets a new buffer.
- Triangles up to 12 pixels wide are filled without divisions.

## Measurements

`teamsay-spike bench`, virtual audio devices, client and server on one computer, 45 s each, one run.
The variation is per hop and random. "Repaired" are frames rebuilt or concealed, of 2350.

| Network | Repaired before | now | Heard pulses before | now | Delay p50 before | now |
|---|---:|---:|---:|---:|---:|---:|
| Even | 0 | 0 | 90 of 90 | 90 of 90 | 76.5 ms | 76.6 ms |
| Up to 30 ms late | 0 | 2 | 90 | 90 | 116.5 ms | 116.6 ms |
| Up to 60 ms late | 325 | 36 | 86 | 90 | 136.5 ms | 156.6 ms |
| Up to 15 ms late, 2 % lost | 84 | 96 | 90 | 90 | 96.5 ms | 96.5 ms (p95 116.5 ms) |

Time to fill the pixels of one frame of the start screen, with its logo in movement
(`speed_of_the_start`, Ryzen 7 7800X3D, without link-time optimisation):

| Window | Before | Now |
|---|---:|---:|
| 360×640 | 2.5 ms | 1.7 ms |
| 720×1280 (200 %) | 3.9 ms | 1.9 ms |

## Consequences

- On an uneven network the voice comes a little later, but whole.
- Lost packets look like late ones while nothing else waits, so losses make the delay grow by a frame at
  times.

## Not checked

With real people on a real Wi-Fi or mobile network; the CPU use of the audio threads.
