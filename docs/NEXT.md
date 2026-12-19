# What's next

Work status as of 2026-12-19. P0 is done (see ADR-0008 for measurements); P1 is in progress.

## Done in P1

1. **Client identity**: Ed25519 key in the OS keyring, challenge bound to the TLS exporter, persistent user ids in SQLite (ADR-0009).
2. **TOFU**: the first connection remembers the server certificate in `known_servers`; a changed certificate is blocked with a warning (ADR-0010).

## Next P1 stages, in order

3. **Protocol hardening** (control protocol v3):
   - a `request_id` on client requests, and a reply that carries it (ok / error code);
   - error codes instead of silent drops;
   - Ping/Pong for keep-alive and RTT on the control stream;
   - event revisions plus a full snapshot after join or reconnect.
4. **Auto-reconnect** (US-05): bounded exponential backoff with jitter; recover in 10 s or less after a network blip; show the state in the UI; keep the identity and the channel.
5. **Server state in SQLite**: channels and server settings in migrations; channel create/rename/delete.

## Later

- Server password with Argon2id (justify the new dependency in an ADR).
- Identity export/import (backup of the keyring key).
- Permissions and roles (the server startup warning mentions their absence).

## Waiting on manual tests

- Acoustic mouth-to-ear latency: `teamsay-spike latency ADDR FP` with speakers next to the mic.
- PTT inside a game (elevated process, fullscreen).

## Notes for whoever continues

- Build on Windows needs CMake in PATH (`%LOCALAPPDATA%\Programs\cmake-4.5.2-windows-x86_64\bin`).
- Before committing: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
- Record measurements in ADRs; do not claim PRD target metrics as achieved without them (PRD §20).
