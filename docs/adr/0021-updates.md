# ADR-0021: Updates

Status: accepted · Date: 2026-12-26

## Context
The app is one file that people download by hand. Few would do that again for every version.

## Decision
- **Looking**: when the window opens, at most once a day, the app follows
  `releases/latest` on GitHub to the name of the version. Nothing about the user is sent. A setting
  turns it off. **Nothing is installed without a click.**
- **Installing** (Windows): download `TeamSay.exe` of that version and `SHA256SUMS.txt`, compare, rename
  the running program to `TeamSay.old`, put the new one in its place, start it, connect again. If
  anything fails, the old one stays. The new one removes `TeamSay.old` as soon as the old one has closed.
- **`curl.exe` of the system** does the transfers; it is part of Windows 10 since 1803. An HTTPS
  client with its certificates would add to the size of the app. Only HTTPS, by its full path.
- **macOS** (since 0.4.0): the same with `TeamSay-macos.dmg`. The app is copied out of the image,
  its signature checked, and `TeamSay.app` replaced as a whole. What `curl` downloads is not marked as
  coming from the internet, so macOS does not refuse the first start. The app has no Apple certificate,
  so every version is another program for the permissions: the old one for Accessibility is removed with
  `tccutil`, and the app asks again.

## Limits
- **Signature** (since 0.8.0): the checksums come from the same place as the files, so the list is
  signed (`SHA256SUMS.txt.sig`, ECDSA P-256). The app, `install.sh` and the server's `update.sh` carry the
  public key (`packaging/release.der`) and refuse a release that is not signed with it. Someone who can
  replace the files of a release cannot sign them. Someone who can run the workflow with its secrets can.
- An older signed version could be offered to the app as a new one. The server compares versions.
- A lost key means that nobody can update with the button: a copy is kept outside GitHub.
- A folder without the right to write needs a download by hand; so does a Mac app that was not moved
  out of the disk image or the downloads.

## Verification
- Versions, the redirect, the checksum and the swap in tests; the whole way with a real release.
