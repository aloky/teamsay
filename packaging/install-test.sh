#!/bin/bash
# Runs site/install.sh on this computer with the archive from dist/, then removes the server.
# Meant for the build machine: it needs systemd and sudo without a password.
set -euo pipefail
shellcheck site/install.sh packaging/install-test.sh packaging/update.sh
from=$(mktemp -d)
# Both scripts trust the key that the app trusts.
for script in site/install.sh packaging/update.sh; do
    grep -qxF "KEY=$(base64 -w 0 packaging/release.der)" "$script"
done
# For the test they take files from here, signed with a key of its own.
keys=$(mktemp -d)
openssl ecparam -name prime256v1 -genkey -noout -out "$keys/key"
key=$(openssl pkey -in "$keys/key" -pubout -outform DER | base64 -w 0)
# Prints the script $1 that loads from the directory $2.
for_test() { sed -e "s|^FROM=.*|FROM=file://$2|" -e "s|^KEY=.*|KEY=$key|" "$1"; }
sign() { openssl dgst -sha256 -sign "$keys/key" "$1/SHA256SUMS.txt"; }
for file in dist/teamsay-server-linux-*.tar.gz; do
    files=$(mktemp -d)
    tar -xzf "$file" -C "$files"
    for_test packaging/update.sh /opt/teamsay-test > "$files/update.sh"
    tar -czf "$from/$(basename "$file")" -C "$files" .
done
(cd "$from" && sha256sum -- *.tar.gz > SHA256SUMS.txt)
sign "$from" > "$from/SHA256SUMS.txt.sig"
installer=$(mktemp)
for_test site/install.sh "$from" > "$installer"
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
bash -s -- --name 'Test "server"' < "$installer" | tee out.txt
is_up
grep -Eq 'Invite link: +https://teamsay.novo.kg/join#[0-9.]+:7443/[0-9a-f]{64}$' out.txt
grep -Eq 'Owner token: +[0-9A-Za-z]{32}$' out.txt
sudo journalctl -u teamsay --no-pager | grep -F 'Test "server"'

echo "== update keeps the data"
before=$(sudo sha256sum /var/lib/teamsay/server-key.der)
sudo -u teamsay sqlite3 /var/lib/teamsay/teamsay.db "INSERT INTO users
    (public_key, display_name, created_at, last_seen_at, is_owner) VALUES (randomblob(32), 'Boss', 0, 0, 1)"
bash < "$installer" | tee out.txt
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
bash -s -- --restore server.backup < "$installer"
is_up
test "$before" = "$(sudo sha256sum /var/lib/teamsay/server-key.der)"
staff | grep Boss
sudo journalctl -u teamsay -n 8 --no-pager | grep -F 'Test "server"'
echo broken > server.backup
if bash -s -- --restore server.backup < "$installer"; then exit 1; fi
is_up
rm server.backup

echo "== the owner's button updates the server"
releases=/opt/teamsay-test
sudo mkdir -m 755 "$releases"
sudo cp /usr/local/bin/teamsay-server "$releases/real"
archive=$(basename "$from"/*.tar.gz)
# A release that calls itself $1 and does $2 before it serves.
publish() {
    local files
    files=$(mktemp -d)
    tar -xzf "$from/$archive" -C "$files"
    cat > "$files/teamsay-server" << END
#!/bin/bash
case \$1 in
    version) echo "teamsay-server $1 (test)"; exit ;;
    serve) $2 ;;
esac
exec $releases/real "\$@"
END
    sudo tar -czf "$releases/$archive" -C "$files" .
    (cd "$releases" && sha256sum "$archive") | sudo tee "$releases/SHA256SUMS.txt" > /dev/null
    sign "$releases" | sudo tee "$releases/SHA256SUMS.txt.sig" > /dev/null
}
press() {
    sudo -u teamsay touch /var/lib/teamsay/update-request
    local _
    for _ in {1..40}; do
        sleep 1
        if [ ! -e /var/lib/teamsay/update-request ] && ! grep -q running /var/lib/teamsay-update/status; then
            cat /var/lib/teamsay-update/status
            return
        fi
    done
    sudo journalctl -u teamsay-update --no-pager
    return 1
}
version() { teamsay-server version | cut -d ' ' -f 2; }
people=$(staff)
publish 98.0.0 :
press | grep -x ok
test "$(version)" = 98.0.0
is_up
test "$people" = "$(staff)"

echo "== a version that does not start is taken back"
publish 99.0.0 'echo garbage > /var/lib/teamsay/teamsay.db; exit 1'
press | grep "99.0.0 did not start, 98.0.0 is back"
test "$(version)" = 98.0.0
is_up
test "$people" = "$(staff)"

echo "== nothing older and nothing damaged is installed"
publish 97.0.0 :
press | grep -x ok
test "$(version)" = 98.0.0
publish 99.0.0 :
echo broken | sudo tee -a "$releases/$archive" > /dev/null
press | grep damaged
(cd "$releases" && sha256sum "$archive") | sudo tee "$releases/SHA256SUMS.txt" > /dev/null
press | grep "not signed"
test "$(version)" = 98.0.0
is_up
sudo journalctl -u teamsay-update --no-pager | tail -n 40
sudo rm -r "$releases"

echo "== a damaged download is refused"
for file in "$from"/*.tar.gz; do echo broken >> "$file"; done
if bash < "$installer"; then exit 1; fi
is_up
(cd "$from" && sha256sum -- *.tar.gz > SHA256SUMS.txt)
if bash < "$installer" 2> err.txt; then exit 1; fi
grep "not signed" err.txt
rm err.txt
is_up

echo "== removal"
bash -s -- --uninstall < "$installer"
if systemctl is-active teamsay; then exit 1; fi
if systemctl is-active teamsay-update.path; then exit 1; fi
sudo test -f /var/lib/teamsay/teamsay.db
rm out.txt
