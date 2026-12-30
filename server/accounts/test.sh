#!/bin/sh
# Runs the accounts service's tests and a backup and restore drill against a throwaway Postgres, removed afterwards.
#   test.sh [test name ...]   only those tests, and no drill
set -eu
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../scripts/rr/rust-env.sh"
name=bridgey-accounts-test-$$
work=$(mktemp -d)
trap 'docker rm -f "$name" >/dev/null 2>&1 || true; docker image rm "$name" >/dev/null 2>&1 || true; rm -rf "$work"' EXIT INT TERM

docker build -q -t "$name" "$here/backup" >/dev/null &
building=$!
CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-2} "$CARGO_BIN" test --locked --no-run --manifest-path "$here/../../rust/Cargo.toml" -p bridgey-accounts
wait "$building"

# The backup image is the server image plus age, so it serves as the database too.
docker run -d --init --name "$name" --user root --tmpfs /var/lib/postgresql -p 127.0.0.1::5432 \
  -e POSTGRES_PASSWORD=test -e BRIDGEY_ACCOUNTS_DB_PASSWORD=test \
  -v "$here/create-database.sh:/docker-entrypoint-initdb.d/create-database.sh:ro" \
  "$name" docker-entrypoint.sh postgres -c fsync=off -c max_connections=200 \
  -c log_error_verbosity=terse -c log_min_error_statement=panic -c log_statement=none -c log_connections=off >/dev/null
tries=0
until docker exec "$name" pg_isready -q -h 127.0.0.1 -U postgres; do
  tries=$((tries + 1))
  [ "$tries" -lt 60 ] || { docker logs "$name" >&2; exit 1; }
  sleep 0.5
done
docker exec -i -u postgres "$name" sh -c 'cat >/tmp/schema.sql' <<SQL
$(cat "$here"/../../rust/accounts/migrations/*.sql)
SQL
port=$(docker port "$name" 5432/tcp | head -n 1 | sed 's/.*://')

status=0
BRIDGEY_ACCOUNTS_TEST_DATABASE_URL="postgres://postgres:test@127.0.0.1:$port/postgres" \
  "$CARGO_BIN" test --locked --manifest-path "$here/../../rust/Cargo.toml" -p bridgey-accounts -- "$@" >"$work/rules" 2>&1 &
rules=$!
: >"$work/drill"
[ $# -gt 0 ] || docker exec -i -u postgres -e PGHOST=127.0.0.1 -e PGUSER=bridgey_accounts -e PGPASSWORD=test -e PGDATABASE=bridgey_accounts "$name" sh -eu \
  <"$here/backup/drill.sh" >"$work/drill" 2>&1 || status=1
wait "$rules" || status=1
cat "$work/rules" "$work/drill"
exit "$status"
