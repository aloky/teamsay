<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/logo/logo-dark.svg">
  <img src="assets/logo/logo-light.svg" alt="Team Say" width="420">
</picture>

# Team Say

Self-hosted desktop voice chat for gaming teams. Client and server in Rust.

- Requirements: [docs/PRD.md](docs/PRD.md)
- Decisions: [docs/adr/](docs/adr/)
- One repository: client, server and the shared crates live here
  ([ADR-0007](docs/adr/0007-single-repository.md)).

## Status
P0 (technical spike) in progress. Done so far:

- `crates/protocol` — voice datagrams, control messages: nickname, channels, users, chat
  ([ADR-0005](docs/adr/0005-control-protocol.md),
  [ADR-0011](docs/adr/0011-control-replies-and-revisions.md)).
- `crates/transport` — QUIC (Quinn), TLS 1.3, pinned server certificate, client identity
  keys and challenge signatures.
- `crates/audio` — capture, resampling, Opus, jitter buffer, mixer, playback.
- `crates/session` — client engine: encoder/playout threads, push-to-talk, network session.
- `apps/desktop` — the client: TeamSpeak-like layout (server tree, info panel, chat, status
  bar) in the style of [docs/design.md](docs/design.md); settings and bookmarks in
  `%APPDATA%\TeamSay\client.cfg`. Memory: [ADR-0006](docs/adr/0006-client-memory.md).
- `apps/server` — QUIC voice relay with channels, nicknames, chat and mute/deafen state
  ([ADR-0003](docs/adr/0003-p0-relay.md)). Users sign in with an Ed25519 key kept in the
  Windows credential store and keep their id in the server's SQLite database
  ([ADR-0009](docs/adr/0009-client-identity.md)). Channels are stored there too
  ([ADR-0013](docs/adr/0013-channels-and-administrators.md)). Roles, server mute, kick, ban and
  an audit log: [ADR-0014](docs/adr/0014-roles-and-moderation.md). **No server password yet**,
  and a ban does not stop someone who makes a new identity: do not expose it publicly.
- `apps/spike` — console voice client, mouth-to-ear latency test
  ([ADR-0004](docs/adr/0004-p0-audio-pipeline.md)) and voice path benchmark with virtual
  devices and network impairment ([ADR-0008](docs/adr/0008-p0-measurements.md)).

## Run a server

```sh
cargo run --release -p teamsay-server -- serve --bind 0.0.0.0:7443 --data-dir data \
    --server-name "Our team" --channel "Лобби" --channel "Рейд" --channel "AFK"
cargo run --release -p teamsay-server -- fingerprint --data-dir data   # to pin it up front, optional
cargo run --release -p teamsay-server --example relay_probe -- 127.0.0.1:7443 <fingerprint> 30
```

UDP port 7443 must be reachable (firewall/NAT). New users join the first channel.
`--channel` only fills a new server; later, administrators manage channels in the client.

To become the owner, run this next to the server and enter the token in the client
("Я → Стать владельцем…"). The owner makes administrators and moderators in the client:
right-click a user.

```sh
cargo run --release -p teamsay-server -- owner-token --data-dir data
cargo run --release -p teamsay-server -- staff --data-dir data               # who has a role
cargo run --release -p teamsay-server -- set-role 1 member --data-dir data   # by user id
cargo run --release -p teamsay-server -- bans --data-dir data                # also: unban 1
cargo run --release -p teamsay-server -- audit --data-dir data               # latest actions
```

## Try the client

```sh
cargo run --release -p teamsay-spike -- devices
# Hear yourself through codec + jitter buffer, no server (use headphones):
cargo run --release -p teamsay-spike -- local --open
# Through a server (fingerprint: see "Run a server"):
cargo run --release -p teamsay-spike -- connect 127.0.0.1:7443 <fingerprint> --nick spike --ptt CapsLock
# Voice path latency without a sound card; here RTT 40 ms, ~1 % loss:
cargo run --release -p teamsay-spike -- bench 127.0.0.1:7443 <fingerprint> --delay-ms 20 --jitter-ms 5 --loss-pct 0.5
```

Desktop client (menu "Подключения → Подключиться…", or straight from the command line):

```sh
cargo run --release -p teamsay-desktop
cargo run --release -p teamsay-desktop -- --connect example.org:7443 --nick Name
```

The first connection to a server remembers its certificate; if it changes later, the
client stops and warns ([ADR-0010](docs/adr/0010-server-trust-on-first-use.md)). A
fingerprint can still be given up front to pin it from the start.

After a lost connection the client reconnects by itself and returns to its channel
([ADR-0012](docs/adr/0012-auto-reconnect.md)).

Double-click a channel to join it. Push-to-talk key and devices: "Настройки → Звук".

Closing or minimizing the window hides Team Say to the tray: voice keeps working and the
window is destroyed to free memory (~2 MiB in the tray, [ADR-0006](docs/adr/0006-client-memory.md)).
`--tray` starts straight into the tray. Starting Team Say again opens the running instance.

Options: `--ptt KEY` (CapsLock, LAlt, Grave, F13, V, Mouse4, Mouse5, ...) or `--open`,
`--input`/`--output` (part of a device name), `--jitter-frames N` (20 ms each),
`--bitrate`.

## Build

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for
inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual
licensed as above, without any additional terms or conditions.

The bundled Inter font (`apps/desktop/assets/fonts`) is under the SIL Open Font License
1.1, see [Inter-LICENSE.txt](apps/desktop/assets/fonts/Inter-LICENSE.txt).
