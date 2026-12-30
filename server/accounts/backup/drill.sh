# Run by ../test.sh inside the backup image: a deletion must survive a restore, and old backups must go.
export BACKUP_DIR=/tmp/drill
mkdir -p "$BACKUP_DIR"
age-keygen -o /tmp/identity 2>/dev/null
BACKUP_AGE_RECIPIENT=$(age-keygen -y /tmp/identity)
export BACKUP_AGE_RECIPIENT
sql() { psql -XAtq -v ON_ERROR_STOP=1 -c "$1"; }
fail() { echo "drill: $1" >&2; exit 1; }

psql -Xq -v ON_ERROR_STOP=1 -f /tmp/schema.sql
person() { sql "insert into account (subject, created_at) values ('$1', now() - interval '1 day'); insert into box_version (revision, subject, position, body) values (substring(sha256('$1') for 16), '$1', 1, 'locked box of $1')"; }
person kept
person deleted
! backup.sh check || fail "a missing backup passed the check"
backup.sh once
backup.sh check || fail "a new backup failed the check"
backup=$(ls "$BACKUP_DIR"/accounts-*.age)
[ "$(ls "$BACKUP_DIR" | wc -l)" = 1 ] || fail "something was left beside the backup"
! grep -aq "locked box" "$backup" || fail "the backup is not encrypted"

sql "delete from account where subject = 'deleted'; insert into deletion (subject_hash) values (sha256('deleted'))"
sql "delete from account where subject = 'kept'"
restore.sh "$backup" /tmp/identity
[ "$(sql "select string_agg(subject, ',') from account")" = kept ] || fail "the restore brought back a deleted person, or lost a kept one"
[ "$(sql "select convert_from(body, 'UTF8') from box_version")" = "locked box of kept" ] || fail "the box did not come back whole"
[ "$(sql "select count(*) from deletion")" = 1 ] || fail "the restore forgot the deletion"

# A restored database can be backed up and restored in turn.
rm "$backup"
backup.sh once
backup=$(ls "$BACKUP_DIR"/accounts-*.age)
restore.sh "$backup" /tmp/identity
[ "$(sql "select string_agg(subject, ',') from account")" = kept ] || fail "the second restore differs"

# A backup that cannot be read changes nothing.
echo damaged >"$BACKUP_DIR/damaged"
! restore.sh "$BACKUP_DIR/damaged" /tmp/identity 2>/dev/null || fail "a damaged backup was restored"
[ "$(sql "select count(*) from account")" = 1 ] || fail "a failed restore changed the data"

# Every backup is gone before its 14 days are over, even when no new one can be made.
touch -d "@$(($(date +%s) - 14 * 86400 + 3600))" "$backup"
PGPORT=1 backup.sh once 2>/dev/null && fail "a backup without a database succeeded"
timeout 2 backup.sh run >/dev/null 2>&1 || true
[ ! -e "$backup" ] || fail "an old backup was kept"
echo "backup and restore drill: ok"
