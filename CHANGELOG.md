# Changelog

What is new in every version, for the people who use it. The text of a version is also the text of its [release](https://github.com/aloky/teamsay/releases).

## 0.2.0 - 2026-12-26

Update the server and the clients together: this version speaks a newer protocol.

### New

- **Your own roles.** Make any roles, give them a name, a colour and permissions, and choose which one newcomers get.
- **Channels for some roles only.** Everyone sees a closed channel, only the chosen roles enter it.
- **Passwords** for the server and for single channels. You type a password once; the server asks again only after it changes, or, for a channel, after the server restarts.
- **Channel settings.** 24 icons, a limit of people, and the order in the list.
- **AFK channel.** No voice in it, and the server can move people there when they have been away for a while.
- **Server command** `set-password`, in case nobody can do it from the app.

### Improved

- Passwords are stored as Argon2id hashes, and guessing them is slowed down.
- Channels, roles and the owner of a 0.1.0 server are kept when it is updated.

## 0.1.0 - 2026-12-26

The first public version.

- **Voice channels and chat**, for the channel or for the whole server.
- **Push-to-talk** that works while a game is open, or an open microphone.
- **A light client** for Windows and macOS: on Windows one 11 MB file and a few megabytes of memory. Close the window and keep talking from the tray.
- **Your own server** on Linux with one command, or on Windows.
- **Moderation**: administrators and moderators, server mute, kick, timed bans, audit log.
- **A key instead of a password** for your identity, and an encrypted connection to the server with TLS 1.3.
- **Ten languages**, English by default.
