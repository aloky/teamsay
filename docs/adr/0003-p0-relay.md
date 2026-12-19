# ADR-0003: P0 voice relay

Status: accepted for P0 (spike); channels and users added by ADR-0005 (teamsay-client) · Date: 2026-12-19

## Context
PRD §16 P0 asks for a technical spike: QUIC datagrams between two clients through a
server, with latency measured. PRD §7.1: the server forwards Opus frames without
decoding or mixing and stamps an authoritative sender.

## Decision
- `teamsay-server serve` accepts QUIC connections (transport from `teamsay-client`
  `crates/transport`, ADR-0001/0002) and assigns each a `sender_id` (non-zero, never
  reused while in use).
- Each client voice datagram is validated (`ClientVoice::decode`), re-encoded **once**
  with the sender's id, and the same `Bytes` is sent to every other peer. The sender
  never receives its own frames. Anything else (server-kind packets, wrong version,
  truncated, oversized) is dropped.
- Limits: `--max-peers` (default 100, PRD §13), refused at accept time before the
  handshake; 100 datagrams/s per peer (2× the nominal 50), fixed one-second window.
- Sending is fire-and-forget: a full send buffer drops the frame, as packet loss would.
- The certificate is created in `--data-dir` on first start; `teamsay-server fingerprint`
  prints the value clients confirm.

**P0 only:** one shared room, no authentication, no channels. The server logs a warning
at start. PRD §9 (no voice before authentication and channel join) is implemented in P1/P2;
this build must not be exposed publicly.

## Measurements
`examples/relay_probe.rs`: two clients in one process, sender emits an 80-byte frame every
20 ms, receiver timestamps arrivals with the same clock. Release build, server as a
separate process, localhost.

| Run | Frames | Loss | p50 | p95 | p99 | max |
|---|---|---|---|---|---|---|
| Loopback, 30 s | 1500 | 0.00% | 0.148 ms | 0.233 ms | 0.294 ms | 2.141 ms |

Machine: AMD Ryzen 7 7800X3D (16 logical cores), 31 GiB RAM, Windows 10 Pro 19045.

This is the relay + QUIC + OS loopback share of latency only. It does **not** include
audio capture, Opus, jitter buffer or playback, and no real network. It does not show
that the PRD §13 mouth-to-ear target is met; that needs the end-to-end audio test.

## Not yet measured
- RTT 20/80/150 ms, jitter, loss 1–10 %, reorder (PRD §15) — needs a network emulator
  (e.g. clumsy on Windows, `tc netem` on Linux).
- Server CPU/RAM/egress at 100 peers and 20 speakers (PRD §13) — needs a load client.
- Mouth-to-ear with real audio — needs the audio spike client.
