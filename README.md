# Team Say

Self-hosted desktop voice chat for gaming teams. Client and server in Rust.

- Requirements: [docs/PRD.md](docs/PRD.md)
- Decisions: [docs/adr/](docs/adr/)
- Server: [teamsay-server](https://github.com/aloky/teamsay-server). It uses the shared
  crates in `crates/` of this repository ([ADR-0002](docs/adr/0002-repository-split.md)).

## Status
P0 (technical spike) in progress. Done so far:

- `crates/protocol` — voice datagrams, control messages: nickname, channels, users, chat
  ([ADR-0005](docs/adr/0005-control-protocol.md)).
- `crates/transport` — QUIC (Quinn), TLS 1.3, pinned server certificate.
- `crates/audio` — capture, resampling, Opus, jitter buffer, mixer, playback.
- `crates/session` — client engine: encoder/playout threads, push-to-talk, network session.
- `apps/desktop` — the client: TeamSpeak-like layout (server tree, info panel, chat, status
  bar) in the style of [docs/design.md](docs/design.md); settings and bookmarks in
  `%APPDATA%\TeamSay\client.cfg`. Memory: [ADR-0006](docs/adr/0006-client-memory.md).
- `apps/spike` — console voice client and mouth-to-ear latency test ([ADR-0004](docs/adr/0004-p0-audio-pipeline.md)).

## Try it

```sh
cargo run --release -p teamsay-spike -- devices
# Hear yourself through codec + jitter buffer, no server (use headphones):
cargo run --release -p teamsay-spike -- local --open
# Through a server (see teamsay-server README for the fingerprint):
cargo run --release -p teamsay-spike -- connect 127.0.0.1:7443 <fingerprint> --nick spike --ptt CapsLock
```

Desktop client (menu "Подключения → Подключиться…", or straight from the command line):

```sh
cargo run --release -p teamsay-desktop
cargo run --release -p teamsay-desktop -- --connect example.org:7443 <fingerprint> --nick Name
```

Double-click a channel to join it. Push-to-talk key and devices: "Настройки → Звук".

Closing or minimizing the window hides Team Say to the tray: voice keeps working and the
window is destroyed to free memory (~2 MiB in the tray, [ADR-0006](docs/adr/0006-client-memory.md)).
`--tray` starts straight into the tray. Starting Team Say again opens the running instance.

Options: `--ptt KEY` (CapsLock, LAlt, Grave, F13, V, Mouse4, Mouse5, ...) or `--open`,
`--input`/`--output` (part of a device name), `--jitter-frames N` (20 ms each),
`--bitrate`.

## Build

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
```

### Windows prerequisites
- Rust toolchain `stable-x86_64-pc-windows-msvc`.
- Visual Studio Build Tools 2022 with the C++ toolset and a Windows 10/11 SDK.
- CMake on `PATH` (builds libopus and aws-lc-rs).
