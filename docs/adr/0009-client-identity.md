# ADR-0009: Client identity and authentication

Status: accepted · Date: 2026-12-19

## Context
Until now a user was a nickname: anyone could connect under any name, and the id
changed with every connection. PRD §10 asks for a local Ed25519 key pair per client,
a persistent `user_id` bound to the public key, authentication by signing a one-time
challenge bound to the session and protocol domain, the secret in the system
credential store, no replay, and bounded handshake time. §9 asks for version
negotiation before authentication with a clear error.

## Decision

### Handshake (control protocol version 2)
```text
client → Hello { version: 2, nickname, public_key }
server → Challenge { nonce: 32 random bytes }        | Refused
client → Authenticate { signature }
server → Welcome { user_id, ... }                     | Refused(AuthFailed | ...)
```
The client signs, with its Ed25519 key:

```text
"teamsay/1 client-auth\0" || exporter || nonce || public_key
exporter = TLS-Exporter("EXPORTER-teamsay-client-auth", "", 32)   (RFC 8446 §7.5)
```

- **Replay**: the nonce is fresh per connection (system RNG).
- **Relay to another connection** (a machine in the middle that holds its own TLS
  sessions to both sides): the exporter is derived from this TLS session's secrets
  and differs on every connection, so a signature made for one connection fails on
  any other. A test checks both ends derive the same value and two connections
  different ones.
- **Domain separation**: the prefix makes these signatures useless for anything else.
- The whole handshake has the existing 5 s deadline.
- **Version first**: the server reads the version field of `Hello` before parsing the
  rest, so a version-1 client (whose `Hello` has no key) gets
  `Refused(VersionMismatch)`, not a protocol error. New refusal reasons: `AuthFailed`,
  `ServerError`.

### Server: users in SQLite
- `data/teamsay.db`, table `users(id, public_key UNIQUE, display_name, created_at,
  last_seen_at)` as in PRD §12. Migrations are numbered by `PRAGMA user_version` and
  each runs in a transaction; foreign keys on, WAL journal. A database from a newer
  server is refused, not modified.
- The key's row id is the persistent `user_id`, which is also the voice `sender_id`.
  The nickname is updated on each login (`display_name`); it stays unique among
  online users.
- **One session per identity**: a second login with the same key replaces the first
  (old connection closed, others see `UserLeft` then `UserJoined`). This is what a
  reconnect after a dead connection needs, before the server's idle timeout notices.
  Sessions carry a number so the old one, when it ends, cannot remove the new one.
- **rusqlite (bundled SQLite) instead of sqlx** (PRD §7 names sqlx): writes are rare
  (once per login) and short, so an async driver brings no benefit; rusqlite has far
  fewer dependencies and no macros, and the bundled SQLite needs nothing installed on
  the host. Calls run on Tokio's blocking pool.

### Client: key in the system credential store
- `apps/desktop`: the PKCS#8 secret is stored with `keyring` (named in PRD §7) under
  service `TeamSay`, account `identity-ed25519` — on Windows, Credential Manager,
  encrypted for the Windows user. Never in `client.cfg` or logs; `ClientKey`'s
  `Debug` prints only the public key (tested).
- Created on first connect. If the store fails, the key lives for this session only
  and the chat shows why (servers then see a new user each start). A stored secret
  that fails to parse is reported and **not overwritten**, which would lose the
  identity for good.
- `teamsay-spike` and the bench use a new key per run (test tools); each run adds
  rows to `users`.
- Ed25519, randomness and the exporter come from aws-lc-rs and Quinn, already in
  the tree for TLS: no new crypto dependency.

## Consequences and limits
- Authentication identifies users; it does not authorize them. Anyone who can
  generate a key and knows the address and fingerprint can still join, so the
  server must not be exposed publicly yet. Server password (Argon2id), roles,
  permissions and bans follow (PRD §10–11).
- Identity export (moving the key to another PC) is not implemented; PRD wants it as
  a separate protected function.
- Non-Windows desktop builds have no credential store backend configured yet.
- Version 1 clients and servers cannot talk to version 2 ones; both get a clear
  version error.
- To remove the stored identity on Windows: `cmdkey /delete:identity-ed25519.TeamSay`.

## Verification
- Protocol: round trips of the new messages, `hello_version` on v1 and v2 bodies,
  `auth_message` changes with every input.
- Transport: signature fails for another exporter, nonce or key; stored PKCS#8
  restores the same key; exporter equal on both ends and different per connection
  (real QUIC).
- Server (real QUIC): same key keeps its id and replaces the old session, and the old
  session ending leaves the new one; a signature over a wrong exporter and a
  signature by another key are refused with `AuthFailed`; a v1 `Hello` gets
  `VersionMismatch`; the store keeps ids across reopening and refuses a newer schema.
- By hand: the desktop client started twice got user id 1 both times; the key
  appeared in Credential Manager; the bench still measures 76.6 ms.
