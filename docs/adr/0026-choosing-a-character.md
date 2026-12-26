# 26. Choosing a character

Date: 2026-12-26

## Context

A user's character is made of their number on the server, so nobody can have another one. People
want to. A new field of `User` or a new event would end the session of every program that does not
know it.

## Decision

- A character is still made of a number; a user may now choose another number at random. It is kept
  in the settings of the program, like the nickname, and is the same on every server.
- The program tells it on a stream of its own, `Ask::Faces`, as in ADR-0024 and ADR-0025. The answer
  is the list of all who are online and have chosen one, also without telling anything.
- When somebody chooses, the server announces the existing `UserState` with nothing new in it. No
  other event does that. Programs from 0.8.0 then ask for the list, for older ones nothing changes.
  They also ask after connecting and when somebody connects.
- The server keeps the numbers in memory only: the programs tell them after each connection.
  It takes one per user and second.

## Consequences

No new `CONTROL_VERSION` and no change of the database. Older programs and servers show the
character made of the user's number; on an older server only the user sees the chosen one.
