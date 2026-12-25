# ADR-0011: Control protocol v3 — replies, revisions, snapshots, ping

Status: accepted · Date: 2026-12-25 · Extends [ADR-0005](0005-control-protocol.md)

## Context
In version 2 the server silently ignored requests it could not carry out (unknown
channel, invalid chat text, rate limit), so the client could not tell the user. A client
also had no way to notice a missed event or a server that stopped handling messages.
PRD §9 asks for a `request_id` with a result or error code, event revisions with a
snapshot after a gap, and Ping/Pong.

## Decision
`CONTROL_VERSION = 3`. The handshake (ADR-0009) and framing are unchanged, so version 2
clients still get a readable `VersionMismatch`.

- **Requests**: `Join`, `SetState`, `Chat` and the new `Snapshot` carry `request_id: u32`,
  chosen by the client. The server sends exactly one `Reply { request_id, code }` for
  each: 0 = ok, 1 = rate limited, 2 = unknown channel, 3 = invalid text. Events and
  snapshots caused by a request are sent before its reply. A request that changes nothing
  is ok without an event. Malformed frames still end the session.
- **Revisions**: `UserJoined`, `UserLeft`, `UserMoved` and `UserState` carry a server-wide
  `revision: u64`, each one higher than the last. It is increased under the same lock that
  changes the state, so all clients see one order. It restarts with the server.
- **Chat has no revision**: channel chat goes only to that channel, which would look like
  a gap to everyone else, and chat is not part of the state.
- **Snapshot**: `Welcome` contains the full state and its revision, so every join and
  reconnect starts from one. A client that sees a gap requests a snapshot, ignores state
  events until it arrives, then continues from its revision. If the request is refused,
  the client asks again at the next ping.
- **Ping**: `Ping { token }` / `Pong { token }`. The client pings at once and then every
  5 s; no answer for 10 s ends the connection. QUIC keep-alive (5 s, idle timeout 10 s)
  already finds a dead network; the ping finds a stuck server and measures the round trip
  including server handling. Pings have their own limit (5/s, excess ignored) so that a
  burst of requests cannot make the server look dead.
- The client logic is `teamsay_session::control::ControlState`, without I/O.

## Consequences
- The desktop client shows refused requests in the log and the control round trip
  ("Отклик") next to the network ping.
- The stream is reliable and ordered, so a gap should only come from a bug; resync keeps
  such a bug from leaving a wrong user list.
- Client and server must be updated together.

## Verification
- Server (real QUIC): replies with ids and codes, event before reply, rate limit with
  pings still answered, revisions without gaps, snapshot equal to the event history.
- Client logic: gap → one snapshot request → resume; refused snapshot asked again;
  refusals matched to requests; unanswered ping is an error.
- Client session against a real server: request, event, refusal, snapshot, ping.
