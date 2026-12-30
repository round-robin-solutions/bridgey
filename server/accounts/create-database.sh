#!/bin/sh
# First start of an empty Postgres: the service's own database and a role that is not a superuser.
set -eu
psql -v ON_ERROR_STOP=1 -v password="$BRIDGEY_ACCOUNTS_DB_PASSWORD" -U postgres <<'SQL'
create role bridgey_accounts login password :'password';
create database bridgey_accounts owner bridgey_accounts;
revoke all on database bridgey_accounts from public;
SQL
