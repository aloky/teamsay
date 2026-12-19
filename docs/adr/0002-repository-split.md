# ADR-0002: Client and server in separate repositories

Status: superseded by [ADR-0007](0007-single-repository.md) · Date: 2026-12-19

## Context
PRD §7.2 describes one Cargo workspace with `apps/desktop` and `apps/server`. The
project uses two repositories instead: `teamsay-client` and `teamsay-server`, so that
the server is installed on its own (binary or Docker image, PRD §14) and end users
download only the desktop client. The protocol and the QUIC/TLS transport are needed
by both.

## Decision
- Shared crates (`protocol`, `transport`, later `test-support`) live in `teamsay-client`
  under `crates/`.
- `teamsay-server` depends on them through `[workspace.dependencies]` as a git
  dependency pinned to a `rev`. To develop both at once, a developer adds an
  uncommitted `[patch."https://github.com/aloky/teamsay-client.git"]` entry pointing at
  a local checkout.
- Server-only crates (`server-core`, `storage`) live in `teamsay-server`.
- A change to the wire protocol lands in `teamsay-client` first; the server then bumps
  the pinned `rev` in the same change that adapts to it.

## Consequences
- Building the server from source fetches the client repository. Installing the server does not: the release binary and Docker image are
  self-contained. If `teamsay-client` becomes private, server CI needs read access to it.
- Protocol changes are two commits in two repositories; the pinned `rev` makes the
  pairing explicit and reproducible.
- This ADR is mirrored in both repositories.
