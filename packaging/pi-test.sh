#!/bin/bash
# Starts the ARM server $1 the way a Raspberry Pi would: on the older processor of a Pi 4, and
# with memory pages of 16 KB, which the system of a Pi 5 uses.
set -euo pipefail
command -v qemu-aarch64-static > /dev/null || sudo apt-get install -y qemu-user-static > /dev/null
aligned=$(readelf -lW "$1" | awk '$1 == "LOAD" { print $NF }')
test -n "$aligned"
for size in $aligned; do test $((size)) -ge 16384; done
data=$(mktemp -d)
trap 'rm -rf "$data"' EXIT
pi() { qemu-aarch64-static -cpu cortex-a72 "$@"; }
pi "$1" version
code=0
timeout --preserve-status -s KILL 10 qemu-aarch64-static -cpu cortex-a72 "$1" serve --data-dir "$data" > "$data/log" 2>&1 || code=$?
cat "$data/log"
# 137: it was still running when its time was up.
test "$code" = 137
pi "$1" fingerprint --data-dir "$data"
