# ADR-0005: Control protocol — nickname, channels, users, chat

Status: accepted · Date: 2026-12-19

## Context
The desktop client follows the TeamSpeak layout: a server tree with channels and the
users in them, a chat, mute/deafen state of everyone. The P0 relay (ADR-0003) knew
nothing of that: every connection was an anonymous sender in one room. PRD §9 asks for
control messages on a reliable stream and no voice before the user has joined a channel.

## Decision
- After the QUIC handshake the client opens **one bidirectional stream** and sends
  `Hello { version, nickname }`. The server answers `Welcome { version, user_id,
  server_name, channels, users }` or `Refused { reason }` and closes. Until `Welcome`,
  voice datagrams of that connection are dropped. `Hello` must arrive within 5 s.
  *Version 2* ([ADR-0009](0009-client-identity.md)) adds the public key to `Hello` and a
  `Challenge` / `Authenticate` exchange before `Welcome`; the whole handshake must
  finish within 5 s, and `user_id` is persistent per key.
  *Version 3* ([ADR-0011](0011-control-replies-and-revisions.md)) adds request ids with
  replies, event revisions, snapshots and ping.
- Framing: `len: u32 BE` + body (`tag: u8` + fields), at most 64 KiB, 128 KiB since
  [ADR-0018](0018-custom-roles.md)
  (`MAX_CONTROL_FRAME_SIZE`). Integers big-endian, `bool` 0/1, strings `u16` length +
  UTF-8, lists `u16` count + items. Trailing bytes, unknown tags and invalid values are
  errors; a malformed frame from a client ends its session. Hand-written encoding
  (`crates/protocol/src/control.rs`): no new dependency, explicit and easy to fuzz.
- Client → server: `Hello`, `Join { channel }`, `SetState { muted, deafened }`,
  `Chat { target: Server | Channel, text }`.
  Server → client: `Welcome`, `Refused`, `UserJoined`, `UserLeft`, `UserMoved`,
  `UserState`, `Chat { from, target, text }`. The server echoes the sender's own
  `UserMoved`, `UserState` and `Chat`, so the client shows only confirmed state.
- `user_id` equals the voice `sender_id` (ADR-0001), so a voice frame maps to a user
  without another lookup.
- Voice is relayed only to users **in the sender's channel** who are **not deafened**;
  voice from **muted** users is dropped by the server too (not only by the client).
- Validation: nickname 1–32 characters, no control characters, unique ignoring case;
  chat 1–1000 characters; channel names 1–40, server name 1–64. Control messages are
  limited to 20/s per user; a user whose control queue (256 frames) is full is
  disconnected instead of buffering without bound.
- Channels come from the server command line (`--channel`, repeatable); new users join
  the first. Persistent channels, permissions and authentication come later (PRD §9).
- The client side of the handshake is `teamsay_transport::control::hello`, used by the
  desktop app, the spike and the server tests.

## Consequences
- The server tests cover: welcome snapshot and join/leave events, refused nicknames,
  voice confined to a channel, mute/deafen on the server, channel vs server chat,
  no voice before `Hello`, forged/malformed datagrams, rate limit, capacity.
- Still **no authentication**: anyone with address and fingerprint can join under any
  free nickname. Do not expose a server publicly until PRD §9 authentication lands.
- `CONTROL_VERSION = 1`; a mismatch is refused with `VersionMismatch`.
