# What's next

Work status as of 2026-12-28. P0 is done (see ADR-0008 for measurements); the planned P1 stages are done.

## Done in P1

1. **Client identity**: Ed25519 key in the OS keyring, challenge bound to the TLS exporter, persistent user ids in SQLite (ADR-0009).
2. **TOFU**: the first connection remembers the server certificate in `known_servers`; a changed certificate is blocked with a warning (ADR-0010).
3. **Protocol hardening**: control protocol v3 with request ids and error codes, event revisions, snapshots, Ping/Pong (ADR-0011).
4. **Auto-reconnect** (US-05): backoff with jitter; identity, channel and mute state are kept (ADR-0012).
5. **Server state in SQLite**: channels and server name; create/rename/delete by administrators; first administrator by one-time token (ADR-0013).
6. **Roles and moderation** (US-06): owner/admin/moderator/member, server mute, kick, ban, audit log
   (ADR-0014).
7. **macOS client, releases and the site** (ADR-0015).
8. **Phone-like interface** drawn without a graphics driver (ADR-0016, design.md), ten languages.

9. **Channel settings and passwords**: icons, limits, order, AFK channel, passwords of the server and of
   channels (ADR-0017).
10. **Roles of the server's own**, a default role, channels for some roles only (ADR-0018).
11. **Overlay** over games (ADR-0019).
12. **Easy start** (ADR-0020, ADR-0021): invite links, updates, microphone check, opening by voice,
    volume of single people, the key on another computer.
13. **Links and updates on macOS** (ADR-0020, ADR-0021), **Docker image, backup and restore** (ADR-0022).
14. **Server for 64-bit ARM**, also in the Docker image (ADR-0022).
15. **Noise suppression** (ADR-0023).
16. **The owner updates the server in the app** (ADR-0024).
17. **Changing the nickname and choosing an avatar** while connected (ADR-0025, ADR-0026).
18. **Echo cancellation and equal loudness** (ADR-0027).
19. **Sound that comes back by itself** (ADR-0028), **a delay that follows the network** (ADR-0029).
20. **Public lobbies** (ADR-0030), **end-to-end encryption** (ADR-0031).

## Next

1. Public lobbies (ADR-0030): measure how many people the server on `saypublic.novo.kg` holds.

2. End-to-end encryption (ADR-0031), released in 0.11.0: a review by somebody from outside.

## Waiting on manual tests

- Voice with end-to-end encryption between two real computers; people coming and going while others talk.
- The overlay in real games, borderless.
- The macOS client on a real Mac: first start, microphone and Accessibility permissions, push-to-talk, tray, an update (permissions asked again).
- The window by hand: moving, resizing at the edges, snapping, several monitors with different scales.
- Kazakh, Kyrgyz and the other new translations: read by a native speaker.
- Noise suppression with real microphones and voices: does it cut off quiet people?
- The voice delay on real Wi-Fi and mobile networks.
- Echo cancellation with real speakers, equal loudness with real people.
- The ARM server on a real Raspberry Pi.
- Server installation with the systemd unit on a clean Linux machine.
- Acoustic mouth-to-ear latency: `teamsay-spike latency ADDR FP` with speakers next to the mic.
- PTT inside a game (elevated process, fullscreen).
- Reconnect on real networks: Wi-Fi loss, sleep/resume, change of network.

## Notes for whoever continues

- Build on Windows needs CMake in PATH (`%LOCALAPPDATA%\Programs\cmake-4.5.2-windows-x86_64\bin`).
- Before committing: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
- Record measurements in ADRs; do not claim PRD target metrics as achieved without them (PRD §20).
