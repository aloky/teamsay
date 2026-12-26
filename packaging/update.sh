#!/bin/bash
# Updates a TeamSay server that site/install.sh has installed.
#
#   update.sh              the latest release; teamsay-update.service runs this as root when
#                          the owner presses the button in the app
#   update.sh place DIR    only puts the files of an unpacked release where they belong
#
# If the new version does not run, the old one comes back with its data.
set -Eeuo pipefail

FROM=https://github.com/aloky/teamsay/releases/latest/download
# Every release is signed. The same key as packaging/release.der.
KEY=MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEGYG7cLb0DgSjeds1BhbGnYGp2+xuNOXyFAwczSZmwptw+gn1z9w/5EXgLYASRveXUBfkfht9qLQjpl39mCjhcg==
BIN=/usr/local/bin/teamsay-server
LIB=/usr/local/lib/teamsay
UNITS=/etc/systemd/system
DATA=/var/lib/teamsay
# Belongs to root: the server may read the status here but not write it.
STATE=/var/lib/teamsay-update

status() {
    printf '%s\n%s\n' "$1" "${2:-}" > "$STATE/status.new"
    chmod 644 "$STATE/status.new"
    mv "$STATE/status.new" "$STATE/status"
}
give_up() {
    trap - ERR
    echo "$1" >&2
    status failed "$1"
    exit 1
}
# Whether $1 has the signature $2 of the releases. $3: a directory for the key.
signed() {
    { echo "-----BEGIN PUBLIC KEY-----"; fold -w 64 <<< "$KEY"; echo "-----END PUBLIC KEY-----"; } > "$3/key.pem"
    openssl dgst -sha256 -verify "$3/key.pem" -signature "$2" "$1" > /dev/null 2>&1
}
as_teamsay() { (cd / && runuser -u teamsay -- "$@"); }
version_of() { as_teamsay "$1" version | sed -n '1s/^[^0-9]*\([0-9.]*\).*/\1/p'; }

place() {
    install -d -m 755 "$LIB" "$STATE"
    install -m 755 "$1/teamsay-server" "$BIN"
    install -m 755 "$1/update.sh" "$LIB/update.sh"
    install -m 644 "$1/teamsay.service" "$1/teamsay-update.service" "$1/teamsay-update.path" "$UNITS"
    systemctl daemon-reload
}

# Running, and not only between two crashes.
stays_up() {
    systemctl start teamsay || return 1
    sleep 5
    systemctl is-active --quiet teamsay &&
        [ "$(systemctl show -p NRestarts --value teamsay)" = 0 ]
}

main() {
    status running
    # Before anything can fail, or systemd would start this again and again.
    rm -f "$DATA/update-request"
    trap 'give_up "the update stopped at line $LINENO, see: journalctl -u teamsay-update"' ERR

    local file
    case $(uname -m) in
        x86_64 | amd64) file=teamsay-server-linux-x64.tar.gz ;;
        aarch64 | arm64) file=teamsay-server-linux-arm64.tar.gz ;;
        *) give_up "there is no server for $(uname -m)" ;;
    esac
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    chmod 755 "$tmp"
    mkdir "$tmp/new" "$tmp/old"
    if ! curl -fsSL --retry 3 --max-time 600 -o "$tmp/$file" "$FROM/$file" ||
        ! curl -fsSL --retry 3 --max-time 60 -o "$tmp/sums" "$FROM/SHA256SUMS.txt" ||
        ! curl -fsSL --retry 3 --max-time 60 -o "$tmp/sums.sig" "$FROM/SHA256SUMS.txt.sig"; then
        give_up "the new version could not be downloaded"
    fi
    command -v openssl > /dev/null || give_up "install openssl on the server first"
    signed "$tmp/sums" "$tmp/sums.sig" "$tmp" ||
        give_up "the new version is not signed by TeamSay, so it was not installed"
    (cd "$tmp" && grep " $file\$" sums | sha256sum --check --status) ||
        give_up "the download is damaged"
    tar -xzf "$tmp/$file" -C "$tmp/new" --no-same-owner
    chmod 755 "$tmp/new"

    local old new
    old=$(version_of "$BIN")
    new=$(version_of "$tmp/new/teamsay-server") || give_up "the new version does not run here"
    [ -n "$new" ] || give_up "the new version does not run here"
    if [ "$(printf '%s\n' "$old" "$new" | sort -V | tail -n 1)" = "$old" ]; then
        echo "$old is the latest version."
        status ok
        return
    fi

    echo "Updating $old to $new"
    cp -p "$BIN" "$LIB/update.sh" "$UNITS"/teamsay{.service,-update.service,-update.path} "$tmp/old"
    systemctl stop teamsay
    # A newer version may change the database so that the old one cannot read it.
    if ! (umask 077 && as_teamsay "$BIN" backup --data-dir "$DATA" > "$STATE/last.backup"); then
        systemctl start teamsay
        give_up "the data could not be saved first, so nothing was changed"
    fi
    if place "$tmp/new" && stays_up; then
        echo "$new is running."
        status ok
        return
    fi

    echo "$new does not run, going back to $old" >&2
    journalctl -u teamsay -n 20 --no-pager >&2 || true
    systemctl stop teamsay || true
    place "$tmp/old"
    as_teamsay "$BIN" restore --replace --data-dir "$DATA" < "$STATE/last.backup"
    systemctl reset-failed teamsay || true
    systemctl start teamsay
    give_up "version $new did not start, $old is back"
}

if [ "${1:-}" = place ]; then
    place "$2"
    [ -f "$STATE/status" ] || status ok
else
    main
fi
