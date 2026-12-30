#!/bin/sh
# Daily encrypted backup of the accounts database, kept under 14 days so that a deletion is complete by then.
#
#   backup.sh run     a backup when the newest is a day old; removes old ones every hour (the container's command)
#   backup.sh once    one backup now
#   backup.sh check   exit 0 when the newest backup is less than 26 hours old
#
# Encrypted to BACKUP_AGE_RECIPIENT, a public key: this machine cannot open its own backups.
set -eu
dir=${BACKUP_DIR:-/backups}
# 14 days less two hours: the removal runs once an hour, and must be done before the 14 days are over.
keep_minutes=$((14 * 24 * 60 - 120))

newer_than() { [ -n "$(find "$dir" -name 'accounts-*.dump.age' -mmin "-$1" | head -n 1)" ]; }

prune() {
  find "$dir" -name 'accounts-*.dump.age' -mmin "+$keep_minutes" -delete
  find "$dir" -name '*.part' -mmin +60 -delete
}

once() {
  umask 077
  name=$dir/accounts-$(date -u +%Y%m%dT%H%M%SZ).dump
  # Into a file first: in a pipe, a failed pg_dump would leave a short backup that looks whole.
  if pg_dump --format=custom --no-owner --no-privileges --file="$name.part" &&
    age --encrypt --recipient "$BACKUP_AGE_RECIPIENT" --output "$name.age.part" "$name.part"; then
    rm -f "$name.part"
    mv "$name.age.part" "$name.age"
    echo "backup made"
  else
    rm -f "$name.part" "$name.age.part"
    echo "backup failed" >&2
    return 1
  fi
}

case ${1:-} in
  once) once; prune ;;
  check) newer_than 1560 ;;
  run)
    while :; do
      prune
      newer_than 1435 || once || true
      sleep 3600 &
      wait $!
    done
    ;;
  *) echo "usage: backup.sh run | once | check" >&2; exit 2 ;;
esac
