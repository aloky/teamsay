# ADR-0007: One repository for client and server

Status: accepted · Supersedes [ADR-0002](0002-repository-split.md) · Date: 2026-12-19

## Context
ADR-0002 split the project into `teamsay-client` and `teamsay-server`, with the server
pulling the shared crates as a git dependency pinned to a commit. In practice every
protocol change touched both repositories, needed a push, a rev bump and a local
`[patch]` override to work across them. The project is also meant to be shown as one
open-source solution, which a single repository does better.

## Decision
- One Cargo workspace, as PRD §7.2 describes: `crates/*` (shared), `apps/desktop`,
  `apps/server`, `apps/spike`.
- The server's history was merged in (`git merge --allow-unrelated-histories`), so its
  commits stay visible. The shared crates are path dependencies in
  `[workspace.dependencies]`; the git pin and the local `[patch]` are gone.
- Separate delivery stays: server and client are separate binaries and packages
  (`cargo build -p teamsay-server` / `-p teamsay-desktop`); the server's dependency tree
  does not include egui, audio or the tray.

## Consequences
- A protocol change and both of its ends land in one commit and are tested together by
  `cargo test --workspace`.
- `cargo test --workspace` builds the GUI and audio crates too, so building the server on
  a Linux host with only the server's dependencies needs `-p teamsay-server`.
- The repository was renamed from `teamsay-client` to `teamsay`:
  <https://github.com/aloky/teamsay>. The old `teamsay-server` repository is no longer
  developed.
