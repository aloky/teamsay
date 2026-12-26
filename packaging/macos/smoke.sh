#!/bin/bash
# Installs the app from the disk image, checks that it opens a window and invite links, and
# that an update can replace it.
set -euo pipefail
app="$HOME/Applications/TeamSay.app"
register=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
mount=$(mktemp -d)
hdiutil attach -nobrowse -mountpoint "$mount" dist/TeamSay-macos.dmg > /dev/null
mkdir -p "$HOME/Applications"
ditto "$mount/TeamSay.app" "$app"
hdiutil detach -force "$mount" > /dev/null

echo "== opens a window"
"$app/Contents/MacOS/teamsay" 2> smoke.err &
pid=$!
sleep 8
screencapture -x dist/smoke-macos.png || true
cat smoke.err
kill -0 $pid
if grep -q "cannot open window\|panicked" smoke.err; then exit 1; fi
kill $pid
wait $pid || true

echo "== opens invite links, started by one and while it runs"
"$register" -f "$app"
: > "$PWD/link.err"
open --stderr "$PWD/link.err" "teamsay://join/127.0.0.1:7443"
sleep 8
screencapture -x dist/smoke-macos-link.png || true
cat link.err
test "$(grep -c 'opened by a link' link.err)" = 1
open "teamsay://join/127.0.0.2:7443"
sleep 3
cat link.err
test "$(grep -c 'opened by a link' link.err)" = 2
test "$(pgrep -x teamsay | wc -l)" -eq 1
pkill -x teamsay

echo "== a copied key leaves the clipboard"
cargo test --locked -p teamsay-desktop -- --ignored a_copied_key

echo "== an update replaces it"
TEAMSAY_DMG="$PWD/dist/TeamSay-macos.dmg" cargo test --locked -p teamsay-desktop -- --ignored the_app_is_replaced
