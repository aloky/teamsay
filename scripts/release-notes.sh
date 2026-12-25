#!/usr/bin/env bash
# Prints the text of a release, taken from CHANGELOG.md: scripts/release-notes.sh v0.2.0
set -euo pipefail
version="${1#v}"
notes=$(awk -v v="$version" '
  { sub(/\r$/, "") }
  /^## / { on = ($2 == v); next }
  on { print }
' "$(dirname "$0")/../CHANGELOG.md")
if [ -z "${notes//[[:space:]]/}" ]; then
  echo "CHANGELOG.md says nothing about $version" >&2
  exit 1
fi
printf '%s\n\n' "$notes" | sed '/./,$!d'
previous=$(awk -v v="$version" '/^## / { if (found) { print $2; exit } found = ($2 == v) }' "$(dirname "$0")/../CHANGELOG.md")
if [ -n "$previous" ]; then
  echo "**All changes:** https://github.com/aloky/teamsay/compare/v$previous...v$version"
fi
