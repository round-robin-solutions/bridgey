# 1.0 acceptance: upgrades and long runs

Three tests on top of the stress harness ([testing-stress.md](testing-stress.md)): an upgrade in place
from an older release, the two apps talking across versions, and a soak of several hours of mixed traffic. Each runs
against test builds with their own app IDs and data folders (the Android `stress` build type, a throwaway Mac test
instance), never against an installed Bridgey.

## The tests

### Upgrade acceptance (Android and Mac)

`stress accept` (`rust/client/examples/stress/accept.rs`) drives one app through its control program. On a fresh
install of the older build it:

1. pairs (the older build must ask: a fresh install), turns Clipboard on, sends two texts each way (each read back on
   the other side) and a file each way, so the activity stream and the Mac's transfer history have items;
2. sets per-device grants away from their defaults (`grants`): on Android, Share screen with Macs on for the peer,
   phone control Allow without asking, Unattended access off; on the Mac, this Mac's screen Allow without asking,
   Remote control on for the phone, Unattended access off;
3. sets settings away from their defaults (`settings`) and restarts the app so it reads them: device name, Keep Wi-Fi
   awake, hidden files in folders, the clipboard eager limit, Reduce motion, activity previews off and the Nightly
   channel on Android; device name, Reduce motion, previews off, ring off, hidden files, menu bar drop to the tray and
   the Nightly channel on the Mac;
4. leaves a kept partial: a 192 MiB file to the app, cut at about 40 % (the app keeps the part and its resume record);
5. takes a snapshot (`snapshot before.json`), starts a second 192 MiB file and upgrades the app in place once more than
   80 MiB of it moved (`upgrade`): `adb install -r` on Android, which ends the old process mid-file as an update does;
   on the Mac the app quits (TERM), its bundle is replaced and it opens again.

Then, on the newer build, it checks: a snapshot straight away (`after.json`); the peer reconnects with no pairing
prompt and the same device ID; the app shows both partials; the kept partial resumes from its verified bytes (no
further back than a clean cut allows, 40 MiB) and the file the upgrade cut resumes from the app's last checkpoint (at
most 104 MiB back); both arrive whole (SHA-256 on the app); texts and files still move both ways
(`after-traffic.json`). A kept file whose link goes down before it ends (the session client refuses it with no
session, `not_connected`, or the session ends under it, `interrupted`) is sent again once the app is back, as the Mac
sends an interrupted file again when the phone returns: three attempts at most, each lost link listed in the round's
`links_lost`.

`scripts/rr/acceptance.py compare` then compares the snapshots. It fails when the version did not go up, the process
did not restart, any setting was removed or changed (the reconnect address book and the What's new markers, which
must move to the new version, aside), trusted devices, per-device switches, grants or Unattended access changed, the
Mac's identity key or trust file changed, any history item from before is gone, the kept partial's resume record was
lost, or a resume record is left once both files finished.

### Cross-version (the two apps)

`scripts/rr/accept-cross.py` pairs an older build of one app with the newer build of the other, both ways round:
older Android with the newer Mac, then the newer Android with the older Mac. The Mac instance dials the phone through
the emulator's port redirect, as a tap in the nearby list would. In each case texts go both ways (read back on the
receiving app) and files of 3 MiB and 40 MiB go both ways (SHA-256 at the receiving app). Then the older side is
upgraded in place: the two must reconnect without pairing again, the phone must still trust exactly the one Mac, and
texts and files must move again.

### Soak

`stress soak` (`rust/client/examples/stress/soak.rs`) runs for `--minutes`:

- a clipboard thread sends a text every 3 to 8 seconds, alternating direction; every one must be delivered (the app's
  ack, or the text arriving here), and every fifth one sent to the app is read back from it;
- the main loop picks a stress scenario at random every 15 to 60 seconds: whole files to and from the app (4 KiB to
  `--max-file`, mostly small and medium), batches of 8 to 32 small files, cancels from either end in either direction,
  connection cuts and silent stalls with resume, bursts of three reconnects, and idle periods of 3 to 6 minutes;
- a 10-minute quiet period every hour (the first one early enough that a short run has one), with no traffic at all
  but heartbeats;
- a sampler asks the app for its process figures every `--sample-every` seconds (`proc`): resident memory, threads,
  open files and CPU time on both, and the physical footprint on the Mac; Java heap (after a garbage collection every
  fifth sample), native heap and wake locks and alarm wakeups the system holds for the app on Android; idle wakeups on
  the Mac. The driver's own memory, threads and files are sampled too.

