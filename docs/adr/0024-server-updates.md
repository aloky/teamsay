# ADR-0024: The owner updates the server in the app

Status: accepted · Date: 2026-12-26

## Context
The app updates with one click (ADR-0021), the server needed a command over SSH. Owners put that off.

## Decision
- **Asking**: the app opens another QUIC stream beside the control stream, with one question and one
  answer: the server's version, whether it can update itself, and how the last update went. Servers before
  0.6.0 never look at that stream, so `CONTROL_VERSION` stays 6. Only the owner gets an answer.
- **The server gets no new rights.** It still runs as `teamsay` with a read-only system. To update it
  creates `/var/lib/teamsay/update-request`; a systemd path unit sees that and runs
  `teamsay-update.service` as root. The file says nothing: the script knows by itself where the releases
  are, takes only the latest one and only if it is newer. Whoever takes over the server can at most cause an
  official update.
- **The script** (`packaging/update.sh`) downloads and checks the release first, then stops the server,
  makes a backup, puts the new files in place and starts it. If it does not stay up for five seconds, the old
  files and the backup come back. The status is in a directory that belongs to root.
- The installer uses the same script to put the files in place, so there is one list of them.
- **Docker, Windows and servers installed by hand**: the app only says that there is a new version. A
  container cannot replace itself.

## Limits
- As for the app, the checksum comes from the same place as the file.
- The server must be on 0.6.0 once before the button works.
- "Stays up" does not mean that everything works.

## Verification
- CI presses the button on a real systemd: an update, a version that ruins the database and does not
  start, an older version and a damaged download.
- Tests: only the owner may ask; the button in the app, with a failed update.
