# ADR-0017: Channel settings, passwords and the AFK channel

Status: accepted · Date: 2026-12-26 · Extends [ADR-0013](0013-channels-and-administrators.md)

## Context
A channel was only a name. Administrators asked for icons, limits and a place for people who
are away. Anyone who knew the address could join, and a ban holds an identity, not a person
([ADR-0014](0014-roles-and-moderation.md)), so strangers could only be kept out one by one.

## Decision
- **Channel settings**: name, one of 24 icons, the most people at a time (0: no limit), AFK
  mode, a password, a place in the list. The icon is a number on the wire; the drawing is the
  client's. Whoever manages channels enters full and locked ones.
- **AFK channel**: the server relays no voice in it. With an idle time set, it moves people
  there who neither talked nor used the keyboard or the mouse. The client only reports that
  there was activity (`Active`, at most every 30 s), never what it was; the server checks
  every 15 s.
- **Passwords** of the server and of channels, stored as Argon2id hashes with a salt, as PRD
  §10 asks. They are asked **once**: the server remembers who was admitted until the password
  changes, so the client stores no passwords. Those online or inside at the time of a change
  stay admitted. The owner is always admitted to the server.
- **Guessing**: one attempt at a channel password per second and user; a wrong server password
  costs half a second and a new connection. Without a password the client is told that one is
  needed (`RefuseReason::PasswordNeeded`) only after it has proved its identity.
- **One open channel** always stays, without a password and for every role: newcomers go there.
- **Way back**: `teamsay-server set-password` on the command line; an empty one removes it.
- **New dependency: `argon2`** (RustCrypto, default features off). A password hash must be slow
  and memory-hard, SQLite and the TLS stack offer none, and writing one ourselves is out of the
  question. In debug builds it is compiled with optimisation, or a login would take seconds.
- **Protocol version 6.**

## Limits
- Who was admitted to a channel is forgotten when the server restarts; to the server, not.
- A password shared by everyone does not tell who passed it on. Changing it is the remedy.
- Someone who only listens and does not touch the computer counts as away.

## Verification
- Store: hashes, admission until a change, order, limits, the last open channel, upgrades.
- Server (real QUIC): wrong, right and changed passwords, the attempt limit, a full channel, no
  voice in the AFK channel.
- Window: setting and typing both passwords, limit, icon, AFK mode, order.
