#!/bin/bash
# Builds the image with the server from dist/ as $1 and tries it.
set -euo pipefail
image=$1
here=$(dirname "$0")
work=$(mktemp -d)
mkdir "$work/data"
cp "$here/Dockerfile" "$work"
tar -xzf dist/teamsay-server-linux-x64.tar.gz -C "$work" ./teamsay-server
docker build -q -t "$image" "$work"

clean() { docker rm -f teamsay-a teamsay-b > /dev/null 2>&1 || true; docker volume rm -f teamsay-a teamsay-b > /dev/null; }
trap clean EXIT
clean
run() { docker run -d --read-only --name "$1" -v "$1:/data" "$image" > /dev/null; sleep 2; docker logs "$1"; }
server() { local c=$1; shift; docker exec -i "$c" teamsay-server "$@"; }

echo "== starts, keeps its data, stops at once"
run teamsay-a
server teamsay-a owner-token
print=$(server teamsay-a fingerprint)
server teamsay-a set-name "In a box"
time docker stop -t 9 teamsay-a > /dev/null
test "$(docker inspect -f '{{.State.ExitCode}}' teamsay-a)" = 0
docker start teamsay-a > /dev/null
sleep 2
test "$print" = "$(server teamsay-a fingerprint)"

echo "== moves to another container"
server teamsay-a backup > "$work/teamsay.backup"
docker run --rm -i -v teamsay-b:/data "$image" restore < "$work/teamsay.backup"
run teamsay-b | grep -F "In a box"
test "$print" = "$(server teamsay-b fingerprint)"
if server teamsay-b restore --replace < "$work/teamsay.backup"; then exit 1; fi
echo "== done"
