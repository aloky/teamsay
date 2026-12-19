# Team Say Server

Self-hosted voice server for Team Say. Requirements and shared protocol live in
[teamsay-client](https://github.com/aloky/teamsay-client) (`docs/PRD.md`,
`crates/protocol`); see [docs/adr/0002-repository-split.md](docs/adr/0002-repository-split.md).

## Status
P0 spike: QUIC voice relay, one shared room, **no authentication** — do not expose
publicly. See [ADR-0003](docs/adr/0003-p0-relay.md).

## Run

```sh
cargo run --release -- serve --bind 0.0.0.0:7443 --data-dir data
cargo run --release -- fingerprint --data-dir data   # value clients confirm
cargo run --release --example relay_probe -- 127.0.0.1:7443 <fingerprint> 30
```

UDP port 7443 must be reachable (firewall/NAT).

## Build
Shared crates are fetched from `teamsay-client` at the commit pinned in `Cargo.toml`.

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
```
