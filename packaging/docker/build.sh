#!/bin/bash
# Builds the image from the servers in dist/. The options are those of "docker buildx build":
#   build.sh --load -t teamsay-server
#   build.sh --platform linux/amd64,linux/arm64 --push -t ghcr.io/aloky/teamsay-server:latest
set -euo pipefail
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/data"
cp "$(dirname "$0")/Dockerfile" "$work"
# The names on the left are Docker's.
for pair in amd64:x64 arm64:arm64; do
    file=dist/teamsay-server-linux-${pair#*:}.tar.gz
    [ -f "$file" ] || continue
    mkdir "$work/${pair%:*}"
    tar -xzf "$file" -C "$work/${pair%:*}" ./teamsay-server
done
docker buildx build --provenance=false "$@" "$work"
