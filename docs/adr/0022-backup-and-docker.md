# ADR-0022: Backup and the Docker image

Status: accepted · Date: 2026-12-26

## Context
To move a server, people had to stop it and copy the right files. Many run everything in Docker.

## Decision
- **A backup is one file**: a copy of the database made with `VACUUM INTO`, which works beside a
  running server, with the certificate and the key in a table of its own. With the key the restored
  server has the same fingerprint, so nobody's app warns.
- `backup` and `restore` also use the standard output and input, so they work through `sudo`,
  `ssh` and `docker exec` without shared folders.
- **Restoring** checks the backup first and then replaces a server only with `--replace`; the old files are moved to
  `before-restore-…` beside it. It refuses while the server is running: SQLite cannot leave the WAL mode then.
- **The image** holds the static server and nothing else, runs as user 65532 and keeps its data in
  `/data`. The release publishes it to `ghcr.io/aloky/teamsay-server`, made from the same files as the downloads.
- **`TEAMSAY_OWNER_TOKEN`** (since 0.5.0): control panels such as Dokploy make up a secret and show it. While
  the server has no owner, that token makes one; after that it does nothing.
- **64-bit ARM** (since 0.5.0): built and tested on ARM machines, not cross-compiled. One image name serves
  both kinds of computer. CI also starts the server as on the processor of a Raspberry Pi 4 (emulated).

## Limits
- The backup is not encrypted. Whoever has it can pretend to be the server.
- No 32-bit ARM. Not tried on a real Raspberry Pi yet. A folder of the host mounted as `/data` must belong to user 65532; a volume does by itself.

## Verification
- A test moves a server; CI does it with the install script and between two containers.
