# ADR-0015: Release builds, the macOS client and languages

Date: 2026-12-26. Status: accepted.

## Decision

- GitHub Actions builds everything. A tag `v*` publishes a GitHub release with fixed file
  names, so `releases/latest/download/NAME` on the site and in the README never changes.
- **Windows**: one `TeamSay.exe` with the C runtime linked in, no installer.
- **macOS**: one universal application (Apple silicon and Intel, macOS 11 or newer) in a disk
  image. The identity key is in the login keychain.
- **Linux server**: a static musl binary with a systemd unit, independent of the distribution.
- Builds are **not signed** with paid certificates; macOS gets an ad hoc signature, without
  which it does not run on Apple silicon. The user has to allow the first start.

## Push-to-talk on macOS

Reading keys needs the Accessibility permission. The client asks once and checks for it while
running, so it works without a restart after it is granted. The default key is the right Option:
CapsLock is reported there as a switch, not as a held key.

## Language

The interface is in English by default, the language is chosen in the settings. English and
Russian stand side by side in the code (`tr`, `tf!` in `lang.rs`), the other languages in
`texts.txt`, found by the English text; no translation library. Languages with a script that
the built-in font lacks (Chinese, Arabic) are left out: their fonts are larger than the client.

## Consequences

- An unsigned update may make macOS ask for the permission again.
- Closing the window on macOS has not been measured, the 2.5 MB figure is for Windows only.
- Signing (Apple Developer Program, a Windows certificate) can be added to the workflow later.
