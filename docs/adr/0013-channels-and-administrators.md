# ADR-0013: Persistent channels and the first administrators

Status: accepted, the administrator flag and its commands replaced by
[ADR-0014](0014-roles-and-moderation.md) · Date: 2026-12-25 · Extends
[ADR-0011](0011-control-replies-and-revisions.md)

## Context
Channels came from the command line and were lost with it. US-06 and US-07 ask for channels
that administrators create, rename and delete and that survive a restart. Roles (PRD §11)
do not exist yet, but channel management without any permission check would let anyone who
can connect delete every channel.

## Decision
- **Storage** (migration 2): `channels(id, name, position, created_at)`,
  `server_settings(key, value)`, `users.is_admin`, `admin_tokens(hash, expires_at)`.
  Channel ids are never reused, so a client that returns to its channel by id cannot end
  up in another one.
- **Command line**: `--channel` fills a database that has no channels and is ignored
  afterwards. `--server-name` is stored; without it the stored name is used.
- **One flag instead of roles**: a user is an administrator or not. This is the smallest
  thing that keeps "deny by default" (PRD §11). Roles will replace the flag.
- **First administrator** (PRD §10): `teamsay-server admin-token` prints a one-time token,
  valid for 60 minutes by default; the user enters it in the client. 128 random bits, only
  the SHA-256 is stored, a new token replaces the unused one, and neither side logs it.
  `admins` lists administrators, `admin-revoke ID` removes one.
- **Protocol version 4**: requests `CreateChannel`, `RenameChannel`, `DeleteChannel`,
  `ClaimAdmin`; events `ChannelCreated`, `ChannelRenamed`, `ChannelDeleted`, `UserAdmin`;
  `User.admin`; error codes 4–10.
- **Checks** are made by the server in the same database transaction as the change, so a
  revoked administrator loses the rights at once. The client learns of a revocation at its
  next connection; until then its menu items lead to "forbidden".
- **Order**: administrative requests run one at a time, database first, then the state in
  memory and the events. Database work runs outside the lock that voice relaying uses.
- **Deleting** a channel moves its users to the first remaining channel (`UserMoved`, then
  `ChannelDeleted`). The last channel cannot be deleted.
- **Limits**: 200 channels and `--max-peers` up to 200, so that a snapshot with the longest
  names fits one 64 KiB control frame. Channel names are unique ignoring case.

## Not included
Roles, kick/ban, audit log (changes are only in the server's log), channel order, nesting,
capacity and channel passwords.

## Verification
- Store: one-time and expiring tokens, revocation, channel rules, upgrade from version 1.
- Server (real QUIC): refusals for ordinary users, events and their order, users moved out
  of a deleted channel, channels and administrators after a restart, a token made while the
  server is running.
