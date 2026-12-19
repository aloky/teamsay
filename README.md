# Team Say Server

Self-hosted voice server for Team Say. Requirements and shared protocol live in
[teamsay-client](https://github.com/aloky/teamsay-client) (`docs/PRD.md`,
`crates/protocol`); see [docs/adr/0002-repository-split.md](docs/adr/0002-repository-split.md).

## Build
Clone `teamsay-client` next to this repository (`../teamsay-client`), then:

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
```
