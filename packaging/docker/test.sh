#!/bin/bash
# Builds the image with the server from dist/ as $1 and tries it.
set -euo pipefail
image=$1
work=$(mktemp -d)
bash "$(dirname "$0")/build.sh" --load -t "$image"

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

echo "== takes an owner token from the environment"
given() {
    docker rm -f teamsay-a > /dev/null
    docker run -d --name teamsay-a -e TEAMSAY_OWNER_TOKEN="$1" "$image" serve --server-name "Given" > /dev/null
    sleep 2
    docker logs teamsay-a 2>&1
}
given 0123456789abcdef0123456789abcdef | tee "$work/log"
grep -q "makes one" "$work/log"
grep -q "Given" "$work/log"
given short > "$work/log"
grep "at least" "$work/log"
echo "== done"
