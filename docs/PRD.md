# TeamSay — Product Requirements Document

Version: 1.0 | Date: 2026-12-19 | Status: draft requirements

## 1. Concept
TeamSay is an independent desktop client-server voice service for gaming teams and communities. The client and the server are written in Rust. No WebView, no Electron, no mandatory cloud registration and no mobile apps within the current project.

## 2. Goals
- Quick connection to one's own or someone else's server.
- Low latency, stable voice, economical use of resources.
- Self-hosting without depending on the developer's infrastructure.
- Managed voice channels, access rights and moderation.

Target audience: gaming clans, friends, small communities, game server administrators.

## 3. MVP scope
Included: connection by address, local identity, channel tree, voice, push-to-talk, voice activation, mute/deafen, per-user volume, device settings, favourite servers, basic roles, kick/ban, server and channel passwords, connection diagnostics.
Not included: mobile and web clients, video, screen sharing, file transfer, a directory of people's own servers (temporary public lobbies are listed, ADR-0030), cloud accounts, payments, compatibility with the TeamSpeak protocol.

## 4. Platforms
Windows 11 x64 is the MVP priority; macOS ARM64/x64 and Linux x64 are later desktop builds. Server: Linux x64/ARM64, binary and Docker. Other platforms after checking demand.

## 5. User scenarios
| ID | Scenario | Acceptance criterion |
|---|---|---|
| US-01 | Connect to a server | Enter address, port, name and, if needed, a password; a clear error on refusal |
| US-02 | Join a channel | The user list updates for all clients; rights are checked by the server |
| US-03 | Talk | PTT sends voice only while the key is held; releasing it stops the transmission |
| US-04 | Control the sound | Device choice, microphone test, mute/deafen and the volume of each user |
| US-05 | Reconnect | After a short interruption the client restores the session automatically with bounded backoff |
| US-06 | Administer | Create, delete and configure channels; kick/ban; a log of administrative actions |
| US-07 | Deploy a server | Start by following the instructions; configuration and channels survive a restart |
| US-08 | Save a server | Add, change and delete a bookmark; secrets are stored separately |

## 6. Interface
Main window: the tree of channels and users on the left, information about the selected channel and the connection on the right, a panel with microphone, headphones and settings at the bottom. Top bar: connection, bookmarks, settings.
States: offline, connecting, authenticating, connected, reconnecting, error.
Indicators: speaking user, mute, deafen, role, network quality.
Settings: input/output devices, volume, transmission mode, sensitivity, hotkeys, microphone test, theme, language.
PTT must work in the background when the system permissions are granted. Limitations of Wayland and macOS and key conflicts are shown explicitly.
Keyboard navigation, scaling and contrast are supported; Russian and English interfaces.

## 7. Architecture
Proposed stack (to be verified by a prototype):
- GUI: egui/eframe; the alternative candidate is Iced.
- Async/network: Tokio, Quinn (QUIC), rustls.
- Audio: CPAL, libopus through Rust bindings, rubato for resampling.
- Serialization: serde + postcard for control messages, with versioning.
- Storage: SQLite, sqlx; local secrets in the system store through keyring.
- Logging: tracing, tracing-subscriber.
- CLI: clap. Configuration: TOML.
- Testing: cargo test, proptest, fuzzing of the network decoder.

Rust is the main language of the whole product; native dependencies such as libopus are acceptable. If having no C/C++ dependencies is required, that is a separate constraint that needs an assessment of codecs and GUI.

### 7.1 Topology
Client A → encrypted QUIC connection → server → clients in the same channel.
The server forwards Opus frames without decoding or mixing. Each client decodes and mixes incoming streams locally. The server sees voice data after transport decryption; E2EE is not claimed.
Control events go over reliable QUIC streams, voice over QUIC DATAGRAM without retransmission. This allows a single UDP port and built-in transport encryption. When UDP is blocked, the MVP shows a diagnostic error; a TCP fallback is outside the MVP.

### 7.2 Cargo workspace
- apps/desktop — GUI, client lifecycle.
- apps/server — server, configuration, CLI.
- crates/protocol — message types, version, limits.
- crates/transport — QUIC, TLS, connection management.
- crates/audio — capture, encoding, jitter buffer, mixer.
- crates/client-core — session state and UI commands.
- crates/server-core — channels, routing, rights.
- crates/storage — migrations and repositories.
- crates/test-support — network simulations and load clients.
- docs/ — PRD, ADRs, protocol specification.

