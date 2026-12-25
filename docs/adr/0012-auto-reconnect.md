# ADR-0012: Automatic reconnect

Status: accepted · Date: 2026-12-25

## Context
PRD US-05 asks the client to restore the session after a short outage with a bounded
backoff; §13 sets a target of at most 10 s after the network is back. Until now a lost
connection dropped the user to "not connected".

## Decision
- **Where**: inside `teamsay_session::link::Link`. Its task makes the connection again;
  the link, its audio channels and its event queue stay, so audio devices are not
  reopened. The UI gets `Reconnecting { attempt }`, then `Reconnected(Welcome)` with the
  full state, or `Closed`.
- **Detection**: keep-alive every 1.5 s and idle timeout 5 s (were 5 s and 10 s).
- **Backoff**: 0.5, 1, 2, then 4 s, each spread randomly over its second half so that
  clients do not all return to a restarted server at once. It starts over only after a
  session of 10 s. Attempts go on until the user disconnects.
- **Restored**: identity (same key, so same user id), the channel if it still exists, and
  mute/deafen. A channel or mute change made while offline applies after the reconnect.
- **Voice** recorded while offline is dropped. After a reconnect nothing is sent until the
  server has answered the `Join`, otherwise the first channel would hear it.
- **Chat** is not queued: a message without a confirmation is reported as not sent. If the
  connection broke between delivery and reply, it may have arrived anyway.
- **No retry** when trying again cannot help or must not happen: changed certificate
  (ADR-0010; reconnects are pinned to the certificate of the first connection), nickname
  taken, other protocol version, failed authentication, and a session replaced by the same
  user elsewhere (close code 2) — otherwise two clients would replace each other forever.
- A failed **first** connection is still reported at once, not retried.

## Verification
Session tests against a real server on localhost (Windows 10):
- server restart: same user id, channel and mute restored; chat meanwhile is refused;
- outage simulated by a UDP proxy that drops everything: loss noticed after 6.5 s, session
  restored 1.4 s after the network returned (one run; the test fails above 10 s);
- a replaced session closes and does not come back.

Not measured: real Wi-Fi loss, sleep/resume, change of network.
