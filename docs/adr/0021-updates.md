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
  anything fails, the old one stays.
- **`curl.exe` of the system** does the transfers; it is part of Windows 10 since 1803. An HTTPS
  client with its certificates would add to the size of the app. Only HTTPS, by its full path.
- **macOS**: the button opens the download page. The app is not signed with Apple, so the user has
  to allow every new version anyway.

## Limits
- The checksum comes from the same place as the file: it finds damage, not a taken-over GitHub
  account. The releases carry GitHub's build attestations for those who want to check; the app does not.
- A folder without the right to write needs a download by hand.

## Verification
- Versions, the redirect, the checksum and the swap in tests; the whole way with a real release.
