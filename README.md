# Team Say

Self-hosted desktop voice chat for gaming teams. Client and server in Rust.

- Requirements: [docs/PRD.md](docs/PRD.md)
- Decisions: [docs/adr/](docs/adr/)
- Server: [teamsay-server](https://github.com/aloky/teamsay-server). It uses the shared
  crates in `crates/` of this repository ([ADR-0002](docs/adr/0002-repository-split.md)).

## Status
P0 (technical spike) in progress. Done so far:

- `crates/protocol` — voice datagram format, wrapping sequence arithmetic, tests.

## Build

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
```

### Windows prerequisites
- Rust toolchain `stable-x86_64-pc-windows-msvc`.
- Visual Studio Build Tools 2022 with the C++ toolset and a Windows 10/11 SDK.
- CMake on `PATH` (needed for libopus and aws-lc-rs). CMake 4 needs
  `CMAKE_POLICY_VERSION_MINIMUM=3.5` for the bundled libopus; `.cargo/config.toml`
  sets it.
