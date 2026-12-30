# Security testing

Bridgey is a pair of native LAN applications, not an HTTP service. Traditional
web DAST scanners such as OWASP ZAP would only report that there is no web
endpoint and would not exercise the encrypted Bridgey protocol.

The project therefore uses layered checks:

- Android Lint, Kotlin/JVM unit tests, Swift tests, compiler warnings as errors,
  script syntax checks, and metadata validation on pull requests and pushes to `rr/main`;

- negative tests for untrusted discovery fields, settings policy, manifest
  permissions, and protocol boundary behavior;
- shared deterministic Android/macOS cryptographic vectors covering P-256 ECDH,
  HKDF session keys, verification codes, confirmation proofs, and AES-GCM
  authentication. Both native implementations must match the same fixture;
- bounded-frame and malformed-message tests, deterministic reconnect-backoff
  tests, and interrupted-transfer recovery tests on both clients;
- diagnostics tests that ensure exported reports contain aggregate state but
  exclude file names and protocol identifiers.

CodeQL, GitHub Dependency Review and Dependabot do not run in this repository. The
workflow and settings for them came from upstream (`.github/workflows/security.yml`,
`.github/dependabot.yml`); the workflow is turned off here, and Dependabot has never
opened a pull request here.

## 0.6 review

This is upstream's review of 0.6, when CodeQL ran on each change.

- CodeQL SARIF is checked after upload on every analyzed branch/PR: High/Critical
  security findings or error-level quality results fail the job. A successful
  scan alone is no longer enough. Missing/failed reports fail closed. The gate
  has its own unit tests and does not suppress results or disable queries.

- Resolved CodeQL `java/android/implicit-pendingintents`: the immutable call
  confirmation PendingIntent now targets a private, explicit Bridgey activity.
  Only the local tap launches ACTION_DIAL; the fallback does not place a call.
- Added manifest regression coverage for the private confirmation activity and
  permission-protected Quick Settings service. No new Android uses-permission.
- Added URL scheme/credential/length validation tests on both platforms,
  per-session encrypted request-sequence replay tests, and Swift tests for the
  media command allowlist, integer bounds and malformed/oversized artwork.
- Mac automation is opt-in, restricted to locally selected Music/Spotify,
  serialized off the UI thread and time/output bounded. No Accessibility,
  remote shell, browser scripting, artwork URL fetch or media-library scanning.
- Dependency PRs #12, #13 and #14 were reviewed with green Build, CodeQL and
  Dependency Review checks: setup-java v6 and matching AGP 9.4.0 plugins.

Green CodeQL is not a full protocol audit. In particular, application-layer
encryption is not the proposed TLS transport, and not all legacy envelope
headers/acknowledgements were authenticated in 0.6. Protocol 2 has since added an
authenticated envelope with a replay window ([protocol.md](protocol.md#pairing-flow)).
There has been no independent security audit. Results on devices are in
[compatibility.md](compatibility.md).

## 1.0 review

[security-review-1.0.md](security-review-1.0.md) lists each finding with the test that guards it. New kinds of tests: the control
service's Cloudflare budget and revocation against a fake clock and a local stand-in for Cloudflare's API; partial
files swapped for links and hard links (Rust and Swift); injected events marked so they never press Allow; speed test,
grant and reset limits on Android and the Mac; Windows file opening rules in the C# tests; and the codes worker's
bounded body read in `node --test`.

Future device-level dynamic coverage should extend the interoperability harness
to run both UI applications, mutate authenticated protocol frames, and interrupt
live file streams. It should run in isolated Android emulator and macOS runner
instances with generated identities and no production trust data.
