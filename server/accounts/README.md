# The accounts service

Bridgey works without an account. For people who make one, this service keeps a single encrypted box with their device list
and settings, and introduces a new device to the ones they already have. It cannot open the box and cannot add a device:
the devices decide that themselves. It is separate from the Connect service, which must not learn who anyone is.

Code: `rust/accounts`. It needs Postgres 18 and a sign-in service that issues OpenID Connect access tokens.

## What it keeps

| What | For how long |
| --- | --- |
| The person's ID at the sign-in service, the day of last use, when the box was first made | Until deleted |
| The box, at most 64 KB, and the public keys that may replace it (20 devices and a recovery key) | Until deleted |
| The four boxes before it, and the newest box of each day, oldest dropped first above 1 MB in all | 30 days after each was replaced |
| A box deleted on its own, with its versions and keys; the first one, and the 3 that were in use longest | 7 days, or until the account is deleted |
| A new device's request, the answer to it, and a SHA-256 of the sign-in that asked | 15 minutes |
| "Not me": no new requests until a time | Until deleted. It has no effect after a day |
| Times of the last hour's writes and requests | 1 hour |
| How many emails about an unused account were sent, and the day of the last | Until the account is used again |
| A SHA-256 of a deleted person's ID, and when | 15 days |
| IP addresses, in memory only | About a minute after the last request |
| Backups of all of this except IP addresses, encrypted | Under 14 days |

No email address, name or device name is stored. Requests are not logged. Errors are logged without the values involved.

An account with no call for 24 months gets an email, a second one 30 days later, and is deleted 30 days after that. This
service only asks for the emails. The sign-in service checks its own record of last use, sends them, deletes the account on
the day and then has the box deleted here. An account that never made a box is not known here at all.

## Who may do what

A device that was removed may still be signed in, so a token alone only lets it read the locked box.

| To | It takes |
| --- | --- |
| Write the box; see, answer or decline a request | The signature of a key the box lists |
| Change or drop the recovery key's writer, once there is one | The signature of that key |
| Delete the box | The same as to write it, or a sign-in within 10 minutes |
| Ask for approval; make a first box | A sign-in within the hour |
| Put a deleted box back | The signature of a key that box lists, and a sign-in within 10 minutes if there is another box |

The sign-in service puts the time of the sign-in in each token as `signed_in_at`. Without it none of these sign-ins count. When a
person deletes their account there, everything here goes at once and cannot be put back.

## Limits

| Limit | Value |
| --- | --- |
| Box writes | 60 an hour |
| Requests from a new device | One at a time, 5 an hour |
| Requests for each IPv4 address or IPv6 /64 | `BRIDGEY_ACCOUNTS_REQUESTS_PER_MINUTE`. A refused token counts as six |

## Settings

Set these in the environment of `compose.yml`. Use hex for passwords and tokens (`openssl rand -hex 32`), because the
database password goes into a URL.

| Variable | What |
| --- | --- |
| `POSTGRES_PASSWORD` | The database superuser, used only at the first start |
| `BRIDGEY_ACCOUNTS_DB_PASSWORD` | The service's own database role |
| `BRIDGEY_ACCOUNTS_ISSUER` | The realm's issuer, exactly as its discovery document gives it |
| `BRIDGEY_ACCOUNTS_AUDIENCE` | This service's resource identifier at the sign-in service |
| `BRIDGEY_ACCOUNTS_CLIENTS` | The apps whose tokens are taken, with commas between them |
| `BRIDGEY_ACCOUNTS_JWKS_URL` | Optional. The realm's keys; the issuer followed by `/jwks` by default. Must be https |
| `BRIDGEY_ACCOUNTS_INTERNAL_TOKEN` | What the sign-in service presents here to delete a person. At least 32 characters |
| `BRIDGEY_ACCOUNTS_SIGNIN_URL`, `BRIDGEY_ACCOUNTS_SIGNIN_TOKEN` | The sign-in service's internal API, and this service's own token for it, which allows two calls: whether an ID exists, and the emails about an unused account. With the realm's own internal token the service does not start |
| `BRIDGEY_ACCOUNTS_SIGNIN_REALM` | `bridgey` by default |
| `BRIDGEY_ACCOUNTS_TRUST_PROXY` | `true` in `compose.yml`: read the client's address from `X-Real-IP`, from private addresses only |
| `BRIDGEY_ACCOUNTS_REQUESTS_PER_MINUTE` | 240 by default |
| `BACKUP_AGE_RECIPIENT` | The public key backups are encrypted to |
| `PROXY_NETWORK`, `SIGNIN_NETWORK` | Existing Docker networks shared with the reverse proxy and with the sign-in service |
| `HEALTHCHECK_INTERVAL` | 30s by default. Use 5m on a small test server |
| `BRIDGEY_ACCOUNTS_IMAGE`, `BRIDGEY_ACCOUNTS_BACKUP_IMAGE` | Optional image names |

Outside compose the program also reads `BRIDGEY_ACCOUNTS_DATABASE_URL`, `BRIDGEY_ACCOUNTS_LISTEN` (`0.0.0.0:8080`) and
`BRIDGEY_ACCOUNTS_INTERNAL_LISTEN` (`0.0.0.0:8081`). The database connection is not encrypted, so keep both on one host.

## Running it

1. Make the backup key on another machine with `age-keygen -o backup-identity.txt`, and keep that file off the server. Its public
   key is `BACKUP_AGE_RECIPIENT`. Without the file the backups cannot be opened.
2. `docker compose -f server/accounts/compose.yml up -d --build`. The service migrates its database when it starts.
3. Point the reverse proxy at port 8080 over TLS. Have it **set** `X-Real-IP`, replacing any value the client sent, and turn off
   its access log for this host. Allow request bodies of 96 KB.
4. Let only the sign-in service reach port 8081. Never publish it.

Run one instance: the limit for each address is in memory. `/health/ready` answers 200 when the database answers and the
sign-in keys have been read. `/health` only says that the program runs.

## Backups

The `backup` container makes one encrypted backup a day in the `backups` volume and removes each before it is 14 days old,
even when new ones fail. It turns unhealthy when the newest is over 26 hours old, so watch its health.

A copy kept elsewhere must also be deleted within 14 days of being made. So must disk snapshots: people are told that a
deletion is complete by then. A box deleted on its own is in backups for up to 21 days, because it is kept for 7 first.

### Restoring

1. Stop the service: `docker compose -f server/accounts/compose.yml stop accounts`.
2. Copy the identity file into the backup container's memory, restore, and remove it:

   ```bash
   C="docker compose -f server/accounts/compose.yml"
   $C exec -T backup sh -c 'umask 077; cat >/dev/shm/identity' < backup-identity.txt
   $C exec backup ls /backups
   $C exec backup restore.sh /backups/<file> /dev/shm/identity
   $C exec backup rm /dev/shm/identity
   ```

   It is one transaction: if it fails, the old data is still there.
3. `docker compose -f server/accounts/compose.yml run --rm accounts after-restore`. This deletes again everyone who deleted their
   account after the backup was made. Do not start the service until it says `deleted again`.
4. Start the service. Devices with a newer box write it back when they next connect.

If the old database was lost, a person who deleted only the box, and kept the sign-in account, gets the old box back.

## Tests

`server/accounts/test.sh` starts a throwaway Postgres in Docker, runs the tests and a backup and restore drill, and removes it.
With test names it runs only those, without the drill.
