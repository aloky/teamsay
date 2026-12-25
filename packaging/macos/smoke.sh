#!/bin/bash
# Starts the app from the disk image and checks that it opens a window.
set -euo pipefail
mount=$(mktemp -d)
hdiutil attach -nobrowse -mountpoint "$mount" dist/TeamSay-macos.dmg > /dev/null
"$mount/TeamSay.app/Contents/MacOS/teamsay" 2> smoke.err &
pid=$!
sleep 8
screencapture -x dist/smoke-macos.png || true
cat smoke.err
kill -0 $pid
if grep -q "cannot open window\|panicked" smoke.err; then exit 1; fi
kill $pid
