#!/bin/bash
# Installs or updates the TeamSay server on Linux with systemd:
#
#   curl -fsSL https://teamsay.novo.kg/install.sh | bash
#
# It asks for root rights itself. Options go after "bash -s --":
#   --name "Our team"   server name, otherwise it asks
#   --restore FILE      puts the server from a backup in place, see "teamsay-server backup"
#   --uninstall         removes the server, keeps its data in /var/lib/teamsay
set -euo pipefail

FROM=https://github.com/aloky/teamsay/releases/latest/download
# Every release is signed. The same key as packaging/release.der.
KEY=MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEGYG7cLb0DgSjeds1BhbGnYGp2+xuNOXyFAwczSZmwptw+gn1z9w/5EXgLYASRveXUBfkfht9qLQjpl39mCjhcg==
BIN=/usr/local/bin/teamsay-server
UNIT=/etc/systemd/system/teamsay.service
DATA=/var/lib/teamsay
PORT=7443

say() { printf '\033[1m%s\033[0m\n' "$*"; }
fail() {
    printf '\033[31m%s\033[0m\n' "$*" >&2
    exit 1
}
# Whether $1 has the signature $2 of the releases. $3: a directory for the key.
signed() {
    { echo "-----BEGIN PUBLIC KEY-----"; fold -w 64 <<< "$KEY"; echo "-----END PUBLIC KEY-----"; } > "$3/key.pem"
    openssl dgst -sha256 -verify "$3/key.pem" -signature "$2" "$1" > /dev/null 2>&1
}
server() { (cd / && runuser -u teamsay -- "$BIN" "$@" --data-dir "$DATA"); }

uninstall() {
    systemctl disable --now teamsay teamsay-update.path 2> /dev/null || true
    rm -f "$BIN" "$UNIT" "${UNIT%.service}-update.service" "${UNIT%.service}-update.path"
    rm -rf /usr/local/lib/teamsay /var/lib/teamsay-update
    systemctl daemon-reload
    say "TeamSay is removed. Its data is still in $DATA."
}

open_port() {
    if command -v ufw > /dev/null && [[ $(ufw status) == *"Status: active"* ]]; then
        ufw allow "$PORT/udp" > /dev/null
        echo "Opened UDP port $PORT in ufw."
    elif command -v firewall-cmd > /dev/null && firewall-cmd --state > /dev/null 2>&1; then
        firewall-cmd --quiet --permanent --add-port="$PORT/udp"
        firewall-cmd --quiet --reload
        echo "Opened UDP port $PORT in firewalld."
    fi
}

# Everything is in a function, so that a download cut short runs nothing.
main() {
    local name='' remove='' backup='' args=("$@")
    while [ $# -gt 0 ]; do
        case $1 in
            --name)
                name=${2:?--name needs a server name}
                shift 2
                ;;
            --restore)
                backup=${2:?--restore needs a backup file}
                shift 2
                ;;
            --uninstall)
                remove=1
                shift
                ;;
            *) fail "Unknown option: $1" ;;
        esac
    done

    [ "$(uname -s)" = Linux ] || fail "This script is for Linux. For Windows see https://teamsay.novo.kg/#server"
    [ -z "$backup" ] || [ -r "$backup" ] || fail "Cannot read $backup."
    if [ "$(id -u)" != 0 ]; then
        command -v sudo > /dev/null || fail "Run this command as root."
        echo "Installing needs root rights."
        # The script came through a pipe, so root gets its text, not a file.
        exec sudo bash -c "$(declare -p FROM KEY BIN UNIT DATA PORT)
