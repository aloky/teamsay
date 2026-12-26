#!/bin/bash
# Puts target/macos/teamsay (from build.sh) into dist/TeamSay-macos.dmg. Run on macOS from the
# repository root. With MAC_CERTIFICATE and the other MAC_* variables (docs/DEVELOPMENT.md) it
# is signed and notarized by Apple; without them the signature is ad hoc and the user has to
# allow the first start in System Settings.
set -euo pipefail
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
work=$(mktemp -d)
app="$work/dmg/TeamSay.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" dist
cp target/macos/teamsay "$app/Contents/MacOS/teamsay"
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

dmg=dist/TeamSay-macos.dmg
image() {
    ln -s /Applications "$work/dmg/Applications"
    hdiutil create -volname "TeamSay" -srcfolder "$work/dmg" -format UDZO -ov "$dmg"
}

if [ -z "${MAC_CERTIFICATE:-}" ]; then
    # A release that Apple does not know is not published by accident.
    if [[ "${GITHUB_REF:-}" == refs/tags/* ]]; then
        echo "::error::No Apple certificate for a release"
        exit 1
    fi
    echo "::warning::No Apple certificate: signed ad hoc"
    codesign --force --sign - "$app"
    codesign --verify --strict "$app"
    image
    exit
fi

# The key lives in a keychain of its own that goes away with this script.
keychain="$work/signing.keychain-db"
pass=$(uuidgen)
trap 'security delete-keychain "$keychain" 2> /dev/null || true; rm -rf "$work"' EXIT
security create-keychain -p "$pass" "$keychain"
security set-keychain-settings -lut 3600 "$keychain"
security unlock-keychain -p "$pass" "$keychain"
base64 --decode <<< "$MAC_CERTIFICATE" > "$work/cert.p12"
security import "$work/cert.p12" -k "$keychain" -P "$MAC_CERTIFICATE_PASSWORD" -T /usr/bin/codesign
rm "$work/cert.p12"
security set-key-partition-list -S apple-tool:,apple: -s -k "$pass" "$keychain" > /dev/null
# codesign looks for the chain in the search list.
security list-keychains -d user -s "$keychain" login.keychain-db
identity=$(security find-identity -v -p codesigning "$keychain" \
    | awk '/Developer ID Application/ { print $2; exit }')
if [ -z "$identity" ]; then
    echo "::error::MAC_CERTIFICATE is not a valid Developer ID Application certificate with its key"
    exit 1
fi
sign=(codesign --force --timestamp --keychain "$keychain" --sign "$identity")

printf '%s\n' "$MAC_NOTARY_KEY" > "$work/notary.p8"
notary=(--key "$work/notary.p8" --key-id "$MAC_NOTARY_KEY_ID" --issuer "$MAC_NOTARY_ISSUER")
notarize() {
    local id
    xcrun notarytool submit "$1" "${notary[@]}" --wait --timeout 30m 2>&1 | tee "$work/notary.log" || true
    grep -q "status: Accepted" "$work/notary.log" && return
    id=$(awk '$1 == "id:" { print $2; exit }' "$work/notary.log")
    [ -z "$id" ] || xcrun notarytool log "$id" "${notary[@]}" || true
    echo "::error::Apple has not accepted $(basename "$1")"
    return 1
}

"${sign[@]}" --options runtime --entitlements packaging/macos/entitlements.plist "$app"
codesign --verify --strict "$app"
# The app carries Apple's answer itself, so that it also starts without the internet.
ditto -c -k --keepParent "$app" "$work/TeamSay.zip"
notarize "$work/TeamSay.zip"
xcrun stapler staple "$app"
image
"${sign[@]}" "$dmg"
notarize "$dmg"
xcrun stapler staple "$dmg"
# What a Mac asks before it opens a download.
spctl --assess --type execute --verbose=2 "$app"
spctl --assess --type open --context context:primary-signature --verbose=2 "$dmg"
