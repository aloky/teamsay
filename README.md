# Team Say

Self-hosted desktop voice chat for gaming teams. Client and server in Rust.

- Requirements: [docs/PRD.md](docs/PRD.md)
- Decisions: [docs/adr/](docs/adr/)
- Server: [teamsay-server](https://github.com/aloky/teamsay-server). It uses the shared
  crates in `crates/` of this repository ([ADR-0002](docs/adr/0002-repository-split.md)).

## Status
P0 (technical spike) in progress. Done so far:

- `crates/protocol` — voice datagram format, wrapping sequence arithmetic.
- `crates/transport` — QUIC (Quinn), TLS 1.3, pinned server certificate.
- `crates/audio` — capture, resampling, Opus, jitter buffer, mixer, playback.
- `apps/spike` — console voice client with push-to-talk ([ADR-0004](docs/adr/0004-p0-audio-pipeline.md)).
- `apps/desktop` — GUI prototype (egui) with demo data, not yet connected to audio or
  network. Visual style: [docs/design.md](docs/design.md).

## Try it

```sh
cargo run --release -p teamsay-spike -- devices
# Hear yourself through codec + jitter buffer, no server (use headphones):
cargo run --release -p teamsay-spike -- local --open
# Through a server (see teamsay-server README for the fingerprint):
cargo run --release -p teamsay-spike -- connect 127.0.0.1:7443 <fingerprint> --ptt CapsLock
```

GUI prototype (hold Space or the round button to "talk"; click a channel to join it):

```sh
cargo run --release -p teamsay-desktop
```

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