$(declare -f)
set -euo pipefail
main \"\$@\"" install.sh ${args[@]+"${args[@]}"}
    fi
    [ -d /run/systemd/system ] || fail "This system does not run systemd, which the script needs."
    if [ -n "$remove" ]; then
        uninstall
        return
    fi
    local FILE
    case $(uname -m) in
        x86_64 | amd64) FILE=teamsay-server-linux-x64.tar.gz ;;
        # Also a 32-bit system with a 64-bit kernel: the server needs nothing else.
        aarch64 | arm64) FILE=teamsay-server-linux-arm64.tar.gz ;;
        *) fail "There is no server for $(uname -m), only for 64-bit x86 and 64-bit ARM." ;;
    esac
    local tool
    for tool in curl openssl tar sha256sum runuser useradd awk; do
        command -v "$tool" > /dev/null || fail "Install $tool first."
    done

    local fresh=1
    [ -f "$DATA/teamsay.db" ] && fresh=''
    if [ -n "$fresh" ] && [ -z "$name$backup" ] && { : < /dev/tty; } 2> /dev/null; then
        read -r -p "Server name [TeamSay]: " name < /dev/tty || true
        name=${name:-TeamSay}
    fi

    say "Downloading the server"
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    curl -fsSL --retry 3 -o "$tmp/$FILE" "$FROM/$FILE"
    curl -fsSL --retry 3 -o "$tmp/sums" "$FROM/SHA256SUMS.txt"
    curl -fsSL --retry 3 -o "$tmp/sums.sig" "$FROM/SHA256SUMS.txt.sig"
    signed "$tmp/sums" "$tmp/sums.sig" "$tmp" ||
        fail "The download is not signed by TeamSay, so nothing was installed."
    (cd "$tmp" && grep " $FILE\$" sums | sha256sum --check --status) ||
        fail "The download is damaged: its checksum does not match. Try again."
    mkdir "$tmp/files"
    tar -xzf "$tmp/$FILE" -C "$tmp/files" --no-same-owner

    say "Installing"
    id teamsay > /dev/null 2>&1 ||
        useradd --system --user-group --home-dir "$DATA" --shell /usr/sbin/nologin teamsay
    install -d -m 700 -o teamsay -g teamsay "$DATA"
    # The script that the button in the app runs later knows where everything belongs.
    bash "$tmp/files/update.sh" place "$tmp/files"
    if [ -n "$backup" ]; then
        systemctl stop teamsay 2> /dev/null || true
        server restore --replace < "$backup" || {
            systemctl start teamsay 2> /dev/null || true
            fail "The backup was not restored."
        }
    fi
    [ -z "$name" ] || server set-name "$name" > /dev/null
    open_port
    systemctl daemon-reload
    systemctl enable --quiet teamsay
    systemctl enable --quiet --now teamsay-update.path
    systemctl restart teamsay

    # It writes the database first and may still find the port taken.
    sleep 2
    if ! systemctl is-active --quiet teamsay; then
        journalctl -u teamsay -n 15 --no-pager >&2 || true
        fail "The server did not start, see the log above."
    fi

    local ip
    ip=$(ip -4 route get 1.1.1.1 2> /dev/null | sed -n 's/.* src \([0-9.]*\).*/\1/p') || true
    echo
    say "TeamSay $("$BIN" version | sed -n '1s/^[^0-9]*\([0-9.]*\).*/\1/p') is running and starts with the system."
    echo
    echo "  Address for the app:  ${ip:-the IP address of this server}"
    case $ip in
        10.* | 192.168.* | 172.1[6-9].* | 172.2[0-9].* | 172.3[01].* | 100.6[4-9].*)
            echo "                        (inside your network; from outside use the public address"
            echo "                        and forward UDP port $PORT to this computer)"
            ;;
    esac
    if [ -n "$ip" ]; then
        local print
        print=$(server fingerprint | tail -n 1 | tr -d ':' | tr 'A-F' 'a-f')
        echo "  Invite link:          https://teamsay.novo.kg/join#$ip:$PORT/$print"
    fi
    if ! server staff | awk -F "\t" '$2 == "(owner)" || $2 == "owner" { found = 1 } END { exit !found }'; then
        echo "  Owner token:          $(server owner-token | tail -n 1)"
        echo
        echo "Connect with the app, open the menu (three dots), choose \"Become owner\" and enter"
        echo "the token. It works once, within an hour. For a new one:"
        echo "  sudo -u teamsay teamsay-server owner-token --data-dir $DATA"
    fi
    echo
    echo "If nobody can connect, allow UDP port $PORT in the control panel of your hosting."
    echo "The owner updates the server in the app, or run the same command again."
    echo "Log: journalctl -u teamsay"
}

main "$@"
