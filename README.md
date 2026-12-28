<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo/logo-dark.svg">
    <img src="assets/logo/logo-light.svg" alt="TeamSay: voice for your team" width="420">
  </picture>
</p>

<p align="center">
  Voice chat that runs on your own server. A client for Windows and macOS, a server for Linux and Windows. Built in Rust.
</p>

<p align="center">
  <a href="https://github.com/aloky/teamsay/actions/workflows/build.yml"><img src="https://github.com/aloky/teamsay/actions/workflows/build.yml/badge.svg?branch=main" alt="Build"></a>
  <a href="https://github.com/aloky/teamsay/releases/latest"><img src="https://img.shields.io/github/v/release/aloky/teamsay" alt="Latest release"></a>
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/built%20in-Rust-ff6a00?logo=rust&logoColor=white" alt="Built in Rust"></a>
  <a href="#license"><img src="https://img.shields.io/badge/license-MIT%20%7C%20Apache--2.0-blue" alt="MIT or Apache-2.0"></a>
  <a href="https://rustyard.store/apps/teamsay/"><img src="https://rustyard.store/badge.svg" alt="Listed on Rustyard"></a>
</p>

<p align="center">
  <a href="https://teamsay.novo.kg">Website</a> · <a href="#download">Download</a> · <a href="#run-a-server">Run a server</a> · <a href="docs/DEVELOPMENT.md">Development</a>
</p>

![TeamSay: the chat, the channels with their people, choosing an avatar](site/assets/app.png)

## Features

- **Channels and chat.** Only people in the same channel hear you. Write to the channel or to the whole server. Icons, limits, passwords and an AFK channel for those who are away.
- **Invite with a link.** Friends open it, press one button and talk.
- **No server yet?** Create a public lobby on the first screen, with or without a password. It disappears
  when everybody has left.
- **Push-to-talk in the background.** It works while a game is open. Or let the microphone open by voice.
- **Noise suppression** on your own computer, against fans, hiss and keyboards, and **echo cancellation** for those with speakers.
- **Everyone equally loud** by itself, a volume for each person, a microphone check, and an overlay with those who talk over the game (Windows, borderless window).
- **Little memory.** 4 to 5 MB on Windows, also while you talk, and 2 MB in the tray while you stay connected. See the [comparison](#memory-compared). One 13 MB file, no installer.
- **Updates with one click** on Windows. Once a day the app asks GitHub for a new version; a setting turns it off.
- **Reconnects by itself** and returns to the same channel.
- **Roles and moderation.** Make your own roles, choose what they allow and which channels they enter; server mute, kick, timed bans, audit log.
- **A key instead of a password**, kept in the system's credential store. QUIC with TLS 1.3 carries the voice, Opus encodes it; the client remembers the server's certificate. The key moves to another computer as text.
- **Ten languages:** English, Russian, German, Spanish, French, Portuguese, Turkish, Ukrainian, Kazakh, Kyrgyz.

## Memory, compared

![Memory in use on Windows, connected, nobody talking: TeamSay 0.10.0 4.1 MB, TeamSpeak 3.6.2 66 MB, Discord 1.0.9275 316 MB. On disk: 13, 237 and 484 MB](site/assets/memory.png)

**These numbers are preliminary**: a few short measurements on one computer. In a conversation TeamSay
takes 4.8 MB; the others have not been measured in one yet. Discord also does much more than voice. You can check them yourself in a minute with
[a small script](scripts/measure.ps1). The method and the caveats: [docs/BENCHMARK.md](docs/BENCHMARK.md).

## Download

| System | File |
|---|---|
| Windows 10 and 11, x64 | [TeamSay.exe](https://github.com/aloky/teamsay/releases/latest/download/TeamSay.exe) |
| macOS 11 or newer, Apple silicon and Intel | [TeamSay-macos.dmg](https://github.com/aloky/teamsay/releases/latest/download/TeamSay-macos.dmg) |
| Server, Linux x64 | [teamsay-server-linux-x64.tar.gz](https://github.com/aloky/teamsay/releases/latest/download/teamsay-server-linux-x64.tar.gz) |
| Server, Linux ARM64 (Raspberry Pi and others) | [teamsay-server-linux-arm64.tar.gz](https://github.com/aloky/teamsay/releases/latest/download/teamsay-server-linux-arm64.tar.gz) |
| Server, Windows x64 | [teamsay-server-windows-x64.zip](https://github.com/aloky/teamsay/releases/latest/download/teamsay-server-windows-x64.zip) |

- **Windows** warns on the first start, as the file is not signed: "More info", then "Run anyway".
- **macOS:** the app is signed and checked by Apple. For push-to-talk, turn on TeamSay in
  System Settings → Privacy & Security → Accessibility.

Checksums are [next to each release](https://github.com/aloky/teamsay/releases). What is new: [CHANGELOG.md](CHANGELOG.md).

## Run a server

On Linux with systemd (64-bit x86 or ARM, a Raspberry Pi too) one command does everything:

```sh
curl -fsSL https://teamsay.novo.kg/install.sh | bash
```

It installs the server as a service, opens **UDP 7443** in ufw or firewalld, and prints the address
and a one-time owner token: enter it in the client, ⋯ → Become owner… The owner updates the server
in the app, or run the same command again. The script: [site/install.sh](site/install.sh).
It needs root rights to set up a service, and installs only releases signed with the TeamSay key. To read it
first: `curl -fsSLO https://teamsay.novo.kg/install.sh`, then `bash install.sh`.

Or with Docker, using [compose.yaml](packaging/docker/compose.yaml):

```sh
curl -fsSLO https://raw.githubusercontent.com/aloky/teamsay/main/packaging/docker/compose.yaml
docker compose up -d
docker compose exec teamsay teamsay-server owner-token
```

Move a server or keep a copy of it: `teamsay-server backup` and `restore`.

Windows, the server name, updates and backups are covered [on the website](https://teamsay.novo.kg/#server).

## Good to know

This is an early version.

- Without a server password anyone who knows the address can join. The owner sets one under ⋯ → Manage the server… → Server password…
- A ban holds a key, not a person: someone with a new key can come back if there is no password.
- Voice and chat are encrypted end to end: the server cannot open them. It does see who is online, in which channel and when somebody speaks. To be sure that nobody is in between, compare the safety code in a person's menu. Limits: [ADR-0031](docs/adr/0031-end-to-end-encryption.md); nobody from outside has reviewed it yet.
- Update the client and the server together.

Plans: [docs/NEXT.md](docs/NEXT.md).

## Development

Rust, QUIC (quinn), Opus, egui, SQLite. How to build and debug it, and how the repository is
laid out: [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md). Decisions: [docs/adr](docs/adr).
Report bugs in [issues](https://github.com/aloky/teamsay/issues).

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at
your option. Unless you explicitly state otherwise, any contribution intentionally submitted for
inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as
above, without any additional terms or conditions.

The Inter ([license](apps/desktop/assets/fonts/Inter-LICENSE.txt)) and Figtree
([license](site/assets/Figtree-LICENSE.txt)) fonts are under the SIL Open Font License 1.1.
Noise suppression is RNNoise ([license](crates/audio/RNNOISE-LICENSE.txt)), in the Rust version by Joe Neeman.
Echo cancellation is AEC3 of WebRTC ([license](crates/audio/SONORA-LICENSE.txt)), in the Rust version `sonora`.
