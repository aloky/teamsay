#!/bin/bash
# Builds TeamSay-macos.dmg (Apple silicon and Intel) into dist/. Run on macOS from the
# repository root. Signed ad hoc only: without an Apple developer certificate the user has
# to allow the first start in System Settings.
set -euo pipefail
export MACOSX_DEPLOYMENT_TARGET=11.0
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
targets=(aarch64-apple-darwin x86_64-apple-darwin)
rustup target add "${targets[@]}"
for t in "${targets[@]}"; do
    cargo build --release --locked -p teamsay-desktop --target "$t"
done

work=$(mktemp -d)
app="$work/dmg/TeamSay.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" dist
lipo -create -output "$app/Contents/MacOS/teamsay" \
    "target/${targets[0]}/release/teamsay" "target/${targets[1]}/release/teamsay"
sed "s/@VERSION@/$version/" packaging/macos/Info.plist > "$app/Contents/Info.plist"
icons="$work/teamsay.iconset"
mkdir "$icons"
for n in 16 32 128 256 512; do
    sips -z $n $n assets/logo/mark-512.png --out "$icons/icon_${n}x${n}.png" > /dev/null
done
for n in 16 32 128 256; do
    sips -z $((n * 2)) $((n * 2)) assets/logo/mark-512.png --out "$icons/icon_${n}x${n}@2x.png" > /dev/null
done
iconutil -c icns "$icons" -o "$app/Contents/Resources/teamsay.icns"
cp LICENSE-MIT LICENSE-APACHE "$app/Contents/Resources/"
codesign --force --sign - "$app"
codesign --verify --strict "$app"

ln -s /Applications "$work/dmg/Applications"
hdiutil create -volname "TeamSay" -srcfolder "$work/dmg" -format UDZO -ov dist/TeamSay-macos.dmg
