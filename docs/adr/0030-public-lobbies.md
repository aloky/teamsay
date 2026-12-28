# ADR-0030: Public lobbies

Date: 2026-12-26. Status: accepted.

## Context

To talk, somebody had to run a server. Whoever only wants to try TeamSay, or to play with friends for an
evening, has none.

## Decision

One public server holds many temporary lobbies. It is a program and a repository of its own
(`teamsay-public-server`), so that a server for one's own people stays as small as it is. It uses the
protocol, transport and server crates of this repository.

- A lobby is a relay like any other, with its data in memory only. Everything known from servers works in
  it: channels, roles, passwords, moderation.
- All lobbies share one UDP port. The client names the lobby in the server name of the TLS handshake,
  `ID.lobby.teamsay`. A connection without such a name is for questions: the list, or a new lobby.
- An id has six characters without vowels and without those easily confused, the first one a letter. The
  address is `server:id` or `server:port:id`; invite links work with it.
- Whoever creates a lobby gives a name, a password if wanted, and says whether it is listed. The request
  carries their public key; that key is the owner from the first connection on. There is no token.
- A lobby is removed 60 s after the last person has left. Connections to one that is gone are closed with
  code 5, and the client does not try again.
- The list is live: the app asks once, and the server sends the list again within half a second of every
  change. The connection exists only while the first screen is shown and the window is neither minimized
  nor closed. The question carries no nickname and no key. Lobbies are not added to the saved servers.
- The newest lobbies come first. The first screen shows five; a sheet has all of them and a search by name,
  which happens in the app.
- The certificate is trusted on first use, as with other servers (ADR-0010), once for all lobbies. Since
  ADR-0031 its fingerprint is in the app.
- Limits: 200 lobbies, 50 people in one, 1000 connections in all, 2000 people who look at the
  list (others get it without the changes); per address 5 lobbies at a time and
  20 an hour. The operator can close a lobby by its id.

## Consequences

- The app contacts a server that the user did not enter. The site says so.
- Voice was encrypted only on the way, so whoever runs the public server could listen. Changed by
  ADR-0031.
- The names of lobbies are written by strangers and shown to everybody. There is no filter; closing by hand
  is the only means so far.
- With many lobbies and many people looking, every change goes to all of them: the whole list, up to some
  kilobytes each.
- Whether 1000 connections fit on a given machine has not been measured.
