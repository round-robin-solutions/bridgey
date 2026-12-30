#!/bin/sh
# Restores a backup into the accounts database, replacing what is there. Stop the service first, and run
# `bridgey-accounts after-restore` before starting it again: README.md, "Restoring".
#
#   restore.sh <backup file> <age identity file>
set -eu
[ $# -eq 2 ] || { echo "usage: restore.sh <backup file> <age identity file>" >&2; exit 2; }
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
umask 077
age --decrypt --identity "$2" --output "$work/accounts.dump" "$1"
pg_restore --list "$work/accounts.dump" >/dev/null

# People deleted since the backup are listed in the database being replaced. Keep the list if it can be read.
: >"$work/deletions"
if [ "$(psql -XAtc "select to_regclass('public.deletion') is not null")" = t ]; then
  psql -Xq -v ON_ERROR_STOP=1 -c "\\copy deletion to '$work/deletions'"
fi

# One transaction: a restore that fails leaves the old data in place.
{
  echo 'begin;'
  echo 'drop schema public cascade; create schema public authorization pg_database_owner;'
  pg_restore --no-owner --no-privileges --file=- "$work/accounts.dump"
  echo 'create temporary table kept (like public.deletion);'
  echo "\\copy kept from '$work/deletions'"
  echo 'insert into public.deletion select * from kept on conflict (subject_hash)'
  echo '  do update set deleted_at = greatest(public.deletion.deleted_at, excluded.deleted_at);'
  echo 'delete from public.account a using public.deletion d'
  echo "  where d.subject_hash = sha256(convert_to(a.subject, 'UTF8')) and a.created_at <= d.deleted_at;"
  echo 'commit;'
} >"$work/restore.sql"
psql -Xq -v ON_ERROR_STOP=1 -o /dev/null -f "$work/restore.sql"
echo "restored; now run: bridgey-accounts after-restore"
