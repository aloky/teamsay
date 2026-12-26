#!/bin/bash
# Runs site/install.sh on this computer with the archive from dist/, then removes the server.
# Meant for the build machine: it needs systemd and sudo without a password.
set -euo pipefail
shellcheck site/install.sh packaging/install-test.sh
from=$(mktemp -d)
cp dist/teamsay-server-linux-*.tar.gz "$from"
(cd "$from" && sha256sum -- * > SHA256SUMS.txt)
export TEAMSAY_FROM="file://$from"
staff() { sudo -u teamsay teamsay-server staff --data-dir /var/lib/teamsay; }
is_up() {
    local _
    for _ in 1 2 3 4 5; do
        if systemctl is-active teamsay && [[ $(ss -Hlun 'sport = 7443') == *7443* ]]; then return; fi
        sleep 1
    done
    return 1
}

echo "== first installation, through a pipe and without root"
bash -s -- --name 'Test "server"' < site/install.sh | tee out.txt
is_up
grep -Eq 'Invite link: +https://teamsay.novo.kg/join#[0-9.]+:7443/[0-9a-f]{64}$' out.txt
grep -Eq 'Owner token: +[0-9A-Za-z]{32}$' out.txt
sudo journalctl -u teamsay --no-pager | grep -F 'Test "server"'

echo "== update keeps the data"
before=$(sudo sha256sum /var/lib/teamsay/server-key.der)
sudo -u teamsay sqlite3 /var/lib/teamsay/teamsay.db "INSERT INTO users
    (public_key, display_name, created_at, last_seen_at, is_owner) VALUES (randomblob(32), 'Boss', 0, 0, 1)"
bash < site/install.sh | tee out.txt
is_up
# It has an owner now, so nobody needs a token.
if grep -q 'Owner token' out.txt; then exit 1; fi
test "$before" = "$(sudo sha256sum /var/lib/teamsay/server-key.der)"
staff

echo "== a backup brings the server back"
sudo -u teamsay teamsay-server backup --data-dir /var/lib/teamsay | cat > server.backup
sudo -u teamsay teamsay-server set-name "Renamed" --data-dir /var/lib/teamsay
sudo systemctl stop teamsay
sudo rm /var/lib/teamsay/server-key.der
bash -s -- --restore server.backup < site/install.sh
is_up
test "$before" = "$(sudo sha256sum /var/lib/teamsay/server-key.der)"
staff | grep Boss
sudo journalctl -u teamsay -n 8 --no-pager | grep -F 'Test "server"'
echo broken > server.backup
if bash -s -- --restore server.backup < site/install.sh; then exit 1; fi
is_up
rm server.backup

echo "== a damaged download is refused"
for file in "$from"/*.tar.gz; do echo broken >> "$file"; done
if bash < site/install.sh; then exit 1; fi
is_up

echo "== removal"
bash -s -- --uninstall < site/install.sh
if systemctl is-active teamsay; then exit 1; fi
sudo test -f /var/lib/teamsay/teamsay.db
rm out.txt
