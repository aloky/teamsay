<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo/logo-dark.svg">
    <img src="assets/logo/logo-light.svg" alt="TeamSay: voice for your team" width="420">
  </picture>
</p>

<p align="center">
  Voice chat that runs on your own server. A client for Windows and macOS, a server for Linux and Windows.
</p>

<p align="center">
  <a href="https://github.com/aloky/teamsay/actions/workflows/build.yml"><img src="https://github.com/aloky/teamsay/actions/workflows/build.yml/badge.svg?branch=main" alt="Build"></a>
  <a href="https://github.com/aloky/teamsay/releases/latest"><img src="https://img.shields.io/github/v/release/aloky/teamsay" alt="Latest release"></a>
  <a href="#license"><img src="https://img.shields.io/badge/license-MIT%20%7C%20Apache--2.0-blue" alt="MIT or Apache-2.0"></a>
</p>

<p align="center">
  <a href="https://teamsay.novo.kg">Website</a> · <a href="#download">Download</a> · <a href="#run-a-server">Run a server</a> · <a href="docs/DEVELOPMENT.md">Development</a>
</p>

![TeamSay: the chat, the channels with their people, a person's menu](site/assets/app.png)

## Features

- **Channels and chat.** Only people in the same channel hear you. Write to the channel or to the whole server.
- **Push-to-talk in the background.** It works while a game is open. An open microphone works too.
- **Little memory.** About 5 MB on Windows, 1.5 MB in the tray while you keep talking. One 11 MB file, no installer, no graphics driver.
- **Reconnects by itself** and returns to the same channel.
- **Roles and moderation.** Owner, administrators, moderators; server mute, kick, timed bans, audit log.
- **A key instead of a password**, kept in the system's credential store. QUIC with TLS 1.3; the client remembers the server's certificate.
- **Ten languages:** English, Russian, German, Spanish, French, Portuguese, Turkish, Ukrainian, Kazakh, Kyrgyz.

## Download

| System | File |
|---|---|
| Windows 10 and 11, x64 | [TeamSay.exe](https://github.com/aloky/teamsay/releases/latest/download/TeamSay.exe) |
| macOS 11 or newer, Apple silicon and Intel | [TeamSay-macos.dmg](https://github.com/aloky/teamsay/releases/latest/download/TeamSay-macos.dmg) |
| Server, Linux x64 | [teamsay-server-linux-x64.tar.gz](https://github.com/aloky/teamsay/releases/latest/download/teamsay-server-linux-x64.tar.gz) |
| Server, Windows x64 | [teamsay-server-windows-x64.zip](https://github.com/aloky/teamsay/releases/latest/download/teamsay-server-windows-x64.zip) |

The files are not signed with a paid certificate, so the system warns on the first start.

- **Windows:** "More info", then "Run anyway".
- **macOS:** System Settings → Privacy & Security → "Open Anyway". For push-to-talk, also turn
  on TeamSay under Accessibility there.

Checksums are [next to each release](https://github.com/aloky/teamsay/releases).

## Run a server

It needs one open port, **UDP 7443**. On Linux with systemd:

```sh
curl -LO https://github.com/aloky/teamsay/releases/latest/download/teamsay-server-linux-x64.tar.gz
mkdir teamsay && tar -xzf teamsay-server-linux-x64.tar.gz -C teamsay
sudo install -m 755 teamsay/teamsay-server /usr/local/bin/
sudo install -m 644 teamsay/teamsay.service /etc/systemd/system/
sudo useradd --system --home-dir /var/lib/teamsay --shell /usr/sbin/nologin teamsay
sudo systemctl daemon-reload
sudo systemctl enable --now teamsay

# One-time owner token: enter it in the client, ⋯ → Become owner…
sudo -u teamsay teamsay-server owner-token --data-dir /var/lib/teamsay
```

Windows, the server name, updates and backups are covered [on the website](https://teamsay.novo.kg/#server).

## Good to know

This is an early version.

- **There is no server password yet**: anyone who knows the address can join.
- A ban holds a key, not a person: someone with a new key can come back.
- There is no end-to-end encryption, so whoever runs the server could access the voice.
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

The Inter ([license](apps/desktop/assets/fonts/Inter-LICENSE.txt)) and Onest
([license](site/assets/Onest-LICENSE.txt)) fonts are under the SIL Open Font License 1.1.