No app restarts in a soak: they would reset the figures it watches (the upgrade test covers them). Every scenario keeps
its own checks, so a soak fails exactly as a stress run would.

## Running them

Builds first: the stress APK (`cd android && ./gradlew :app:assembleStress`) and the debug Mac app
(`cd macos && ./build-app.sh`), for both the older and the newer revision. The older build needs this revision's test
hooks: copy `android/app/src/stress` over the older tree, and on the Mac apply
`scripts/rr/testdata/acceptance/mac-test-pasteboard.patch` to releases from before it (1.0 Beta 12 and older).
`scripts/rr/acceptance-ci.sh` does all of this from a release tag.

```sh
# Upgrade acceptance, against an emulator and on a Mac
scripts/rr/stress-android.sh --driver accept --apk old/app-stress.apk --new-apk new/app-stress.apk --out /tmp/accept-android
STRESS_MAC_BID=in.roundrobin.bridgey.test.accept STRESS_MAC_PORT=42498 STRESS_MAC_SERVICE=_bridgeyac._tcp \
  scripts/rr/stress-mac.sh --driver accept --app old/Bridgey.app --new-app new/Bridgey.app --out /tmp/accept-mac --proxy-port 42493

# Cross-version, on a Mac that runs the emulator
python3 scripts/rr/accept-cross.py --mac-old old/Bridgey.app --mac-new new/Bridgey.app --apk-old old/app-stress.apk \
  --apk-new new/app-stress.apk --peer rust/target/release/examples/stress --out /tmp/cross

# Soak (6 hours here); a second Mac instance of its own, so another run can share the Mac
scripts/rr/stress-android.sh --driver soak --apk new/app-stress.apk --out /tmp/soak-android --minutes 360 --max-file 64M
STRESS_MAC_BID=in.roundrobin.bridgey.test.soak STRESS_MAC_PORT=42495 STRESS_MAC_SERVICE=_bridgeysk._tcp \
  scripts/rr/stress-mac.sh --driver soak --app new/Bridgey.app --out /tmp/soak-mac --proxy-port 42492 --minutes 360 --max-file 256M

# Everything a CI job runs, from the newest release tag before this revision
scripts/rr/acceptance-ci.sh android --out /tmp/acceptance --soak-minutes 20
```

Without a device, the harness checks itself against the session client's stand-in, which knows the soak and
acceptance verbs too:

```sh
target/debug/examples/stress serve 42600 42601 /tmp/standin &
target/debug/examples/stress accept --app "target/debug/examples/stress app-control 42601" --target 127.0.0.1:42600 --work /tmp/peer --mid 96M
target/debug/examples/stress soak --app "target/debug/examples/stress app-control 42601" --target 127.0.0.1:42600 --work /tmp/peer --minutes 5 --max-file 32M
```

Each run writes `accept.json` or `soak.json` (every step or operation with its failures and figures), `events.jsonl`,
the app's log, and for an acceptance run the three snapshots and `compare.json`, for a soak `samples.jsonl`,
`soak-summary.json` and the graphs. Snapshots hold no secrets: preference values that could be credentials, and the
Mac's identity key, appear as SHA-256 only.

The Mac instance's clipboard is a pasteboard of its own (`AppPasteboard`, debug test instances only). Before this,
a test instance wrote received texts to the Mac's clipboard, where the real Bridgey's automatic clipboard would have
sent them on to the person's devices.

## Soak thresholds

Windows leave out the first 20 minutes (or the first 15 % of a shorter run). "First" and "last" windows are an hour
each on runs of three hours or more, a third of the rest on shorter ones. Slopes are judged on runs of two hours or
more; a shorter run is mostly warm-up (buffers and caches filling with the first large files), so it is judged on how
much the last window grew over the first.

