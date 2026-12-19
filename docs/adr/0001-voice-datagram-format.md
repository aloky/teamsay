# ADR-0001: Voice datagram format

Status: accepted (P0) · Date: 2026-12-19

## Context
PRD §9 lists the fields of a voice datagram (kind, version, stream_epoch, sequence u32,
timestamp u32, Opus payload) and requires the server to stamp an authoritative
`sender_id` without trusting the client. It leaves the byte layout open.

## Decision
Two distinct packet kinds, big-endian, fixed headers:

| Kind | Direction | Header | Layout |
|---|---|---|---|
| `0x01` | client → server | 12 B | kind u8, version u8, epoch u16, seq u32, ts u32 |
| `0x02` | server → client | 16 B | kind u8, version u8, epoch u16, sender_id u32, seq u32, ts u32 |

- The client packet has **no sender field**, so there is nothing to forge. The server
  builds a `0x02` packet from the session's user id. A `0x01` packet is never accepted
  where a `0x02` is expected.
- `stream_epoch` is `u16`: it only needs to distinguish recent stream restarts.
- A voice datagram is at most **1100 bytes**. PRD §9's 1200-byte initial bound is the QUIC
  packet: QUIC guarantees 1200-byte packets on every path, and after QUIC headers, the
  AEAD tag and the DATAGRAM frame header Quinn 0.11 offers 1162 bytes of datagram payload
  (measured on loopback before path MTU discovery; 1414 after it). 1100 leaves a margin
  for longer connection IDs. The transport refuses a connection whose datagram limit is
  below 1100.
- Max Opus payload is `1100 − 16 = 1084` bytes, enforced on the client packet too, so the
  relayed packet never exceeds the limit. A 20 ms frame at 32 kbit/s is about 80 bytes.
- Decoding checks the total length first, then kind and version, then the header length.
  An empty payload is rejected. Nothing is allocated before the checks pass.
- Sequence and timestamp comparisons wrap (`teamsay_protocol::seq`). The 48 kHz
  timestamp wraps after ~24.8 h, so wrap handling is exercised by tests.

## Consequences
- 12/16 bytes of overhead per 20 ms frame (≈ 4.8/6.4 kbit/s on top of 24–32 kbit/s Opus).
- Changing the layout requires bumping `VOICE_VERSION`.
- Not yet validated: the datagram limit on real networks with tunnels/VPNs (P0 spike).