UI, network and audio are separated; audio callbacks do no blocking I/O, memory allocation or waiting on a mutex.

## 8. Voice path
Microphone → CPAL → bounded ring buffer → resampling to 48 kHz mono → VAD/PTT → Opus → QUIC DATAGRAM.
Receive → packet check → jitter buffer per sender → Opus decode/PLC/FEC → per-user volume → mixer → limiter → output device.
Initial parameters: 20 ms frame (960 samples), 24–32 kbit/s, mono, adaptive jitter buffer of 40–120 ms. The settings are refined by measurements.
Send no sound while muted or with PTT off; clear the queues on disconnect or channel change. Limit the number of streams decoded at the same time and the buffer sizes.
MVP: microphone test, gain control, VAD with hysteresis/hangover, PLC and FEC support when data is available. Noise suppression is there since 0.5.0 (ADR-0023); AEC is the next stage, until then recommend a headset.

## 9. Protocol
ALPN: teamsay/1. The protocol version is agreed before authorization. Incompatible versions are refused with a clear error.
Reliable messages: Hello, Challenge, Authenticate, AuthResult, ServerSnapshot, JoinChannel, ChannelJoined, UserJoined, UserLeft, UserUpdated, ChannelCreated, ChannelUpdated, ChannelDeleted, SetMute, SetDeafen, AdminCommand, Error, Ping/Pong.
Every request has a request_id, the reply contains a result or an error code. Events have a revision; when the sequence breaks, a snapshot is requested.
Voice datagram: kind, version, stream_epoch, sequence (u32), timestamp (u32, in 48 kHz units), Opus payload. The server sets the authoritative sender_id in the packets it sends to recipients and does not trust a sender identifier from the client. The epoch changes on a channel change or stream restart. Counter overflow is taken into account.
Limits: control frame up to 128 KiB; a voice packet must fit the negotiated QUIC datagram limit; the initial upper bound is 1200 bytes. Check lengths before allocation, unknown types and message rate.
Session states: transport → handshake → authenticated → joined → closing. Voice before authorization and joining a channel is rejected.

## 10. Identity and security
The client creates a local Ed25519 key pair; the server links the public key to a permanent user_id. Authentication: a signature of a one-time challenge bound to the session and the protocol domain. The secret key is kept in the system store; exporting the identity is a separate protected feature.
TLS: a certificate from a trusted CA or a fingerprint explicitly confirmed on the first connection (TOFU); when the certificate changes, block automatic connection and warn the user. Never turn certificate verification off.
Server and channel passwords are hashed with Argon2id and a salt; attempts are rate limited. Do not log secrets or voice. Prevent challenge replay; limit the handshake time and queue sizes.
The server checks all rights, channel membership, mute and ban. Limits on connections, packets, names and command rate; protection against malformed input, fuzzing.
The first administrator is created with a one-time token from the local CLI. The token expires and does not get into ordinary logs.

## 11. Roles and rights
Owner: all rights, transfer of ownership.
Admin: management of channels and users, bans, without transfer of ownership.
Moderator: mute/kick within the granted rights.
Member: connection, joining and voice when allowed.
Guest: limited access according to the server settings.
Rights: server.manage, channel.create, channel.edit, channel.delete, channel.join, channel.speak, user.kick, user.ban, user.mute, role.assign.
Administrative operations are denied by default; nobody can raise their own rights or manage an equal or higher role without authority. The checks are covered by tests.

## 12. Data
Server tables:
- users(id, public_key UNIQUE, display_name, created_at, last_seen_at)
- roles(id, name, priority)
- permissions(role_id, permission)
- user_roles(user_id, role_id)
- channels(id, parent_id, name, position, capacity, password_hash, created_at)
- channel_acl(channel_id, role_id, permission, effect)
- bans(id, user_id, expires_at, reason, created_by)
- audit_log(id, actor_id, action, target_id, created_at)
- server_settings(key, value)

Migrations are transactional, foreign keys are on, SQLite is backed up through the safe backup API.
Sessions, speaking state and channel membership are runtime state. Voice is not stored.
Client: bookmarks, preferences, per-user volume, trusted fingerprints; private keys and passwords are kept apart from the ordinary database.