| Check | Pass when |
| --- | --- |
| The soak report | every operation passed its scenario's checks; every transfer ended done, cancelled or interrupted; no clipboard text lost while the link was up; no event dropped |
| No crash | one app process ID for the whole run; no Bridgey line in Android's crash buffer |
| Memory | least-squares slope at most 8 MiB an hour, and the last window's median at most 48 MiB above the first's: resident size on Android, the physical footprint on the Mac (Activity Monitor's Memory; resident size there also counts shared code and pages malloc keeps after a free, so it is charted, not judged) |
| Java heap after GC (Android) | slope at most 2 MiB an hour, last window at most 12 MiB above the first |
| Open files | last window's median at most 8 above the first's; never more than 48 above it |
| Threads | last window's median at most 8 above the first's, on runs of 2 hours or more (on shorter runs the dispatcher's on-demand threads follow the load); never more than 96 above it on any run (batches raise it for a moment by design: Kotlin's IO dispatcher alone may grow to 64 threads) |
| Driver memory (session client) | slope at most 16 MiB an hour, last window at most 48 MiB above the first |
| CPU while idle | at most 2 % of one core across the quiet periods on Android, 3 % on the Mac (the test instance's control timer, five status files a second, takes about 1.6 % by itself), 4 % on the Mac on a GitHub-hosted runner (`--hosted`, set from `RR_CI_HOSTED=1`: hosted Macs differ in speed by up to 40 % from night to night). The summary lists each quiet window's figure, so a steady rise shows apart from one burst |
| Wakeups | Android: at most 12 alarm wakeups an hour for the app; Mac: at most 20 idle wakeups a second while quiet |
| Notifications (Android) | at most 20 shown at once (Android refuses an app's notifications past 50, which would hide pairing, call and control prompts) |
| Notification updates shed (Android) | none: no "Package enqueue rate is ... Shedding" line for the app in the device log. Android drops an app's notification updates while it posts more than 5 a second; it logs at most one such line every 5 seconds, so the count is a floor. `stress-android.sh` keeps NotificationService's errors in `app.log` and passes it to the judge (`--device-log`) |
| Throughput | per direction, the last window's median speed for files of 16 MiB or more at least half the first's (smaller files measure per-file round trips more than the link) |

## Results, 27 November 2026

From 1.0 Beta 11 to a build of 27 November, on an Android 16 emulator (arm64) and throwaway Mac test instances, all on
one M4 Mac.

| Test | Android | Mac |
| --- | --- | --- |
| Upgrade in place | Passed: reconnected without pairing again; 52 of 52 settings, all grants and history kept; both cut files resumed | Passed: the same, 25 of 25 settings |
| Soak, 380 minutes | 315 operations, none failed, no crash | 339 operations, none failed, no crash |
| Memory, last hour against first | 124.6 MiB against 149.9 resident | 74 MiB against 70 footprint |
| CPU while idle | 0.08 % of one core | 2.2 %, of which about 1.6 % is the test instance's own timer |

Cross-version: Beta 11 Android with the newer Mac, and the newer Android with the Beta 11 Mac, both passed: texts and files
both ways, before and after the older side was upgraded. The Beta 11 session client and the newer one passed the quick
stress set against each other, 11 of 11 both ways.

The soak found one bug in the apps. Android refuses an app's notifications past 50, and Bridgey posted one for every
received file, so a batch of 50 files blocked pairing codes and call prompts too. At most 8 stay up now. It also found
that a Mac test instance wrote received texts to the person's clipboard; test instances have a pasteboard of their own.

## When a run loses its link

`adb emu redir` delivers connections to the emulated mobile network, not Wi-Fi. When that network moves to the
background, Android destroys sockets accepted on it, so a session can end with `aborted` in the middle of a run. A phone's
own LAN sessions are on Wi-Fi and are not affected. The driver sends the file again once the app is back, and
`stress-android.sh` keeps netd's lines in `app.log` so such a drop names its cause.

## In CI

| Task | What | Time |
| --- | --- | --- |
| `accept-android` | `scripts/rr/acceptance-ci.sh android --soak-minutes 20`: upgrade from the newest release tag before the revision, then a 20-minute soak | about 55 minutes |
| `accept-macos` | `scripts/rr/acceptance-ci.sh macos --soak-minutes 20` | about 50 minutes |
| `soak-android` | `scripts/rr/acceptance-ci.sh android --no-accept --soak-minutes 240` | about 4 h 40 min |
| `soak-macos` | `scripts/rr/acceptance-ci.sh macos --no-accept --soak-minutes 240` | about 4 h 30 min |

The first two run nightly and the soaks weekly. GitHub's hosted jobs stop at 6 hours, so longer soaks are run by hand.
Everything goes to the job's output folder, `rrci-acceptance-out/`.

## Not covered

- Upgrades from releases before 1.0 Beta 6: the stress build's control receiver needs the phone control grants that
  Beta 6 added. Older formats stay covered by the migration fixtures and tests ([upgrade-policy.md](upgrade-policy.md)).
- The real release signatures and app IDs, Sparkle and the Android package installer prompts: the test builds have
  their own IDs and the local debug key, and the update is done by `adb install -r` or a bundle swap.
- Connect anywhere tunnels and radios (as the stress tests), folder transfers (the session client has none), and
  screen sharing in the soak (the session client has no screen stream; the apps' own tests cover it).
- A Mac update quits the app gracefully through Sparkle; here it gets TERM, a harder stop.
