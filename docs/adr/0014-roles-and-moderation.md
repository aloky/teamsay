# ADR-0014: Roles, moderation and the audit log

Status: accepted, fixed roles replaced by [ADR-0018](0018-custom-roles.md) · Date: 2026-12-26 · Replaces the administrator flag of
[ADR-0013](0013-channels-and-administrators.md)

## Context
The administrator flag allowed everything to everyone who had it, including against each
other, and there was no way to deal with a disturbing user. PRD §11 names the roles and
rights, US-06 asks for kick, ban and a log of administrative actions.

## Decision
- **Fixed roles in code**, not the `roles`, `permissions` and `user_roles` tables of PRD
  §12: `users.role` is member, moderator, admin or owner. Nobody has asked for custom roles,
  and four fixed ones can be tested exhaustively. The rules are in
  `teamsay_protocol::moderation`; the server decides with them, the client uses the same
  ones to show only what would be allowed.

  | Role | Rights |
  |---|---|
  | moderator | mute, kick |
  | admin | also channels, bans, audit log, making moderators |
  | owner | also making administrators, handing over ownership |

- **Only on lower roles**: nobody can act on an equal, a higher role or themselves, nor give
  a role that is not below their own. The exception is the owner handing over the server and
  becoming an administrator.
- **One owner**, enforced by a unique index. The one-time token from the command line
  (`owner-token`, formerly `admin-token`) now makes its user the owner and the previous one
  an administrator, which is also the way back after a lost key. The upgrade makes existing
  administrators role `admin` (the database cannot tell which of them is the owner) and
  drops unused tokens.
- **Server mute** is stored with the user, so reconnecting does not lift it. The server drops
  the voice; the user's own client also stops sending and says so. A new owner is unmuted,
  because nobody could do it for them.
- **Kick** closes the connection with code 3 and the reason; **ban** with code 4, and the
  identity is refused at login (`RefuseReason::Banned` with the end of the ban). The client
  does not reconnect after either. A user has one ban at a time, a new one replaces it.
- **Audit log**: written in the transaction of the change itself, with the names at that
  time. Refused attempts are only in the server's log. Read page by page, 50 entries, so that
  a page fits a control frame; bans likewise. Nothing deletes old entries yet.
- **Order**: a login takes the same lock as administrative changes. Otherwise a login that
  had read "not banned" could enter just after the ban.
- **Command line**: `staff`, `set-role`, `bans`, `unban`, `audit`. It outranks everyone.
  Rights change at once because the database is asked for each request; what clients show
  changes at the user's next connection.
- **Protocol version 5.**

## Limits
- A ban holds an identity, not a person: deleting the key gives a new identity. Banning
  addresses would hit everyone behind the same NAT and is easy to evade too. What keeps
  strangers out is the server password, the next step.
- No guest role: PRD §11 defines it by server settings that do not exist yet. No rights per
  channel (`channel_acl`).
- The client changes roles only of users who are online; for others there is `set-role`.

## Verification
- Every combination of actor, current and new role; every right of every role.
- Store: refusals without the rank, expiry and replacement of bans, paging, names in the log,
  upgrade from version 2.
- Server (real QUIC): mute across a reconnect, kick and ban with reasons, a login during a
  ban. That test fails without the lock.
- Client: a kicked session does not come back.
- Window: the interface is laid out without a window, widgets are found by their text and
  clicked, against a real server (`apps/desktop/src/ui_tests.rs`). This found that the text
  of tree rows took their clicks, so their context menus opened only beside the text.
