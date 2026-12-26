# 25. Changing the nickname while connected

Date: 2026-12-26

## Context

The nickname was sent with `Hello` only, so a new one needed another connection. A new request or
event on the control stream would end the session of every client or server that does not know it.

## Decision

- The client asks on a stream of its own, like the owner's questions (ADR-0024):
  `Ask::Rename`, answered with done, taken or refused. A server before 0.7.1 does not answer; the
  client then keeps the nickname for the next connection and says so.
- The server checks it as at the entrance (length, characters, nobody online has it), one in a
  second for each user, saves it, and announces it with the existing `UserJoined`. Clients of any
  version replace the user they know by that number; those before 0.7.1 write "connected" in the
  chat, which is harmless.
- Reconnecting uses the new nickname.

## Consequences

No new `CONTROL_VERSION`. The nickname is the same on every server; if it is taken on this one,
nothing changes anywhere.
