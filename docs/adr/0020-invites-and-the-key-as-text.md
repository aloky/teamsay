# ADR-0020: Invite links and the key as text

Status: accepted · Date: 2026-12-26 · Extends [ADR-0009](0009-client-identity.md) and
[ADR-0010](0010-server-trust-on-first-use.md)

## Context
A friend had to install the app, get an address in a chat and type it. A new computer meant a new
person on every server, without the role.

## Decision
- **An invite is a web link**: `https://teamsay.novo.kg/join#ADDRESS/FINGERPRINT`. Messengers make
  only web links clickable. The page opens `teamsay://join/…` or offers the download. What stands
  after `#` is not sent to the site, which therefore does not learn the server.
- **The fingerprint is in it**, so the first connection already checks the certificate. For a server
  seen before, the remembered certificate counts and not the link.
- **The app always asks** before it joins: any web page can open such a link. A link with
  characters that do not belong in an address is refused, and other arguments beside it are ignored.
- **The scheme** is registered for the current Windows user at every start, because the program is a
  file that can be moved. A running TeamSay gets the link through the pipe of `single.rs`.
- The server's password is not in the link; the server asks for it.
- **The key as text**: `teamsay-key-`, the 32 secret bytes in hex, 4 bytes of a SHA-256 checksum. It
  is shown to nobody and copied only when asked for. Text goes through any channel the user trusts,
  without a file dialog in the app.

## Limits
- The Mac app does not receive `teamsay://` links: winit offers no way to. There the link is pasted.
  Since 0.4.0 it does: the app takes the Apple event (`GURL`) itself.
- Whoever sees the clipboard sees the key. It is not protected with a password. Since 0.8.0 the app
  warns before it copies, keeps the key out of the clipboard history and clears it after a minute.

## Verification
- Links: both kinds, IPv6, odd ones refused. The window: a damaged link, joining, a wrong
  fingerprint, the link in the address field, replacing the key.
