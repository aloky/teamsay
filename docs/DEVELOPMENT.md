# Development

Requirements: [PRD.md](PRD.md). Decisions: [adr/](adr/). What is next: [NEXT.md](NEXT.md).

## Layout

- `crates/protocol` — voice datagrams, control messages: nickname, channels, users, chat
  ([ADR-0005](adr/0005-control-protocol.md),
  [ADR-0011](adr/0011-control-replies-and-revisions.md)).
- `crates/transport` — QUIC (Quinn), TLS 1.3, pinned server certificate, client identity
  keys and challenge signatures.
- `crates/audio` — capture, resampling, Opus, jitter buffer, mixer, playback.
- `crates/session` — client engine: encoder/playout threads, push-to-talk, network session.
- `apps/desktop` — the client: a small phone-like window, see [design.md](design.md);
  settings and saved servers in `%APPDATA%\TeamSay\client.cfg`. Memory and drawing:
  [ADR-0006](adr/0006-client-memory.md), [ADR-0016](adr/0016-drawing-without-a-graphics-driver.md).
  Texts: English and Russian in the code, the other languages in `src/texts.txt`.
- `apps/server` — QUIC voice relay with channels, nicknames, chat and mute/deafen state
  ([ADR-0003](adr/0003-p0-relay.md)). Users sign in with an Ed25519 key kept in the
  Windows credential store and keep their id in the server's SQLite database
  ([ADR-0009](adr/0009-client-identity.md)). Channels are stored there too
  ([ADR-0013](adr/0013-channels-and-administrators.md)). Channel
  settings and passwords: [ADR-0017](adr/0017-channel-settings-and-passwords.md). Server mute,
  kick, ban and an audit log: [ADR-0014](adr/0014-roles-and-moderation.md); roles:
  [ADR-0018](adr/0018-custom-roles.md). A ban does not stop someone who makes a new identity:
  a server password does.
- `apps/spike` — console voice client, mouth-to-ear latency test
  ([ADR-0004](adr/0004-p0-audio-pipeline.md)) and voice path benchmark with virtual
  devices and network impairment ([ADR-0008](adr/0008-p0-measurements.md)).

## Run a server

```sh
cargo run --release -p teamsay-server -- serve --bind 0.0.0.0:7443 --data-dir data \
    --server-name "Our team" --channel "Lobby" --channel "Raid" --channel "AFK"
cargo run --release -p teamsay-server -- fingerprint --data-dir data   # to pin it up front, optional
cargo run --release -p teamsay-server --example relay_probe -- 127.0.0.1:7443 <fingerprint> 30
```

UDP port 7443 must be reachable (firewall/NAT). New users join the first open channel.
`--channel` only fills a new server; later, administrators manage channels in the client.

To become the owner, run this next to the server and enter the token in the client
("⋯ → Become owner…"). The owner makes roles in the client
("⋯ → Manage the server… → Roles…") and gives them with a click on a person.

```sh
cargo run --release -p teamsay-server -- owner-token --data-dir data
cargo run --release -p teamsay-server -- staff --data-dir data               # who has a role
cargo run --release -p teamsay-server -- set-role 1 Member --data-dir data   # user id, name of a role
cargo run --release -p teamsay-server -- set-password --data-dir data        # of the server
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

Desktop client (menu "Connections → Connect…", or straight from the command line):

```sh
cargo run --release -p teamsay-desktop
cargo run --release -p teamsay-desktop -- --connect example.org:7443 --nick Name
```

The first connection to a server remembers its certificate; if it changes later, the
client stops and warns ([ADR-0010](adr/0010-server-trust-on-first-use.md)). A
fingerprint can still be given up front to pin it from the start.

After a lost connection the client reconnects by itself and returns to its channel
([ADR-0012](adr/0012-auto-reconnect.md)).

Click a channel to join it. Push-to-talk key and devices: under the gear, "Microphone and sound".

Closing or minimizing the window hides TeamSay to the tray: voice keeps working and the
window is destroyed to free memory (~2 MiB in the tray, [ADR-0006](adr/0006-client-memory.md)).
`--tray` starts straight into the tray. Starting TeamSay again opens the running instance.

Options: `--ptt KEY` (CapsLock, LAlt, Grave, F13, V, Mouse4, Mouse5, ...) or `--open`,
`--input`/`--output` (part of a device name), `--jitter-frames N` (20 ms each),
`--bitrate`.

## Build

A stable Rust toolchain and CMake in PATH (for Opus). On Windows also the Visual Studio
C++ build tools, on macOS the Xcode command line tools.

```sh
cargo build --release -p teamsay-desktop -p teamsay-server
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Release

`.github/workflows/build.yml` checks every push on Windows, macOS and Linux. To publish
([ADR-0015](adr/0015-releases-and-macos.md)):

1. Describe the version in [CHANGELOG.md](../CHANGELOG.md), in English and for the people who use the
   app: what is new, improved, fixed. One line per point. It becomes the text of the release, and
   without it nothing is published. `scripts/release-notes.sh v0.3.0` shows the result.
2. Set `version` in `Cargo.toml`.
3. Push a tag:

```sh
git tag v0.3.0 && git push origin v0.3.0
```

The site and the README link to `releases/latest/download/…`, so keep the file names.
A later correction of `CHANGELOG.md` on `main` also corrects the texts of published releases.

### Signatures

The Mac app is signed and notarized when the environment `Env` has these Actions secrets. Without them
(a fork) the signature is ad hoc, and a tag does not publish.

| Secret | What |
|---|---|
| `MAC_CERTIFICATE` | "Developer ID Application" certificate with its key, `.p12` in Base64 |
| `MAC_CERTIFICATE_PASSWORD` | password of the `.p12` |
| `MAC_NOTARY_KEY` | App Store Connect API key, text of the `.p8` (a team key, role Developer) |
| `MAC_NOTARY_KEY_ID` | its Key ID |
| `MAC_NOTARY_ISSUER` | the Issuer ID above the list of keys |
| `RELEASE_KEY` | private half of `packaging/release.der` in PEM; signs `SHA256SUMS.txt` of every release ([ADR-0021](adr/0021-updates.md)) |

## Site

`site/` is plain HTML, CSS and JavaScript without a build step. Cloudflare publishes it on
every push to `main` (`wrangler.jsonc`).

After a change of the design `uv run --with pillow python scripts/site-pictures.py` draws the pictures of
the app anew: on the site, in the README and in the preview of links. It needs Chrome for the last one.
