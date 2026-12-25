# ADR-0018: Roles of the server's own

Status: accepted · Date: 2026-12-26 · Replaces the fixed roles of
[ADR-0014](0014-roles-and-moderation.md)

## Context
ADR-0014 fixed four roles in code because nobody had asked for others. Now they are wanted:
any roles with any rights, a default one for newcomers, and channels for some roles only.

## Decision
- **A role** is a name, one of 8 colours and a set of nine permissions: speak, chat, channels,
  server password, mute, kick, ban, roles, audit log. The roles are an ordered list; each
  outranks those after it. A new server starts with Administrator, Moderator and Member, which
  can be changed or deleted like any other. At most 20.
- **The owner** is not a role in the list: at most one user, above all, with every permission.
  The previous owner gets the highest role.
- **One role per user**, not several. "Who outranks whom" and "why can they do this" then have
  one answer, and the badge on a character shows it.
- **The default role** belongs to everyone who was not given another one. It is stored as "no
  role", so choosing another default changes all of them at once. It cannot be deleted; the
  people of a deleted role get it.
- **Nobody can raise themselves**: one changes, moves, gives and deletes only roles below one's
  own, and adds or removes only permissions one has.
- **Access to a channel**: for everyone or for a list of roles. Whoever manages channels enters
  all. When the list, a role or someone's role changes, those who may no longer be there are
  moved to the entrance. Deleting the last role of a list leaves the channel closed, it does
  not open it. Closed channels stay visible, with the people in them.
- **The rules** are in `teamsay_protocol::moderation::Roles`: the server decides with them, the
  client uses the same ones to show only what would be allowed. A role without "speak" is
  silenced by the server, not only by the client.
- **Control frames up to 128 KiB** instead of 64: 200 channels with 20 roles each need 82 KiB in
  a snapshot.
- **Upgrade**: administrators, moderators and members keep their rights. Members become "no role".
- The three first names are shown in the user's language until they are renamed.

## Limits
- Permissions hold for the whole server; per channel there is only access.
- The client gives roles only to users who are online; for others there is `set-role`.

## Verification
- Every combination of actor, current and new role; granting without having; ranks of deleted
  roles. The largest snapshot fits a frame.
- Store: creating, moving, changing, deleting, the default, upgrade from version 3.
- Server (real QUIC): being moved out of a channel, no voice and no chat without permission, a
  newcomer's role.
- Window: making a role, opening a channel to it, giving it to a guest, deleting it.
