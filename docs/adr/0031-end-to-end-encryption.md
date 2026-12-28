# ADR-0031: End-to-end encryption of voice and chat

Date: 2026-12-28. Status: accepted.

## Context

TLS 1.3 protects the way to the server, but the server saw voice and chat in the open. Whoever runs it,
or breaks into it, could listen; with public lobbies that is somebody the users do not know. And on the
first connection without an invite link any certificate was accepted.

## Decision

Clients encrypt for each other, inside TLS. The server hands on what it cannot read. All primitives come
from aws-lc-rs, which is there for TLS already.

- **Session key.** For every connection a client makes a new X25519 key and signs it with its Ed25519
  identity key, together with the fingerprint of the certificate it sees (`SealCard`). The server
  gives everybody the identity key and the card of everybody else.
- **Bound to the certificate.** A card is worth nothing on another server. Somebody in the middle who
  passes on the real cards under a certificate of their own is noticed: they are not genuine there,
  nothing is sent and the client says so. This does not make the first connection safe, see below.
- **Pair keys.** X25519, then HKDF-SHA-256 over both identities, both session keys and the
  certificate: one AES-256-GCM key for each direction. The nonce is a counter that only grows; a
  receiver refuses an old one, so the server cannot repeat messages.
- **Voice.** Each speaker has a random AES-256-GCM key and wraps it for everybody in the channel. A new
  one is made when somebody comes or goes (at most twice a second), when the speaker changes the channel
  (the old one is dropped at once) and every 10 minutes. It is used 300 ms after it was sent. Frames
  carry key id and counter, 24 bytes with the tag; repeated frames are refused. Epoch, sequence and
  timestamp are authenticated.
- **Chat.** Each message has a key of its own, wrapped for every receiver together with a hash of the
  encrypted text.
- **Safety code.** 60 digits from both identity keys, the same for both people. Who has compared it is
  marked in the client (`compared`). Another key under the name of such a person gives a warning.
- **No way without.** Control protocol 7 and voice format 2 are always encrypted. Were it optional, a
  server could say that the others are old.
- **The public lobby server's fingerprint is in the app**, so that its first connection is checked too.

## What it does not do

- The server still sees who is online, nicknames, channels, when and how much somebody speaks or writes,
  IP addresses, and the passwords of server and channels.
- A server can let somebody in. They get keys, but they are visible in the channel like anybody else.
- Until codes are compared, a dishonest server can invent both ends: give each of two people a key of
  its own under the other's name. So can somebody who takes the place of the server on a first
  connection without an invite link. Such keys are genuine for the client, there is no warning; only the
  safety code shows it (`crates/session/tests/hostile.rs`).
- Voice frames are not signed one by one. Somebody in the channel who works together with the server could
  speak under another's name to the others there.
- For up to 800 ms after somebody has left, the old key is still in use. An honest server sends them
  nothing in that time.
- The inner layer is not post-quantum; the TLS around it is, where both sides offer X25519MLKEM768. It
  protects against others who record the network, not against the server.
- A computer that is broken into is outside of this. Keys are in the memory of the process.
- Nobody from outside has reviewed the design.

## Consequences

- Clients and servers before this version cannot talk to those after it: both get a version error.
- The owner's button for updating the server needs a connection, so it has to be pressed with the old
  client, before the client is updated.
- The server no longer checks the text of messages, only their size. The receiving client does.
- 9.6 kbit/s more for each voice stream.
- With n people in a channel somebody coming or going leads to about n² small messages (100 bytes each).
- `teamsay-spike bench` and `latency` measure without this layer.
