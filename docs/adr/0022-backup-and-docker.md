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
  `/data`. The release publishes it to `ghcr.io/aloky/teamsay-server`, made from the same file as the download.

## Limits
- The backup is not encrypted. Whoever has it can pretend to be the server.
- Only x86-64. A folder of the host mounted as `/data` must belong to user 65532; a volume does by itself.

## Verification
- A test moves a server; CI does it with the install script and between two containers.