## 13. Non-functional requirements
Targets, not confirmed by measurements:
| Metric | Target |
|---|---|
| Mouth-to-ear p95 | ≤ 150 ms at RTT ≤ 40 ms, loss ≤ 1% |
| Connection p95 | ≤ 3 s on a normal network, without manual TLS confirmation |
| Client RAM | ≤ 150 MiB when idle |
| Client CPU | ≤ 5% of the total power of a reference 4-core PC with one speaker |
| MVP server | 100 connected, 20 speaking at the same time across channels |
| Recovery | ≤ 10 s after the network is back in a typical test |
| Stability | 24-hour load test without crashes or unbounded memory growth |

The reference hardware and OS are recorded in the test report. Latency is measured with an end-to-end audio test, not only RTT.
Server traffic grows with the number of listeners: 32 kbit/s × 99 recipients ≈ 3.17 Mbit/s of useful audio from one speaker, without network overhead. Limit fan-out and load.

## 14. Deployment
A Docker image with an unprivileged user; a volume for SQLite, certificates and configuration. One configurable UDP port (proposed: 7443), firewall/NAT documentation. Graceful shutdown, health check, log rotation, backup/restore.
CLI: init, serve, admin-token, backup, restore, version.
Client releases: signed Windows installers, then notarized macOS and Linux packages. Update signatures are verified; automatic updates come after the MVP.
CI: fmt, clippy, tests, builds across an OS matrix, dependency and license checks, published checksums. Do not promise support for a platform before its tests pass.

## 15. Testing
- Unit: rights, parsing, sequence wrap, jitter, mixer.
- Integration: several clients, authorization, channel isolation, kick/ban, reconnect, device change.
- Network: RTT 20/80/150 ms, jitter, loss 0/1/5/10%, reorder, disconnect, NAT.
- Audio: nothing sent while muted, no clipping when mixing, correct recovery after lost frames, sample rate change.
- Security: forged sender_id, replay, wrong certificate, oversized frames, flood, attempts to raise a role.
- Load: 100 clients, different channel sizes, CPU/RAM/egress measurement; 24-hour soak.
- UX: connecting from a clean install, clear errors, PTT in a game, headset hotplug.

## 16. Implementation plan
1. P0 — technical spike: two clients, CPAL/Opus, QUIC datagrams, latency measurement, check of PTT and GUI on Windows.
2. P1 — protocol, TLS, identity, server and client state.
3. P2 — channels, routing, jitter buffer, mixer, mute/deafen.
4. P3 — GUI, bookmarks, devices, PTT/VAD, diagnostics.
5. P4 — roles, administration, SQLite, Docker, security.
6. P5 — tests, installer, documentation, closed alpha.
7. After the alpha — noise suppression, AEC, macOS/Linux, signed updates, text chat on demand.

Estimate for one developer: roughly 10–16 weeks full time until the closed alpha; it depends on audio, PTT and platform problems. This is not a commitment to dates.

## 17. Definition of Done
Two or more clients talk on a self-deployed server; voice does not cross channel boundaries; rights are checked by the server; there is no unencrypted voice on the network; mute/PTT are respected; data survives a restart; critical scenarios are automated; there is an installer, instructions and a measurement report. There are no known critical vulnerabilities or blocking defects.

## 18. Product metrics
Time to the first successful voice connection; share of successful connections; frequency of interruptions; latency and loss; number of active servers (only with voluntary telemetry). Centralized telemetry is off by default.

## 19. Risks and open decisions
- Check the availability of the name TeamSay, domains and trademarks before a public launch.
- The choice of egui/Quinn and specific dependencies is preliminary; check licenses, OS support and the results of the spike.
- Global PTT and audio processing differ between operating systems.
- QUIC does not work on networks that block UDP; decide whether a fallback is needed after the alpha.
- Decide the licensing model of the client and server, monetization and the update policy.
- Clarify the requirements for E2EE, text chat and server scale.
- The support status of TeamSpeak 3 has not been checked and is not a premise of the implementation.

## 20. Instructions for the coding agent
Use this PRD as the initial requirements. First implement P0 and write an ADR with measurements. Do not start a mobile client, WebView, cloud authorization or additional services. Do not add dependencies without a justification. For every task: acceptance criteria, tests, documentation changes. When requirements conflict, record the decision in an ADR, do not weaken security silently. Do not present target metrics as achieved.
