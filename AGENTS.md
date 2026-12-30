# AGENTS.md

Rules for coding agents working in this repository. [CONTRIBUTING.md](CONTRIBUTING.md) has the setup, the build and test
commands for each platform, and how to send a change. [docs/README.md](docs/README.md) lists the design docs.

## Changes

- Branch from `rr/main` and open pull requests against it. One change at a time.
- Add a regression test for every bug you fix. Run the tests for the parts you touched.
- Never commit a key, token, keystore or real personal data. Test fixtures are synthetic.
- Paths in `docs/` are cited from code and frozen protocol files. Before you rename or remove a doc or a heading, run
  `git grep` for it.

## Protocol

- Protocol v1 is frozen. A new message or field needs a new feature key, and old peers must keep working. See
  [docs/protocol-v1.md](docs/protocol-v1.md).
- `protocol/messages.json` is the source for the tables in `docs/protocol-contract.md`. Do not edit those tables by hand:
  run `python3 protocol/tools/contract.py --write`.
- After any protocol change, run `python3 protocol/tools/contract.py --check` and
  `python3 protocol/tools/v1_freeze.py --check`.

## Stored data

- A change to anything written to disk needs a migration, a fixture of the old format and a test. See
  [docs/upgrade-policy.md](docs/upgrade-policy.md).

## Text people read

- British spelling, plain and short. No em dashes.
- Every string goes in the string tables, in English and Russian. Tests fail on text written directly in a view.
- Every control needs a name and a state for screen readers. See
  [docs/accessibility-l10n-review-1.0.md](docs/accessibility-l10n-review-1.0.md).

## Logs

- Never log clipboard text, messages, codes, phone numbers or keys. Notification text and file names are logged only when
  the person turns that on under Settings > Privacy > Logging.

## Containers and health checks

- Every container reaps its children: set `init: true` on every long-running compose service, so a service that starts
  child processes does not leave zombies behind.
- Health check intervals come from the environment: `interval: ${HEALTHCHECK_INTERVAL:-30s}`, with a `start_period` and
  `start_interval: 5s` so the first readiness check is quick. Set `HEALTHCHECK_INTERVAL=5m` on small test servers, where
  frequent probes take a noticeable share of the CPU.
