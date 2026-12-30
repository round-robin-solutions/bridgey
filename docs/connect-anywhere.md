# Connect anywhere

Design record from 25 October 2026. **Phase 1 is live**, on by default in the apps: routes, the QUIC tunnel, the
control service and relays. The "as built" parts below say what exists; where the numbered design sections differ,
the as-built parts are right. The resumable transfer engine (section 8), the relay agent, the ops dashboard and the
network check are not built. To run the servers yourself: [connect-anywhere-deploy.md](connect-anywhere-deploy.md).
The protocol parts are edition-only until
upstream accepts them (draft section in [protocol.md](protocol.md#draft-connect-anywhere-connect_draft1)).
The agent command is specified separately in [agent-cli.md](agent-cli.md).

## Phase 1 as built (2026-10-27)

Phase 1 is the routes, the QUIC tunnel, the control service and the relay. The transfer engine (section 8) is not
part of it.

| Part | Built | Where |
| --- | --- | --- |
| Rust core `bridgey-connect` | One UDP socket shared by STUN, TURN and QUIC (RFC 9443); TURN client over UDP (Allocate, Refresh, ChannelBind, shared per relay); ICE agent with host, server-reflexive and relay candidates, nomination with a 300 ms window, keep-alive checks every 5 s, failover after 3 missed checks and upgrades after 3 good ones; QUIC (quinn 0.11, rustls ring, TLS 1.3, Ed25519 certificates both ways, pins, exporter); the route race (learned LAN and VPN addresses 2 at a time 150 ms apart, ICE through the control service in parallel); upgrades every minute, on network change and on foreground; the rendezvous client with keystore-signed node auth and adaptive keep-alive; a loopback bridge that hands each tunnel's stream 0 to the app with a one-time token | `rust/core` |
| Control service `bridgey-rendezvous` | Node auth (P-256, optional proof of work), presence, sealed signal forwarding, relay grants with TURN REST credentials (one relay per session for both sides), rate limits, health endpoints, one TOML settings file | `rust/rendezvous`, `server/rendezvous` |
| Relay | coturn 4.18.0 pinned by digest, the section 9.7 settings rendered from the environment into a tmpfs, compose stack | `server/relay` |
| Android and Mac | "Connect away from home" (on by default since 0.10.0-rr.1, see below; it was off until chosen before) in setup (question and bundle) and Settings; tunnel sessions run the unchanged session with `bridgey-auth-v2`; `connect.setup` and `connect.addresses`; pair secrets per device; route on the device page; a 3 s ping probe after network changes for quick failover | `android/.../connect`, `macos/.../Connect*.swift` |
| Protocol | Draft key `connect_draft1` (instead of the `capabilities` array, per the contract's draft rule), `connect.setup`, `connect.setup.ack`, `connect.addresses`; in-band ICE and `connect.route` listed as designed | `protocol/messages.json`, `docs/protocol.md` |
| Vectors | `connect-v1.json` from the Rust core (pair secret, pair check, rendezvous IDs, signal key, sealing, node auth, TURN credentials, transcript), checked by Rust, Python, Android and the Mac; `connectSetup` and `connectAddresses` in `protocol-v1.json` | `protocol/test-vectors` |

Live test (2026-10-27, a Linux server and a Mac, nothing public): the control service (its
image) and coturn ran on the server, reachable over a tailnet only. The Android build on an emulator paired
over TCP with `server/local/test_peer.py` (a headless peer with the same core), set up the pair
secret, then reached it through the relay with LAN blocked:

| Measure | Result |
| --- | --- |
| Relay connect, core to core (5 runs) | 202 to 254 ms from the race start to the tunnel; the peer is raced 1.5 s after it drops or appears |
| Phone app to peer through the relay | tunnel 1.8 s after the race started, session authenticated (`bridgey-auth-v2`) 0.25 s later |
| Failover, direct or private network to relay (core, 3 runs) | 3.1 to 3.3 s from blocking the path to the relay tunnel (3 s probe plus about 0.1 s) |
| Failover in the phone app | 6.7 s from blocking the path to the relay session (3 s probe, 1.5 s grace, 1.8 s race, 0.25 s handshake) |
| What the relay saw | 4,077 relay packets captured; no device name, device ID, message kind or test marker in any of them |
| Core size | 3.5 MB arm64-v8a, 4.1 MB x86_64 (release, stripped); the control service image is 2.6 MB |

Choices made while building:

- **No UniFFI yet.** The apps talk to the core through five C functions (Mac, `dlopen`) and four JNI
  functions (Android) carrying JSON commands and events. It keeps JNA and generated bindings out of
  both apps; UniFFI can replace it when v2 moves plugins into Rust.
- **Own STUN and TURN code instead of `rice-proto` and `turn-client-proto`.** About 700 lines, tested
  against the RFC 5769 vector and coturn. The spike that would have picked a crate was folded into
  phase 1.
- **The app session runs over a loopback TCP bridge** (127.0.0.1, a 32-byte one-time token per
  tunnel) so the existing session code needed no new transport.
- **QUIC sees one stable virtual address per ICE session**, so a move between ICE pairs keeps the
  connection without QUIC migration. A move between a learned-address tunnel and an ICE tunnel is a
  new tunnel that replaces the old session under the existing duplicate rule.
- **LAN sessions stay on today's TCP** when Bonjour finds the device; QUIC on the LAN is used for
  learned addresses only. Moving
  LAN TCP sessions to QUIC (section 4.4) waits.
- **Tunnels carry paired devices only.** A device that is not already paired gets no prompt over a
  tunnel; remote pairing by invite (section 6.6) is a later phase.
- **The control service keeps no database** (presence and limits in memory).
- **Path MTU discovery is off** (QUIC packets stay at 1,200 bytes) so relayed and tailnet paths never
  black-hole.
- **The Mac keeps the node key and pair secrets in a 0600 file** next to its pairing file, not the
  Keychain, because ad-hoc signed builds get a new Keychain partition on every update. Android wraps
  the pair secrets with a Keystore key and keeps the node key in the Keystore.

Not built in phase 1: in-band ICE and ICE restarts (the session is re-raced instead), the relay agent with allowance
caps, an ops dashboard, the network check, port mapping, network tags in `connect.addresses`, and the mobile data
question for large transfers (it belongs to the transfer engine). Cloudflare TURN and TURN over TLS on 443 came later
([Cloudflare first](#cloudflare-first-2026-11-24)), and so did remote pairing of a server by invite. The apps send no
connection statistics.

### Beta fit (2026-10-30)

How it was fitted to protocol 2 pairing, settings sync and the reconnect rules:

- **Protocol 2 on tunnels.** A tunnel offer must come from a trusted device, carry
  `protocolVersion` 2 or later and no pairing commitment; anything else closes the tunnel
  (`tunnel_untrusted`) without a prompt. A session on a tunnel needs a trusted device that confirms
  without a prompt and an envelope key, so every frame carries its `bridgey-envelope-v2` tag and
  replay check. An inbound tunnel whose offer names a different device than the one the core
  signalled is closed. Pairing and "Allow pairing" stay on the local network.
- **No redial loops.** The app tells the core when a tunnel session is authenticated. A tunnel that
  closes without one backs off (2 s base, 120 s cap); unauthenticated tunnels close after 30 s, and
  inbound tunnels are capped (16 waiting, 3 per source address). Only the lower device ID runs the
  minute upgrade race, so upgrades no longer lose the duplicate rule on the other side.
- **Fast relay takeover.** The away back-off and moved-address skipping apply to LAN dials only. A
  peer the control service reports online is raced at once, and the ICE attempt joins a race that
  started before the control service was up instead of the race failing first.
- **Settings sync.** "Connect away from home" syncs as a feature switch (`connect.away`); older builds skip it.
- **On by default.** An exception to "off until chosen": a fresh install, and
  an existing one where nobody ever set the switch, has it on. An explicit off stays off, and a
  value synced from another device counts as a choice. Like `updates.auto_all`, a default nobody
  chose is never sent as a choice and never shows as "Different on" between two devices that both
  have it. While it is on, Bridgey keeps a connection to the control service at
  `connect.roundrobin.in`, and uses a Round Robin relay only when the devices cannot reach each
  other on the same Wi-Fi (or a private network or a direct route). The relay and the control
  service see only ciphertext (section 5.4). To turn it off: Settings > Devices > Connect away from
  home, on the phone or the Mac; with settings sync on, the other devices follow. Setup lists it
  as on in the summary with its switch, and "Get started quickly" leaves it on.
- **Route on the device row.** "Same Wi-Fi", "Relay (Singapore)", "Tailscale" and the other route
  names from section 4 ("Direct", "Private network").
- **Service out of reach.** After two failed connections in a row to the control service the
  settings say so ("On, but the Round Robin service can't be reached. Same Wi-Fi and private
  networks still work; Bridgey keeps trying."). The
  first failure retries after 500 ms, because Android can refuse the network to a process it has
  just started.
- **Keep-alives.** Tunnel heartbeats every 25 s (75 s timeout), ICE checks every 15 s once
  connected, the presence socket's adaptive keep-alive (60 s up to 270 s).
- **Test hooks.** Debug Mac builds with `BridgeyTestInstance` in Info.plist run as a separate
  instance (own bundle ID, support folder and port) driven by files in `/tmp/<bundle id>-control/`.
  Release builds compile none of it.

Live test through the public servers (`connect.roundrobin.in` and a relay in Singapore; a Mac test instance, a
signed release APK on an emulator, LAN blocked after pairing):

| Measure | Result |
| --- | --- |
| Failover, LAN session to relay session | 3.4 s from blocking the LAN (the phone saw the close at 0.8 s) |
| Over the relay | clipboard Mac to phone, a notification phone to Mac, a 300,041-byte file Mac to phone in about 1.8 s (SHA-256 matches) |
| Cold start to a relay session | 3.4, 4.2 and 3.5 s from the app process starting to the authenticated relay session (10.8 s before ICE could join a race in progress) |
| What the relay saw | 4,022 packets captured; no test marker, device name, device ID or message kind |

Found in the live test and left for later:

- **A killed app loses that relay for up to 10 minutes.** The core shares one UDP socket, so a process
  that was killed (not quit) leaves its allocation on the relay, and the next process on the same NAT
  mapping gets 437 (allocation mismatch) until it expires. The core then uses the other relay (in
  the test, Strasbourg at about 330 ms instead of Singapore at 160 ms). A quit releases it.
- **Relay grants were rate limited** at 30 an hour per node; repeated app restarts on both test
  devices ran out, and with neither side holding a relay the emulator behind the Mac's NAT could not
  connect. The limit is 120 now (`server/rendezvous/bridgey-rendezvous.toml`).

### Faster connects (2026-10-30)

The goal: under 1 s from the moment a connection is needed to an authenticated session through the relay.
What changed and the measured before and after: [connect-anywhere-latency.md](connect-anywhere-latency.md). In
short, the timers above changed: no 1.5 s wait before a race (300 ms only when the peer's LAN address is on this
network), no 1 s relay grace (a 50 ms head start for direct pairs instead), no 300 ms nomination window
(aggressive nomination), a 1.5 s network change probe instead of 3 s; the control service sign-in is one flight;
each device keeps its own relay warm (off mobile data) with permissions for the whole pool; and a killed app
reclaims the allocation it left on the relay instead of losing that relay for 10 minutes.

### Cloudflare first (2026-11-24)

Cloudflare's TURN service became the first relay, with Round Robin's own coturn relays as the backup. A phone in India
had fallen onto a relay in France at 419 ms and one in Singapore at up to 1,167 ms; Cloudflare's anycast relay answers
from the nearest Cloudflare location. What changed:

- **Choice (section 9.3).** A client that says it can use Cloudflare grants gets Cloudflare first, whatever the
  round trips, while the month's usage is under the soft cap; between the soft and hard caps only when no own relay
  can take the grant; never at or above the hard cap, without a fresh usage reading, or for 1 to 15 minutes after a
  failed mint. Everything else gets the own pool as before.
- **Old clients see no change.** The capability is the `caps` entry `relay.cloudflare` in the hello (section 6.2).
  Clients without it (1.0.0-beta.1 apps and older) never get a Cloudflare grant, and `welcome` does not list `cf` to
  them. A session grant goes to Cloudflare only when every node on the session sent the capability; a claim from a
  client without it gets the own pool.
- **Credentials per grant.** The control service mints them with the TURN key through Cloudflare's API (section
  9.4); a failed, slow (3 s) or unusable answer gives the client an own-pool grant instead.
- **Never a charge.** Usage comes from Cloudflare's GraphQL analytics every 15 minutes (5 minutes past the soft
  cap): TURN plus SFU egress over the last 31 days, which is at least what any billing month counts. Soft 800 GB, hard
  950 GB of the free 1,000 GB.
- **The core.** It sends the capability, uses `turn:turn.cloudflare.com:3478` over UDP and falls back to
  `turns:turn.cloudflare.com:443` (TLS, Web PKI) when UDP gets no answer, reaches Cloudflare over IPv4, paces what
  leaves through a Cloudflare allocation to the grant's 40 Mbit/s, and ranks Cloudflare relay candidates above the
  own pool's (section 4.2). Coturn grants work as before.
- **Live check from a Linux server** (`rust/core/examples/turn_check.rs --cloudflare`, fresh credentials): STUN 5 ms;
  UDP allocation 8 ms (relayed address IPv4, `104.30.x.x`); TLS on 443 connected in 28 ms and allocated in 40 ms; a
  STUN check relayed both ways between the UDP and TLS allocations; paced traffic 18 to 34 Mbit/s through the
  relay with that server at load 40 to 57 (the pace is 40 Mbit/s); a wrong credential refused. Cloudflare refuses a
  permission for its own address (403), so the core leaves it out (section 9.4).
- **End to end** (the control service, also as its `scratch` image, with the four variables;
  two headless core nodes, `probe.rs --relay-only`): usage read over HTTPS from inside the image, warm grants minted
  per node, both nodes allocated on Cloudflare, the tunnel up through `cf` 204 to 607 ms after the race started, echo
  median 42 ms, an 8 MiB binary echo identical at both ends. Throughput on a loaded host is no guide; real devices
  are still to be measured.

## 1. Summary

Connect anywhere lets two paired devices reach each other from any network, with no VPN on the
phone and no accounts. Its first use: send files and folders of any size
between your own paired devices, from anywhere, and resume after network drops and app restarts.
Sending to other people comes later.

- **Routes per device, first that answers wins.** Same Wi-Fi, then a private network address
  (Tailscale or another VPN, when on), then direct over the internet (IPv6 and hole punching), then
  a relay. Bridgey learns the other device's addresses while connected and moves back to a faster
  route on network change, on app foreground and every minute. This is T3 Connect's route model
  ([T3 remote access](https://github.com/pingdotgg/t3code/blob/main/docs/user/remote-access.md)).
- **One new transport: QUIC.** Every new route carries QUIC (TLS 1.3) over one UDP socket that an
  ICE agent manages. The existing Bridgey session runs inside it unchanged: same pairing, same pinned
  identities, same AES-GCM payloads, same plugin messages. The identity signatures are bound to the
  QUIC connection, so relays and our servers see only ciphertext.
- **A tiny control service** lets devices find each other off the local network. It forwards
  sealed signalling between the two sides of a pair and hands out short-lived relay credentials.
  It knows devices only by a self-generated key and by rendezvous IDs derived from a secret that
  only the two paired devices hold.
- **Relay pool:** Cloudflare Realtime TURN first (since 2026-11-24), within its free tier, with a coturn relay in
  Mumbai as the backup and for older clients.
- **Large transfers:** 1 MiB chunks with a SHA-256 each, a root hash per file, up to 8 parallel
  QUIC streams, and resume from the last durable chunk after reconnects and app restarts.
- **Agent CLI:** a headless Rust node, paired like any device, with nothing granted until the
  phone's owner switches it on.
- **One Rust core** (`bridgey-connect`, `bridgey-transfer`) is used by the Android app, the Mac app
  and the CLI. It is the start of the v2 shared core.

### Scope

In scope: routes, learned addresses, direct internet, relay pool, control service, resumable transfer of files and folders, the network check in onboarding, remote pairing
(needed by the CLI), and the agent CLI.

Not in this phase:

- sending to other people;
- store-and-forward when the other device is offline (section 8.11);
- the gallery manager (moved to v2, section 8.11);
- iOS, Windows and Linux apps (v2).

### Plain words

| Term | Meaning |
| --- | --- |
| NAT | A router that shares one public address between many devices. Replies come in; unsolicited traffic does not. |
| CGNAT | The same, done by the mobile carrier for many customers at once (Jio and Airtel IPv4 on mobile data). |
| Easy and hard NAT | An easy NAT (endpoint-independent mapping) keeps the same public port whoever you talk to, so hole punching works. A hard NAT (endpoint-dependent, often called symmetric) picks a new port for every destination, so it usually fails ([Tailscale](https://tailscale.com/blog/how-nat-traversal-works)). |
| STUN | A tiny request to a public server: "what address do you see me as?" |
| Hole punching | Both devices send to each other's public address at the same time, so both NATs let the traffic in. |
| TURN, relay | A server that forwards packets between the devices when no direct path works. |
| ICE | The standard procedure that collects every possible address (candidates), tests pairs of them and picks one that works ([RFC 8445](https://www.rfc-editor.org/rfc/rfc8445)). |
| QUIC | An encrypted transport over UDP, the base of HTTP/3 ([RFC 9000](https://www.rfc-editor.org/rfc/rfc9000)). It uses TLS 1.3, carries many streams in one connection, controls congestion and survives address changes. |

## 2. Decisions this builds on

- **Phase 1:** your own devices, any size, resumable, files and folders.
- **Routes** are per paired device, in the order above, and the first route that answers wins. Addresses are learned
  while connected. Bridgey upgrades on network change, on foreground and every minute.
- **Relays:** Cloudflare Realtime TURN within its free tier, and self-hosted coturn. One Cloudflare account only.
- **CLI:** a `bridgey` command, written in Rust. Each install is its own paired device with explicit grants. It never
  reads notifications unless granted.
- **Reachability:** while "Connect away from home" is on, the phone keeps one light connection to the control service
  so paired devices and agents can reach it. Push wake-ups to save battery are a later idea.

## 3. Architecture

```text
 Android app (Kotlin)      Mac app (Swift)         bridgey CLI (Rust)
   UI, plugins, LAN TCP      UI, plugins, LAN TCP     headless node
         \ UniFFI                / UniFFI                  |
          +------------- Rust core ------------------------+
          | route manager | ICE agent | QUIC (quinn) | TURN client |
          | rendezvous client | network check | resumable transfer |
          +-----------------+------------------------+------------+
                            | UDP 42458                | WSS 443
                            v                          v
      other device (direct)  or  relay pool         control service
                                 (CF TURN, coturn)  presence, sealed signalling,
                                                    relay credentials, pool policy,
                                                    usage
```

| Component | What it does | Where |
| --- | --- | --- |
| Rust core | Routes, ICE, QUIC tunnel, TURN client, rendezvous client, network check, resumable transfer | Linked into both apps through UniFFI; built into the CLI |
| Apps | UI, plugins, existing LAN TCP transport for upstream peers; call the core for every new route | Android, macOS |
| CLI node | A full Bridgey device without UI, for agents | Servers and Macs |
| Control service (`bridgey-rendezvous`) | Presence mailbox, sealed signalling, node auth, relay credentials, pool selection, usage collection | `connect.roundrobin.in` (section 6.7) |
| Relay (`bom`) | coturn, the backup | Mumbai |
| Cloudflare Realtime TURN | The first relay (`cf`) for clients that can use it, within the free tier (since 2026-11-24) | Cloudflare, one account |

What stays as it is:

- Pairing, the six-digit code, pinned P-256 identity keys and the session crypto.
- Plugin messages and their limits.
- Bonjour `_bridgey._tcp` and TCP port 42458.
- Today's newline-JSON over TCP for any peer without `connect.v1`, which includes upstream
  clients, so interoperability with upstream does not change.

The core handles routes and bulk bytes. The apps keep their plugins until v2 moves them into Rust.

## 4. Routes

### 4.1 Route kinds

| Order | Route | How it is found | Needs the control service | Transport | Cost |
| --- | --- | --- | --- | --- | --- |
| 1 | Same Wi-Fi (`lan`) | Bonjour (today) and learned LAN addresses | No | QUIC on UDP 42458 between edition devices; TCP 42458 with upstream peers | Free |
| 2 | Private network (`vpn`) | Learned addresses on Tailscale or other VPN interfaces | No | QUIC | Free |
| 3 | Direct over the internet (`direct`) | ICE: public IPv6 host candidates, STUN server-reflexive candidates, hole punching | Yes, for signalling | QUIC | Free |
| 4 | Relay (`relay`) | ICE relay candidates from the pool | Yes, for signalling and credentials | QUIC inside TURN | Relay allowance; Cloudflare after its free tier |

The UI shows "Same Wi-Fi", "Private network", "Direct" or "Relay (Mumbai)". Bridgey says
"Tailscale" only for addresses in `fd7a:115c:a1e0::/48` or on an interface named for Tailscale.
The IPv4 range `100.64.0.0/10` is shared with other VPNs and carrier NAT
([Tailscale KB](https://tailscale.com/kb/1015/100.x-addresses)), so those addresses are labelled
"Private network".

### 4.2 Candidates and priority

Priority follows [RFC 8445 section 5.1.2.1](https://www.rfc-editor.org/rfc/rfc8445#section-5.1.2.1):
`2^24 x type preference + 2^8 x local preference + (256 - 1)`. The type preferences encode the
route order:

| Candidate | Type preference | Route |
| --- | --- | --- |
| Host, private LAN address (RFC 1918, ULA other than Tailscale) | 126 | lan |
| Host, VPN interface (tun, utun, wg, tailscale; 100.64.0.0/10; fd7a:115c:a1e0::/48) | 118 | vpn |
| Host, global IPv6 | 110 | direct |
| Peer reflexive (learned from an incoming check) | 100 | direct |
| Port-mapped by the router (PCP, NAT-PMP or UPnP; phase 2 stretch) | 96 | direct |
| Server reflexive IPv4 (STUN) | 90 | direct |
| Relay, Cloudflare | 3 | relay |
| Relay, own pool | 2 | relay |

The local preference puts IPv6 before IPv4 and Wi-Fi before mobile data. Loopback, link-local,
Docker and bridge interfaces (`docker0`, `br-*`, `veth*`) are never offered. Each side offers at
most 24 candidates.

### 4.3 Connecting: the race

Bridgey tries the fast free routes at once, gives them a short head start over the relay, and takes
the best one that answered within a short window:

| Time | Action |
| --- | --- |
| 0 ms | Dial QUIC directly to the Bonjour address if the peer is on this network, and to up to 8 learned LAN and VPN addresses (newest first, 2 at a time, 150 ms apart, 2 Initial packets each, 300 ms timeout). |
| 0 ms | If presence says the peer is online: gather host candidates and server-reflexive candidates (STUN to the nearest own relay and to `stun.cloudflare.com`, 500 ms budget), send a sealed `offer`, trickle late candidates. |
| 0 ms | Ask the control service for relay credentials (`relay.request`). No allocation yet. |
| first check + 1,000 ms | If no non-relay pair has succeeded, allocate TURN (UDP, or TLS on 443 when UDP looks blocked) and add relay candidates. The cached network check skips this wait when UDP is blocked or both sides are behind hard NAT with no IPv6. |
| first success + 300 ms | Nominate the best pair that has succeeded so far. |
| then | QUIC handshake (1 round trip), then the inner Bridgey handshake (1.5 round trips). |
| 10 s | Give up on the route ("Can't reach the device right now"; CLI exit code 3). The inner handshake has its own 5 s deadline. |

Targets: connected within 2 s (median) and 5 s (95th percentile) off the local network, within
500 ms on it.

One authenticated session per pair, as today. The lower device ID is the controlling ICE agent and
the QUIC client; duplicate sessions are closed after authentication.

### 4.4 Every session gets an ICE agent

A session can start over a direct dial or today's LAN TCP connection. When it does, the two sides
immediately exchange `connect.offer` and `connect.answer` in-band, inside the encrypted session.
From then on the session has an ICE agent that knows every candidate pair.

- **Network changes** cause an ICE restart. The signalling goes in-band while the current path
  still works, and through the control service once it has failed.
- **QUIC moves to the new path** without dropping streams: the core gives QUIC one virtual
  address per ICE pair (section 7.4).
- **LAN TCP sessions** between edition devices move to QUIC as soon as it is up. The TCP
  connection is then closed.

### 4.5 Learned addresses

After authentication, and whenever its interfaces change, each side sends an encrypted
`connect.addresses` message. The receiver keeps at most 16 entries per peer:

| Field | Meaning |
| --- | --- |
| `a`, `p` | Address and UDP port (42458 unless that port was taken) |
| `kind` | `lan`, `vpn` or `public6` |
| `vpn` | `tailscale` or `other` |
| `net` | 8-byte network tag, computed as `HMAC-SHA256(pairSecret, "bridgey-net-v1" ‖ fingerprint)[0..8]`. Two devices on the same LAN compute the same tag, so "probably on my network" addresses go first. |
| timestamps | First seen, last seen, last success, failure count |

The network fingerprint is built from the default gateway, the DNS servers, the IPv6 /64 prefix
and the transport type, all from Android `LinkProperties` or macOS `NWPath`. It never uses the
Wi-Fi name: on Android the SSID needs location permission, which Bridgey does not request.

How entries change:

- When the peer reports new addresses, they replace the old ones.
- An entry expires 30 days after it was last seen or last worked.
- An address that does not answer is skipped until the network changes. (T3 Connect does the same.)

### 4.6 Upgrades and failover

| Trigger | What runs |
| --- | --- |
| Network change (Android `registerDefaultNetworkCallback`, macOS `NWPathMonitor`) | New candidate gathering, then an ICE restart |
| App comes to the foreground | Same as a network change if the network fingerprint changed, otherwise the minute tick |
| Every 60 s while not on `lan` | Connectivity checks on the known higher-priority pairs only (a few hundred bytes of STUN) |
| The peer reports a network change (`connect.restart`) | ICE restart |

Rules:

- **Upgrade:** a higher pair must pass 3 checks in a row, 200 ms apart; then QUIC migrates to it.
  Bridgey never moves down while the current path works.
- **Failure:** 3 missed keep-alives (45 s) or a QUIC path failure. Bridgey moves to the next valid
  pair. If there is none, it restarts ICE; if that fails, it re-dials with the existing backoff
  (full jitter, 1 s base, 60 s cap).
- **Futile pairs:** a pair that failed 5 times on the same network is checked every 5 minutes
  instead of every minute.
- **Relay release:** after 120 s stable on a non-relay path, Bridgey releases the TURN allocation
  (Refresh with lifetime 0).

### 4.7 Keep-alives, idle and presence

| Item | Value | Why |
| --- | --- | --- |
| QUIC keep-alive, NATed UDP path | 15 s | Jio is reported to drop UDP mappings quickly ([forum report](https://community.infiniteflight.com/t/india-jio-network-atc-silence-on-expert-server-is-a-cgnat-udp-architecture-issue-not-a-device-bug/1275573), anecdotal). |
| QUIC keep-alive, LAN or VPN | 25 s | Today's LAN heartbeat is 10 s; QUIC needs less. |
| QUIC max idle timeout | 45 s | |
| Off-LAN session idle close | 5 min without application traffic | The session stays open while the app is in the foreground, a transfer runs or an agent request is pending. It reconnects on demand in about 1 to 2 s. |
| Presence connection to the control service | One WebSocket per device, keep-alive adaptive 60 to 270 s per network | Starts at 60 s, doubles after 3 clean intervals, halves after a drop. The server times out at 3 intervals. |
| Presence reconnect | Full jitter, 2 s base, 5 min cap | |

Presence runs only while the Bridgey service runs (the existing foreground service on Android) and
"Reach my devices away from home" is on. Target: presence costs at most 2% of a phone battery per
day on mobile data. This is a phase 2 exit check and has not been measured yet.

### 4.8 IPv6

IPv6 is the cheapest way past CGNAT in India:

- India is 69.88% native IPv6 ([Google, data as of 2026-10-23](https://www.google.com/intl/en/ipv6/statistics.html)).
- APNIC measures 93.2% of Reliance Jio users and 87.8% of Airtel mobile users preferring IPv6, and
  73.5% on Airtel broadband ([APNIC, read 2026-10-25](https://stats.labs.apnic.net/ipv6/IN)).

IPv6 is not open, though. Stateful firewalls still drop unsolicited inbound packets
([Tailscale](https://tailscale.com/blog/how-nat-traversal-works)), and JioFiber is reported to
block inbound IPv6 entirely
([forum](https://broadband.forum/threads/til-jiofiber-blocks-icmpv6-entirely.236569/), unverified).
So IPv6 host candidates are hole-punched like IPv4: both sides check at once.

The relays are IPv4 only: `bom` listens on IPv4, and Cloudflare relays only IPv4
([FAQ](https://developers.cloudflare.com/realtime/turn/faq/)).

### 4.9 Port mapping (phase 2 stretch)

On Wi-Fi the core can ask the router for a port mapping: PCP
([RFC 6887](https://www.rfc-editor.org/rfc/rfc6887)), then NAT-PMP, then UPnP IGD. A mapping
yields a port-mapped candidate that makes a hard home NAT reachable. This stays off until it has
been tested on Indian home routers.

## 5. Wire model and security

### 5.1 What travels in clear today

From [protocol.md](protocol.md) and the code (`PairingCoordinator.kt`):

| Exposed | Where |
| --- | --- |
| `kind`, `sessionId`, `messageId`, `transferId`, `sequence` | Every frame's routing header |
| `deviceId`, `deviceName`, ephemeral `publicKey`, long-term `identityKey`, `proof`, `signature` | `pairing.offer`, `pairing.answer`, `pairing.confirm` on every reconnect |
| Whole messages with no encrypted payload | `heartbeat.ping`/`pong`, `clipboard.ack`, `clipboard.rejected`, `files.accept`, `files.chunk.ack`, `files.complete.ack`, `files.cancel.ack`, `files.rejected`, `ping.ack`, `calls.rejected`, `pairing.cancel` |

On a home LAN this is today's accepted model. Through a relay or across the internet it would
reveal device names, a stable identity key that links a device across every network it uses, which
features are in use, and file sizes and timing.

### 5.2 Decision: encrypt everything on new routes with QUIC's TLS 1.3

Every frame on a new route travels inside QUIC, headers and acknowledgements included.

- **Not Noise.** Noise would be the minimal choice on top of a byte stream. But Bridgey needs
  QUIC anyway for reliable, congestion-controlled transfer over UDP and TURN, and QUIC requires
  TLS 1.3. A second handshake layer adds cost and no protection.
- **Not TLS over today's TCP.** There is no TCP path off the local network:
  - Cloudflare relays only UDP to the peer and does not implement TCP allocations
    ([RFC matrix](https://developers.cloudflare.com/realtime/turn/rfc-matrix/));
  - TCP hole punching through CGNAT is unreliable.
- **Minimal change.** The pairing crypto and stored identities do not change. One string in the
  signed transcript changes, and only on QUIC (section 5.3).

### 5.3 Tunnel handshake

1. **Certificate.** At process start each node makes an ephemeral Ed25519 TLS key and a
   self-signed certificate, renewed every 24 hours. `certSha256` is the SHA-256 of the DER
   certificate.
2. **Pin.** Signalling (sealed or in-band) carries each side's `certSha256`. A direct dial to a
   learned address has no pin and relies on step 5.
3. **QUIC handshake.** ALPN `bridgey/1`, TLS 1.3, certificates in both directions. If a pin is
   known, the presented certificate must match it; otherwise any well-formed certificate is
   accepted. The Web PKI is never used between devices.
4. **Session.** Stream 0, the first bidirectional stream, carries today's newline-JSON session
   with its 65,536-byte frame limit. The QUIC client sends `pairing.offer`.
5. **Channel binding.** Both identity keys sign this transcript instead of today's
   `bridgey-auth-v1` one (NUL-separated, as today):

   ```text
   "bridgey-auth-v2" \0 sessionId \0 initiatorDeviceId \0 responderDeviceId
     \0 initiatorEphemeralKey \0 responderEphemeralKey \0 base64(exporter) [\0 base64(inviteHash)]
   exporter = TLS-Exporter("EXPORTER-bridgey-tunnel-v1", "", 32)
   ```

   - The exporter is defined in [RFC 8446 section 7.5](https://www.rfc-editor.org/rfc/rfc8446#section-7.5);
     the binding works like [RFC 9266](https://www.rfc-editor.org/rfc/rfc9266). quinn exposes it
     as `Connection::export_keying_material`.
   - `inviteHash` appears only in remote pairing (section 6.6).
   - A man in the middle who terminates QUIC on both sides has two different exporters, so the
     signatures fail.
6. **Checks.** Verification is as today: pinned identity, HMAC confirmation proof, signature over
   the transcript. The session key, the verification code and AES-GCM payloads do not change.
7. **Bulk bytes.** Transfer data streams (section 8) rely on QUIC encryption alone, which steps 2
   to 5 authenticate end to end. Control messages keep their AES-GCM payloads, so plugin code
   paths stay untouched.

### 5.4 What each party sees

| Party | Sees | Never sees |
| --- | --- | --- |
| Relay (coturn or Cloudflare) | Both devices' public IP and port, timing and volume, a TURN username (`expiry:sid8.side`), QUIC packets (random connection IDs, encrypted packet numbers) | Names, device IDs, identity keys, plaintext, file names |
| Control service | Each node's public key and IP while connected; the rendezvous IDs a node registers, and so which node keys share a pair while online; size and timing of sealed signalling; relay grants; optionally a coarse NAT class | Device names, device IDs, identity keys, candidate lists, certificate pins, any content |
| Network observer on a relayed or direct path | Same as the relay | Same as the relay (see open item C3 in `docs/security-review-1.0.md`) |
| Peer device | Everything it is granted, as today | |

### 5.5 Keys and secrets

| Item | Kind | Stored | Created | Used for |
| --- | --- | --- | --- | --- |
| Identity key (existing) | P-256 ECDSA | Android Keystore, macOS Keychain, CLI file `0600` | Install | Pairing, session authentication |
| Session key (existing) | Ephemeral P-256 ECDH, HKDF | Memory | Each session | AES-GCM payloads |
| TLS key | Ed25519 | Memory | Process start, 24 h | QUIC |
| Node key (new) | P-256 ECDSA | Keystore, Keychain, CLI file | First use of Connect anywhere | Control service authentication and rate limits. It is separate from the identity key so the service cannot link it to pairings. |
| Pair secret (new) | 32 bytes | Inside the trust record (Keystore-wrapped on Android, Keychain on macOS, CLI file) | `connect.setup` after pairing | Rendezvous IDs, signalling key, network tags |
| Invite secret (new) | 32 bytes | QR code or link only | Remote pairing | One-time rendezvous and transcript binding |
| TURN credentials | Username and password | Memory | Each relay grant, 2 h | Relay authentication |

Derivations (`‖` is concatenation, `\0` a zero byte):

```text
pairSecret = HKDF-SHA256(ikm = cLow ‖ cHigh, salt = "bridgey-pair-secret-v1",
                         info = idLow \0 idHigh, L = 32)
             cLow, cHigh: 32-byte contributions from the lower and higher device ID
             (lexicographic order, as in today's dialer rule)
sigKey     = HKDF-SHA256(ikm = pairSecret, salt = "", info = "bridgey-signal-v1", L = 32)
rdvId(d)   = base64url(HMAC-SHA256(pairSecret, "bridgey-rdv-v1" ‖ d)[0..16]), d = UTC date "YYYY-MM-DD"
side       = 0 for the lower device ID, 1 for the higher
```

Devices register today's and yesterday's rendezvous IDs, and from 23:00 UTC tomorrow's too.

### 5.6 Threats and mitigations

| Threat | Mitigation |
| --- | --- |
| A relay or the control service reads data | QUIC end to end, plus the inner AES-GCM; neither party ever holds keys |
| The operator links devices over time | Rendezvous IDs rotate daily and are derived per pair; node keys are unrelated to identity keys; no names. The service still sees IP addresses and which node keys share a pair while online (accepted and documented) |
| Man in the middle on a relayed path | Certificate pins from sealed signalling plus channel-bound identity signatures |
| Replayed signalling | Each sealed body carries `ts` (rejected if more than 5 min off) and a per-session `seq`; session IDs are random 128-bit values |
| A compromised or forgotten peer | "Forget device" deletes the pair secret, so its rendezvous IDs are no longer registered |
| Free relays abused by third parties (the app is open source) | Node keys, optional proof of work, per-node and per-session caps; pool hard caps mean cost cannot run away (section 9.6) |
| TURN used to reach internal networks | coturn `denied-peer-ip` for private, carrier-NAT, tailnet and Docker ranges; `no-tcp-relay`; `no-multicast-peers` |
| The UDP listener (42458) | Nothing reaches a plugin before the inner handshake; QUIC Retry (address validation) under load; per-source rate limits; fuzzing of STUN and QUIC input |
| Control service flooded | Per-IP and per-node limits, proof of work on demand, connection caps |
| Downgrade to unencrypted TCP | Edition peers never use TCP off the local network; TCP stays as today's LAN fallback |

### 5.7 Revocation and reset

"Forget device" also deletes:

- the pair secret;
- learned addresses;
- network check results tied to that peer;
- transfer state with that peer.

A new Settings action, "Reset away-from-home identity", creates a new node key and re-runs
`connect.setup` (with `rotate: true`) with every peer. Resetting the local identity still
invalidates all pairings, as today.

## 6. Rendezvous and signalling

### 6.1 The control service

`bridgey-rendezvous` is one small Rust service (axum, tokio).

What it does:

- presence: which side of which pair is online;
- forwards sealed signalling;
- authenticates nodes;
- issues relay credentials and applies the pool policy;
- reads Cloudflare's relay usage.

It never carries file or session data.

### 6.2 Node authentication

The connection is a WebSocket at `wss://connect.roundrobin.in/v1/ws`. Frames are JSON text, at
most 16 KiB each; `t` is the message type.

```text
C: {"t":"hello","v":1,"node":"<base64url P-256 SEC1 public key>","app":"bridgey-rr/0.7.0 android","keepalive":120,
    "caps":["relay.cloudflare"]}
S: {"t":"challenge","nonce":"<base64url 32 bytes>","pow":0}
C: {"t":"auth","sig":"<base64url DER ECDSA-P256-SHA256 over 'bridgey-rdv-auth-v1\0' ‖ nonce ‖ node>","pow":"<solution or omitted>"}
S: {"t":"welcome","nodeId":"<base64url SHA-256(node)[0..16]>","now":1761400000000,
    "limits":{"maxIds":64,"maxSignalBytes":6144,"signalsPerMinute":120}}
```

`caps` (optional, since 2026-11-24) lists what the client can do beyond the base protocol. `relay.cloudflare`: it
can use relay grants of kind `cloudflare`. The single-flight sign-in carries the same `caps`. Older services ignore
it; older clients send none and are treated as before.

Proof of work is off (`pow: 0`) until abuse appears. When it is on, the client finds a
`solution` such that `SHA-256("bridgey-pow-v1" ‖ nonce ‖ node ‖ solution)` starts with `pow`
zero bits:

| Bits | Cost on a phone | When |
| --- | --- | --- |
| 16 | Under 50 ms | First sight of a node, once new nodes exceed 100 an hour |
| 20 | About 1 s | Under attack |

These phone timings are estimates.

### 6.3 Control messages

| Message | Direction | Fields | Limits |
| --- | --- | --- | --- |
| `register` | C to S | `ids` (rendezvous IDs, replaces the previous set) | 64 IDs per node; 3 sockets per node |
| `registered` | S to C | `online`: IDs whose other side is connected | |
| `presence` | S to C | `rdv`, `online` | Debounced 2 s |
| `signal` | C to S to C | `to`/`rdv`, `side`, `sid` (base64url 16 bytes), `body` (sealed) | Body 6 KiB; 120 a minute per node |
| `undeliverable` | S to C | `rdv`, `sid` | The other side is offline |
| `relay.request` | C to S | `rdv`, `sid`, `side`, `rtts` (ms per relay, for example `{"bom":31,"sin":72,"sxb":139,"cf":22}`), `need` (`udp` or `tls443`), optional `estBytes`, `exclude` | 120 grants an hour per node (raised from 30 on 2026-10-30: each ICE session takes one per side) |
| `relay.claim` | C to S | `rdv`, `sid`, `side` | The other side picks up its grant; it must come from a socket registered for `rdv` |
| `relay.grant` | S to C | `sid`, `relay` (see below) | |
| `relay.denied` | S to C | `sid`, `code` (`pool_exhausted`, `node_capped`, `rate_limited`), `retryAfterMs` | |
| `relay.release` | C to S | `sid` | Optional; tidies accounting |
| `error` | S to C | `code` (`bad_request`, `unauthenticated`, `pow_required`, `rate_limited`, `too_many_ids`, `server_busy`), `retryAfterMs` | |

The service picks one relay per session for both sides, so a relay-to-relay path stays inside one
server (section 9.3). The requesting side gets its grant at once. The other side gets its own only
by `relay.claim` from its own authenticated socket.

```json
{"t":"relay.grant","sid":"q7Lw0d3xV2c9kP1sR8uT4w","relay":{
  "id":"bom","kind":"coturn",
  "urls":["turn:turn-in.roundrobin.in:3478?transport=udp",
          "turn:turn-in.roundrobin.in:3478?transport=tcp",
          "turns:turn-in.roundrobin.in:5349?transport=tcp"],
  "username":"1761407200:q7Lw0d3x.0","credential":"<base64 HMAC-SHA1>",
  "spki":"<base64 SHA-256 of the relay's TLS public key>",
  "expiresAt":1761407200000,"maxKbps":50000}}
```

A Cloudflare grant has `"kind":"cloudflare"`, the username and credential returned by Cloudflare, those of
Cloudflare's URLs that the settings list (`turn:turn.cloudflare.com:3478?transport=udp` and
`turns:turn.cloudflare.com:443?transport=tcp`), `maxKbps` 40,000 and no `spki`: `turn.cloudflare.com` uses the Web
PKI. The client uses UDP and falls back to TLS on 443 when UDP gets no answer, and paces what leaves through the
allocation to `maxKbps`. Only clients that sent `relay.cloudflare` get one; a session grant only when every node on
the session did. Clients re-request at 75% of the grant lifetime and move to the new allocation before the old one
ends (make before break).

```json
{"t":"relay.grant","sid":"warm","relay":{
  "id":"cf","kind":"cloudflare",
  "urls":["turn:turn.cloudflare.com:3478?transport=udp","turns:turn.cloudflare.com:443?transport=tcp"],
  "username":"<from Cloudflare>","credential":"<from Cloudflare>",
  "expiresAt":1761407200000,"maxKbps":40000}}
```

### 6.4 Sealed peer signalling

```text
body = base64url( 0x01 ‖ nonce(12) ‖ AES-256-GCM(sigKey, nonce, plaintext, aad) )
aad  = "bridgey-signal-v1" \0 rdvId \0 side \0 sid
```

The plaintext is JSON of at most 4 KiB. Receivers drop bodies whose `ts` is more than 5 minutes
off, or whose `seq` is not above the last one seen for that `sid` and `side`.

| Type | Fields |
| --- | --- |
| `offer` | `sid`, `v` (1), `ufrag` (8 chars), `pwd` (24 chars), `cands`, `cert` (`certSha256`), `rtts`, `net` (`nat`, `v6`), `ts`, `seq` |
| `answer` | Same as `offer` |
| `cand` | `sid`, `cands`, `done` (end of candidates), `ts`, `seq` |
| `restart` | `sid`, `ufrag`, `pwd`, `reason` (`network_change`, `path_failed`, `relay_switch`), `ts`, `seq` |
| `bye` | `sid`, `reason`, `ts`, `seq` |

Each candidate is `{"k":"host|prflx|srflx|mapped|relay","a":"<ip>","p":<port>,"net":"lan|vpn|public6|cell|wifi","pri":<u32>,"relay":"bom"}`.
The same messages travel in-band, inside the encrypted session, as `connect.offer`,
`connect.answer`, `connect.candidates`, `connect.restart` and `connect.bye`.

### 6.5 The ICE-like algorithm

1. **Gather.**
   - Host candidates from every up interface except the excluded ones.
   - Server-reflexive candidates from the same UDP socket, by STUN binding to two servers. The
     same mapped port from both means an easy NAT; different ports mean a hard one. That result
     feeds the network check (section 12.2).
   - Relay candidates only as in section 4.3.
2. **Exchange.** `offer`/`answer` with fresh `ufrag` and `pwd` and the certificate pin, sealed
   through the control service or in-band. Late candidates trickle
   ([RFC 8838](https://www.rfc-editor.org/rfc/rfc8838)).
3. **Pair.** Every local candidate with every remote one of the same IP family. Duplicates are
   pruned, and each pair gets a priority (section 4.2).
4. **Check.** STUN binding checks with short-term credentials, one every 25 ms in priority order.
   An incoming check triggers one back. Each check is retried up to 6 times, starting at 250 ms
   and doubling. The controlling side is the lower device ID (RFC 8445 tie-breaker otherwise).
5. **Nominate.** "First that answers wins", with a 300 ms preference window. Relay pairs compete
   only after the 1,000 ms relay grace.
6. **Connect.** The QUIC handshake runs over the nominated pair, then the inner Bridgey handshake
   on stream 0.
7. **Keep improving.** Checks on higher pairs continue for 10 s after nomination. A success
   migrates QUIC immediately, without waiting for the minute tick.
8. **Keep alive.** QUIC PING keeps the path warm (section 4.7). Liveness is QUIC
   acknowledgements; Bridgey does not use WebRTC consent checks every 5 s.
9. **Restart.** Network change, path failure or relay switch: new `ufrag`/`pwd`, re-gather, check,
   then migrate QUIC.

Tailscale-style "birthday" probing of hard NATs is not planned. It costs battery and needs about
256 to 1,024 probes for a 64% to 98% chance with one hard side
([Tailscale](https://tailscale.com/blog/how-nat-traversal-works)). The relay covers that case.

### 6.6 Remote pairing (QR code or link)

Pairing today needs Bonjour on the same network. A server CLI is never on your Wi-Fi, so
remote pairing is required for phase 1.

1. **Invite.** The inviter (`bridgey pair` or the app) makes
   `{v:1, rdv: random 16 bytes, secret: random 32 bytes, svc: "<control URL>", name, exp: now + 10 min}`.
   It shows the invite as a QR code and as `bridgey://pair#<base64url>`. The invite sits in the
   URL fragment, so a link never reaches a web server.
2. **Rendezvous.** Both sides register `HMAC-SHA256(secret, "bridgey-invite-rdv-v1")[0..16]`. They
   seal signalling with `HKDF-SHA256(secret, "", "bridgey-invite-signal-v1")`.
3. **Tunnel.** They bring up the QUIC tunnel over any route, the relay included.
4. **Pair.** The existing pairing runs inside the tunnel:
   - the transcript carries `inviteHash = SHA-256(secret)`;
   - both screens show the six-digit code;
   - both people confirm. The CLI asks in the terminal, and there is no non-interactive mode,
     because the UI "must not offer a one-sided or automatic confirmation path" (`SECURITY.md`).
5. **After pairing.** `connect.setup` creates the pair secret. The invite is single use and dies
   after 10 minutes. The phone opens the new device's permissions with everything off.

### 6.7 Where it runs, how it deploys, what it stores

| Item | As built |
| --- | --- |
| Image | `server/rendezvous/Dockerfile`: a static binary and its settings file on `scratch`, run as user 65534. One replica. |
| Address | `connect.roundrobin.in`, not behind a proxy that closes idle WebSockets: a 100 s limit ([example](https://websocket.org/guides/infrastructure/cloudflare/)) would force phones to send keep-alives every 45 s. |
| Kept in memory only | Presence (which socket holds which rendezvous ID), client IP addresses, pending sessions, rate-limit counters |
| Kept on disk | One state file: the Cloudflare credentials still out, so the budget in section 9.4 survives a restart. No database, and never device names, device IDs or sealed bodies. |
| Health | `/health` (static), `/health/ready`, `/v1/status` (relays, usage and counters; keep it private) |
| Settings | One file, [`bridgey-rendezvous.toml`](../server/rendezvous/bridgey-rendezvous.toml): relays, caps, penalties and limits. Only secrets come from the environment: a TURN secret per coturn relay, the Cloudflare TURN key (`CF_TURN_KEY_ID`, `CF_TURN_API_TOKEN`) and usage reading (`CF_ACCOUNT_ID`, `CF_ANALYTICS_TOKEN`). |

Running it: [connect-anywhere-deploy.md](connect-anywhere-deploy.md).

### 6.8 When the control service is down

LAN and private-network routes keep working, because direct dials need no control service.
Relayed sessions continue until their grant expires (at most 2 hours). New sessions away from the
local network fail with "Can't reach the device away from home right now". Devices retry presence
with backoff.

## 7. Stack choice

### 7.1 Requirements

1. Standard TURN for coturn and Cloudflare: UDP relaying to the peer, TCP or TLS on 443 from the
   client, IPv4-only relays at Cloudflare.
2. Hole punching, IPv6 included.
3. A reliable, encrypted, multi-stream transport with congestion and flow control for
   multi-gigabyte files.
4. Path changes without dropping the session.
5. One implementation for Android, macOS and Linux servers, later Windows.
6. Rust, so it becomes the v2 core.
7. A small binary.

### 7.2 Options

| Option | NAT traversal and TURN | Data transport | Platforms and size | Verdict |
| --- | --- | --- | --- | --- |
| WebRTC data channels, native libwebrtc | Mature, TURN over TLS included | SCTP over DTLS. RFC 8831 says senders "SHOULD limit the maximum message size to 16 KB"; dcSCTP defaults are a 256 KiB message and 1,191-byte packets ([dcSCTP options](https://webrtc.googlesource.com/src/+/refs/heads/main/net/dcsctp/public/dcsctp_options.h)) | Google stopped prebuilt Android and iOS libraries in 2020 ([announcement](https://groups.google.com/g/discuss-webrtc/c/Ozvbd0p7Q1Y/m/M4WN2cRKCwAJ)); community AARs are 11.5 to 12.3 MB per arm64 ABI; the CLI would need another stack | Two stacks, heavy, and SCTP is not built for multi-gigabyte files |
| webrtc-rs `webrtc`/`rtc` 0.21 (Rust) | Sans-IO `rtc-ice` and `rtc-turn`. The async wrapper skips `turns:` and TCP TURN URLs ([source](https://github.com/webrtc-rs/webrtc/blob/v0.21.1/src/peer_connection/transport/turn_relayer.rs)) | SCTP. A 13 Mbit/s throughput issue ([#101](https://github.com/webrtc-rs/webrtc/issues/101)) was closed in 2026 after fixes | Rust everywhere | Pre-1.0 API churn, and no TURN over TLS in the wrapper today, which hotel Wi-Fi needs |
| str0m 0.24 (Rust, sans-IO) | Its ICE agent is standalone as [`is`](https://docs.rs/is) 0.11. It has no TURN client: the application supplies relay candidates | SCTP data channels, 128 KiB default send buffer | Rust | Good ICE, but the data channel layer is built for media servers |
| libdatachannel and libjuice (C, C++) | libjuice relays only over UDP; TCP and TLS TURN need libnice ([DOC.md](https://github.com/paullouisageneau/libdatachannel/blob/master/DOC.md)) | usrsctp | C and C++ build per platform; Rust bindings lag (datachannel-sys 0.23 vs libdatachannel 0.24.6) | Native build pain, not a Rust core |
| iroh 1.4 (Rust, QUIC via noq) | Own hole punching; its relay is a DERP-derived HTTPS relay, self-hostable, not TURN ([iroh-relay](https://github.com/n0-computer/iroh/blob/main/iroh-relay/src/lib.rs)) | QUIC multipath | Rust; Kotlin through uniffi, built from source | The most complete package, but it cannot use coturn or Cloudflare TURN (this pool), and its identities are Ed25519 while Android Keystore keys are P-256 |
| Keep the custom protocol over a byte stream through our own TCP or WebSocket relay | None: TCP hole punching is unreliable | TCP | Any | Every byte off the local network is relayed, and Cloudflare TURN is unusable (UDP only to peers, no RFC 6062) |
| **Recommended:** sans-IO ICE ([`rice-proto`](https://github.com/ystreet/librice) 0.4 with [`turn-client-proto`](https://docs.rs/turn-client-proto) 0.7) plus QUIC ([`quinn`](https://github.com/quinn-rs/quinn) 0.11) carrying the existing Bridgey frames | Standard TURN over UDP, TCP and TLS (rustls) | QUIC streams, Cubic congestion control, flow control, migration | One Rust core: UniFFI on Android and macOS, native in the CLI | Recommended |

Go's pion is the most mature stack outside browsers for ICE, TURN, DTLS and SCTP, but it would
split the v2 core across two languages.

### 7.3 Recommendation and why

**Recommendation: one Rust core with a sans-IO ICE agent plus TURN client (`rice-proto` and
`turn-client-proto`), QUIC from `quinn` 0.11, rustls with the ring provider, and the existing
Bridgey session on QUIC stream 0.**

- **The chosen relays.** It is the only option that uses coturn and Cloudflare TURN as
  decided, with TURN over TLS on 443 for hotel Wi-Fi.
- **Built for big files.** QUIC gives congestion control, per-stream flow control (backpressure),
  parallel streams without head-of-line blocking across files, encryption of every header, and
  connection migration for upgrades. That fits multi-gigabyte transfers, which data channels do not.
- **Minimal change.** The Bridgey protocol is untouched: frames and plugins stay; only the
  transcript string and the transport change.
- **One code base.** Android, macOS, the CLI and later Windows and Linux share it. It is the seed
  of the v2 core.
- **Easy to swap.** Sans-IO parts (no sockets or clocks inside) are easy to test with virtual
  networks and to replace. The fallback, if `rice-proto` fails the spike, is str0m's `is` agent
  plus `turn-client-proto`; the I/O layer stays the same.

Pins and spike exit criteria (phase 0):

- **Versions:** `quinn` 0.11.x. 0.12 changes the `AsyncUdpSocket` API, so the core wraps it.
  Also `rice-proto` 0.4.x, `turn-client-proto` 0.7.x, rustls 0.23.x with ring.
- **Connectivity:** QUIC over ICE over coturn and Cloudflare TURN (UDP and TLS on 443) between an
  arm64 Android phone and a Linux server.
- **Behaviour:** an ICE restart migrates QUIC without losing streams, and a 15-minute soak at
  50 Mbit/s holds.
- **Size:** the `.so` stays under 6 MB per ABI. The size is unmeasured; this is the budget.

### 7.4 How the pieces fit

- **One UDP socket per node.** Port 42458 on the apps (any free port if taken); the CLI uses an
  ephemeral port unless configured. STUN, TURN and QUIC share it, demultiplexed by the first byte
  ([RFC 9443](https://www.rfc-editor.org/rfc/rfc9443)):
  - 0 to 3 is STUN;
  - 64 to 79 is TURN ChannelData when it comes from the TURN server;
  - anything else is QUIC.

  This needs quinn's `grease_quic_bit` off: RFC 9443 says such endpoints "MUST NOT send the
  grease_quic_bit transport parameter", and quinn 0.11 turns it on by default.
- **Virtual addresses.** The core shows quinn one virtual address per ICE pair, through
  `new_with_abstract_socket` and `rebind_abstract`, so a switch of pair is a normal QUIC client
  migration with path validation and fresh congestion and MTU state. quinn servers accept client
  migration by default; the controlling side is the QUIC client, so it starts every migration.
- **Relay MTU.** Relay paths carry UDP payloads of at most 1,280 bytes (TURN ChannelData adds 4
  bytes). Direct paths use path MTU discovery from 1,200 up to 1,452. Black-hole detection is
  checked in the spike.

| quinn setting | Value |
| --- | --- |
| ALPN | `bridgey/1` |
| `keep_alive_interval` | 15 s on NATed paths, 25 s on LAN and VPN |
| `max_idle_timeout` | 45 s |
| `stream_receive_window` | 4 MiB |
| `receive_window`, `send_window` | 16 MiB each (covers 400 Mbit/s at 300 ms) |
| `max_concurrent_uni_streams` | 16 |
| Congestion controller | Cubic (the default; quinn's BBR is marked experimental) |
| `initial_mtu` | 1,200 |
| Migration | Server side on (default); client initiates |

### 7.5 Platform integration

| Platform | How |
| --- | --- |
| Android | `libbridgey_core.so` built with cargo-ndk for arm64-v8a (x86_64 only in debug builds, for the emulator). UniFFI Kotlin bindings; async functions become `suspend`. Callbacks: a Keystore signer (identity and node keys never leave the Keystore) and a storage adapter for MediaStore and Storage Access Framework. Runs inside the existing connection service process. |
| macOS | Static library in an xcframework (arm64 and x86_64 in this design; the published app is Apple silicon only), UniFFI Swift bindings, Keychain signer, `NWPathMonitor` feeding network changes. |
| CLI | The same crates, statically linked (musl on Linux). |
| Crypto | ring for P-256 ECDH and ECDSA (DER signatures, matching Android `SHA256withECDSA` and CryptoKit), HKDF, HMAC, AES-256-GCM and SHA-256; rustls on the ring provider. The Rust tests reuse `protocol/test-vectors/crypto-v1.properties`, so all three implementations agree byte for byte. |
| CI | `cargo test` and `cargo clippy -D warnings`; the Android and macOS jobs build the core for the apps. |

## 8. Large-file transfer (`transfer.v1`)

Version 1 of files (`files.v1`) stays for upstream peers. It is sequential, base64 inside JSON,
24 KiB chunks, no resume, 10 GiB maximum. `transfer.v1` is used when both peers advertise it.

### 8.1 Targets

| Path | Target |
| --- | --- |
| Same Wi-Fi (5 GHz), phone and Mac | At least 30 MB/s sustained; aim 60 MB/s |
| Direct over the internet | At least 90% of the slower of sender upload and receiver download, at up to 300 ms round trip and 1% loss |
| Own relay | Per-session cap 50 Mbit/s by default (6.25 MB/s), delivering at least 90% of the cap when the links allow |
| Cloudflare relay | At most 40 Mbit/s per session. Cloudflare documents drops above "50-100 Mbps" per allocation ([TURN overview](https://developers.cloudflare.com/realtime/turn/)) |
| Resume | Restarts within 3 s of reconnecting; re-sends at most 1 chunk per stream |
| Memory | At most 32 MiB of buffers per transfer on the phone |
| Size | Files up to 1 TiB; up to 100,000 entries per transfer |

### 8.2 Model

- **Chunks.** Files split into 1 MiB chunks (2^20 bytes); the last one is shorter.
  `H_i = SHA-256(chunk_i)`. ARMv8 has SHA-256 instructions, so hashing is not the bottleneck.
- **File root.**
  `root = SHA-256("bridgey-transfer-v1\0" ‖ u64be(size) ‖ u32be(chunkSize) ‖ H_0 ‖ ... ‖ H_{n-1})`.
  The receiver checks each chunk as it lands and keeps its hash. At the end it computes the root
  from stored hashes, with no second pass over the file.
- **Content addressing.** Chunks are addressed by their hashes. That is what a future
  store-and-forward needs: chunks become objects keyed by `H_i` (section 8.11).
- **Sender state.** For each outgoing transfer the sender keeps the source identity (URI or path,
  size, modification time) and the chunk hashes it has sent, so it never re-hashes on resume.

### 8.3 Control messages

These are encrypted session messages: `kind`, `sessionId`, `messageId` and AES-GCM `nonce` and
`ciphertext`, as today. The payload fields are:

| Message | Direction | Payload |
| --- | --- | --- |
| `xfer.offer` | Sender to receiver | `version` 1, `transferId` (UUIDv7), `kind` (`files` or `folder`), `rootName` (folder), `itemCount`, `totalBytes`, `chunkSize` 1048576, `pages`, first manifest page |
| `xfer.manifest` | Sender to receiver | `transferId`, `page`, `items` (up to 1,000): `i`, `path`, `size`, `mtime`, `mime`, `dir` |
| `xfer.accept` | Receiver to sender | `transferId`, `streams` (1 to 8), `destination` and `conflict` (defined by the folders spec, section 8.8) |
| `xfer.reject` | Receiver to sender | `transferId`, `reason` (`disabled`, `not_granted`, `too_large`, `no_space`, `declined`) |
| `xfer.have` | Receiver to sender | `transferId`, `files`: `[{i, ranges: [[from, to], ...]}]`, durable chunks only. Sent every 64 chunks or 1 s, and on resume. |
| `xfer.file.done` | Sender to receiver | `transferId`, `i`, `root` |
| `xfer.file.ok` | Receiver to sender | `transferId`, `i`, after verification and the atomic rename |
| `xfer.file.bad` | Receiver to sender | `transferId`, `i`, `chunks` to send again |
| `xfer.resume` | Sender to receiver | `transferId`, after any reconnect. The receiver answers `xfer.have`, or `xfer.unknown` if its partials are gone. |
| `xfer.changed` | Sender to receiver | `transferId`, `i`, `size`, `mtime`: the source changed, so that file starts again from zero |
| `xfer.pause`, `xfer.cancel` | Either way | `transferId`; both idempotent |
| `xfer.done`, `xfer.done.ack` | Sender, then receiver | `transferId` |

Paths in `xfer.manifest`:

- relative only, `/` separated, NFC-normalised;
- no empty, `.` or `..` components;
- no control characters, no backslashes;
- at most 255 bytes per component, 4,096 per path and 32 levels deep.

The receiver applies its own name rules on top: never overwrite, collision-safe names, as today.

### 8.4 Data streams

Data goes over QUIC unidirectional streams from sender to receiver, encrypted by QUIC (section 5.3).

```text
stream header (24 bytes): "BXT1" | transferId (16, UUID bytes) | streamNo (u16 BE) | flags (u16 BE, 0)
record (45-byte header):  type (u8, 1 = chunk) | fileIndex (u32 BE) | chunkIndex (u32 BE)
                          | length (u32 BE, at most chunkSize) | sha256 (32) | payload (length bytes)
```

If a record's hash does not match its payload, the receiver stops that stream (`STOP_SENDING`, code
`0x10 bad_chunk`) and lists the chunk in `xfer.file.bad`. Small files share one stream back to
back, so a folder of 10,000 photos does not open 10,000 streams.

### 8.5 Parallel streams and backpressure

- **Streams.** 4 by default, 8 on LAN; the receiver picks the number in `xfer.accept`. Chunks are
  handed out from one shared queue, so a fast stream takes more.
- **Why parallel.** Disk reads, hashing and writes overlap across cores. All streams share one
  QUIC congestion controller, so this never takes an unfair share of the network.
- **Backpressure** works end to end with no extra messages:
  - the sender reads at most 2 chunks ahead per stream;
  - the receiver queues at most 4 chunks per stream for writing, and reads from QUIC only while
    there is room in that queue;
  - QUIC flow control (4 MiB per stream, 16 MiB per connection) then slows the sender.
- **Memory.** At most 4 streams × (2 + 4) chunks × 1 MiB = 24 MiB per transfer on the phone,
  under the 32 MiB target.

### 8.6 Resume

The receiver writes chunks in place at their offsets. The rule is "data first, state second":

1. Every 64 chunks or 1 s, the receiver flushes the data file (`fsync`).
2. Then it writes a state file: a bitmap of verified chunks and their hashes. For a 50 GB file
   that is 51,200 × 32 bytes, about 1.6 MB.
3. Only then does it send `xfer.have`.

After a crash, the bitmap never claims more than is on disk.

- **Reconnect.** The sender sends `xfer.resume`; the receiver answers `xfer.have`; the sender
  skips what is acknowledged. The sender spot-checks: it re-hashes the last acknowledged chunk and
  compares it with its stored hash.
- **App restart.** Transfers are persistent on both sides and resume automatically on the next
  session with that peer, on any route.
- **Source changed.** If size or modification time differ from the offer, the sender sends
  `xfer.changed` and starts that file again from zero. The root check catches everything else.
- **Partials** are kept for 7 days, or until the transfer is cancelled. They may use at most 20%
  of free space; above that, the oldest are dropped first.

### 8.7 Storage per platform

| Platform | Partial file | Final step |
| --- | --- | --- |
| Android, `Download/Bridgey` | MediaStore entry with `IS_PENDING=1`, opened `"rw"`, random-access writes | Clear `IS_PENDING` after the root check |
| Android, granted folder (folders spec) | Storage Access Framework document named `<name>.bridgey-part`, opened `"rw"` | Rename. If the provider cannot do random access in `"rw"`, fall back to one in-order stream. |
| macOS | `<name>.bridgey-part` beside the target (as today) | Atomic rename |
| CLI | `<name>.bridgey-part` in the inbox | Atomic rename |

State files live in app-private, no-backup storage.

### 8.8 Folders

The folders design is in [folders-and-settings-sync.md](folders-and-settings-sync.md) and came after this one. The
decisions this section follows:

- **Where it lands.** Three destination modes. The default is "choose on the Mac while sending"
  among the phone's granted folders; the others are "phone asks each time" and "fixed default
  folder".
- **Existing folder.** Bridgey asks each time: Merge keeping both, Replace files, or Save as new
  folder.
- **No broad storage permission.** Only folders granted once through Android's folder picker.

`transfer.v1` carries the folder structure (`path` and `dir` entries, empty folders included) and
the bytes. The folders spec owns `destination` and `conflict` in `xfer.accept` and any messages
for browsing granted folders. If it defines its own manifest, this spec adopts it; the fields in
section 8.3 are the minimum needed.

### 8.9 Android background

- **Foreground service.** Transfers run inside the existing connection service. It is a
  foreground service of type `connectedDevice` (`AndroidManifest.xml`), and
  `CHANGE_WIFI_MULTICAST_STATE` already meets that type's runtime prerequisite
  ([service types](https://developer.android.com/develop/background-work/services/fgs/service-types)).
  `connectedDevice` has no daily time limit.
- **No `dataSync`.** On Android 15 and later it is limited to "a total of 6 hours in a 24-hour
  period" ([timeout](https://developer.android.com/develop/background-work/services/fgs/timeout)),
  which a 50 GB transfer on mobile data could exceed.
- **When the service is off** (the user chose "Turn off Bridgey" and then shares a file):
  - Android 14 and later: a user-initiated data transfer job, `setUserInitiated(true)`,
    `RUN_USER_INITIATED_JOBS`, `setEstimatedNetworkBytes`, and a progress notification through
    `setNotification`
    ([UIDT](https://developer.android.com/develop/background-work/background-tasks/uidt)). It must
    be scheduled while the app is visible, which a share action is. Google recommends it over
    `dataSync` for user-requested transfers.
  - Android 8 to 13: start the connection service for the transfer.
- **Doze.** It suspends network access for normal apps
  ([Doze](https://developer.android.com/training/monitoring-device-state/doze-standby)). Processes
  in the foreground-service state keep network access in Doze
  (`NetworkPolicyManager.isProcStateAllowedWhileIdleOrPowerSaveMode` in AOSP; not stated in the
  developer docs). Low Power Standby, on some Android 14+ devices, allows only top apps, so
  screen-off transfers can stall there. This must be tested.
- **Locks.** A partial wake lock is held only while bytes flow and released after 30 s idle. On
  LAN a `WifiLock` in low-latency mode keeps throughput up. Both need `WAKE_LOCK`, a new manifest
  permission.
- **Network changes** come from `registerDefaultNetworkCallback` (section 4.6). Transfers stay on
  the default network; there is no binding to mobile data while on Wi-Fi.
- **OEM battery managers** (OnePlus OxygenOS among them) may still kill the service. A killed
  transfer resumes on restart (section 8.6). It is tested on the OnePlus 11.

### 8.10 macOS background

The Mac app holds `ProcessInfo.beginActivity(options: .userInitiated)` during transfers, so App
Nap does not throttle them. Sleep ends the session and wake resumes it: the network change starts
an ICE restart, and the transfer resumes.

### 8.11 Later: store-and-forward and the gallery

**Store-and-forward** ("deliver later when the device comes online") is out of scope. The design stays compatible:

- chunks are content-addressed;
- the root hash authenticates a whole file;
- `connect.setup` can later add a static key agreement key so a sender can encrypt to an offline
  device.

**The gallery manager** moved to v2 and needs its own performance research. What it will need
from this layer:

- a content-addressed thumbnail cache (thumbnails keyed by source hash and size);
- prefetch of the next screen;
- small request and response messages on their own QUIC streams, so a thumbnail never queues
  behind a bulk chunk;
- a preference for the lowest-latency route.

## 9. Relay pool

Deploy details: [connect-anywhere-deploy.md](connect-anywhere-deploy.md).

### 9.1 Members

| Relay | What | Location | Limits |
| --- | --- | --- | --- |
| `cf` | Cloudflare Realtime TURN, first for clients that can use it | Anycast, the nearest Cloudflare location | Free tier only: soft 800 GB, hard 950 GB over the last 31 days; 40 Mbit/s per allocation, paced by the client |
| `bom` | coturn, the backup, and the only relay for older clients | Mumbai | 50 Mbit/s per session; totals set on the host |

Two more coturn relays, in Singapore and France, ran until 27 November 2026.

### 9.2 Allowance accounting

Cloudflare usage is counted by the control service (section 9.4). A coturn relay has fixed rate and allocation limits
and no per-cycle accounting. A per-host relay agent that counts traffic and closes the relay at a hard cap was
designed and not built.

### 9.3 Selection policy

When a `relay.request` arrives, the control service picks one relay for both sides of the session. A node's own
(warm) relay, asked for with `relay.warm`, is picked the same way.

**Cloudflare first (2026-11-24).** Built:

| Cloudflare state | A client with `relay.cloudflare` (for a session: every node on it) | Any other client |
| --- | --- | --- |
| Usage under the soft cap (800 GB), a reading under an hour old, no recent failed mint | Cloudflare | Own pool |
| Between the soft and hard caps | Own pool; Cloudflare only when no own relay can take it | Own pool |
| At or above the hard cap (950 GB), no fresh reading, a failed mint in the last 1 to 15 minutes (doubling), or `exclude` lists `cf` | Own pool | Own pool |

A claim reuses the session's relay, except that a client without the capability never gets Cloudflare (it gets the
own pool). When a mint fails the grant goes to the own pool and the session's claim follows it there. In the own pool the
control service picks the lowest round trip plus penalty among the coturn relays with a secret.
There is no country table and no GeoIP.

**Stickiness and failover:**

- A session keeps its relay until the relay fails.
- On failure the client asks for another relay with `exclude` listing the failed one, and the session is raced again.

### 9.4 Cloudflare Realtime TURN

**What it offers** ([TURN overview](https://developers.cloudflare.com/realtime/turn/)):

| Protocol | Address |
| --- | --- |
| STUN over UDP | `stun.cloudflare.com:3478` |
| TURN over UDP | 3478, or 443 |
| TURN over TCP | 3478, or 80 |
| TURN over TLS | 5349, or 443 |

Relaying to the peer is UDP only, IPv4 only.

**Credentials.** The control service calls
`POST https://rtc.live.cloudflare.com/v1/turn/keys/{keyId}/credentials/generate-ice-servers` with
`{"ttl":7200}` ([credentials](https://developers.cloudflare.com/realtime/turn/generate-credentials/)), or the warm
lifetime (6 hours; 12 until 2026-11-27) for a node's own relay. The maximum lifetime is 48 hours. A grant ends early through
`.../credentials/{username}/revoke`: since the 1.0 security review the service keeps every credential it minted
until it expires and revokes those the usage no longer leaves room for (below). The answer lists a STUN entry and a TURN entry with
`turn:...:3478?transport=udp`, `turn:...:3478?transport=tcp`, `turns:...:5349?transport=tcp`,
`turn:...:443?transport=udp`, `turn:...:80?transport=tcp` and `turns:...:443?transport=tcp`; grants carry the UDP
3478 and TLS 443 ones (the relay's `urls` in the settings file). The service keeps each node's current warm
credential in memory, so that node alone can take it back after a crash (the reclaim, as on coturn). It talks to the
API with its own small HTTPS client and the Web PKI roots built in, so the image stays `scratch`.

**Usage and the cap.** Every 15 minutes (every minute past the soft cap; 2 after a failed read) the service asks Cloudflare's
GraphQL API (`https://api.cloudflare.com/client/v4/graphql`, token with Account Analytics Read on the account) for
the sum of `egressBytes` in `callsTurnUsageAdaptiveGroups` and `callsUsageAdaptiveGroups` (the SFU shares the free
tier) since the start of the window. The window is the last 31 days (`cycle_day = 0`), which covers any billing
month whatever day it starts; once the billing day is confirmed, `cycle_day` sets it. Both datasets allow 32 days.
GB here is 10^9 bytes. No reading under an hour old means no Cloudflare grants. `/v1/status` shows the reading, the
tier and the last mint error.

**The budget ([security review 1.0](security-review-1.0.md)).** The tier alone did not hold the cap: anyone can sign in with a new node key and
get a warm Cloudflare credential, and a credential keeps working until it expires, after usage has crossed the hard
cap too. So the service counts every credential out (minted, not expired, revocation not confirmed) and mints another
only while all of them, each at `budget_kbps` (40 Mbit/s, the pace clients keep to) until the next reading plus `budget_extra_s` (5 minutes: the analytics delay, about 30 seconds, and the time an
allocation takes to stop once its credential is revoked), would still stay under `hard_gb`. Past the soft cap usage is
read every minute. At every reading the warm credentials a node has replaced (its newest is another one) with more
than an hour left are revoked whatever the budget: an app restart left them unused. With a fresh reading the
credentials beyond the budget follow: other replaced ones, then session credentials, and a node's current warm
credential only if the budget still has no room, since sessions ride on it, the newest first within each; at the hard
cap all of them. A stale reading stops minting and revokes nothing more. Each address (an IPv4 address or an IPv6 /64) gets at most `mints_per_ip_hour` (30) Cloudflare
credentials an hour. Over the budget or the address limit a grant goes to the own pool. With nothing used the budget is
158 credentials; at 400 GB, 91; past the soft cap it shrinks towards zero. The list is kept in `state_file` across
restarts (a volume keeps it across deploys); without it a start assumes the budget's worth is out, expiring evenly over
the warm lifetime. Cloudflare does not limit allocations per credential, so a client that opens several can carry more
than the budget assumes; the minute readings and the revocations stop it within the hard cap's 50 GB margin. In the
core, an allocation whose refresh fails is dropped and the node allocates again with the same credentials; only when
the relay refuses them does it ask for warm credentials on another relay. `/v1/status` shows `credentialsOut` and `budget`.

**Billing direction.** Cloudflare bills "data sent from the Cloudflare edge to the TURN client";
traffic from the relay to a peer that is not a TURN client is "not part of billing"
([FAQ](https://developers.cloudflare.com/realtime/turn/faq/)). If only the sending device holds the
Cloudflare allocation, the bulk direction goes from Cloudflare to the peer, and only the reverse
acknowledgements are billed. The caps do not count on this: billing rules can change.

**Limits:**

- Cloudflare drops packets above about "50-100 Mbps" or "5-10 kpps" per allocation, so sessions
  are paced at 40 Mbit/s.
- It "denies CreatePermission or ChannelBind requests if private IP ranges ... are used", and (seen on
  2026-11-24) a permission for its own anycast address, with a 403 for the whole request. On a Cloudflare
  allocation the core therefore asks only for public peer addresses and leaves Cloudflare's own out of the pool
  permissions; on the own pool it asks as before.

**Working without Cloudflare.** Removing the TURN key from the environment, or `enabled = false` on the `cf` relay,
sends every client back to the own pool.

**One account.** The service uses a single Cloudflare account. Splitting traffic over several accounts to multiply the
free tier would breach Cloudflare's terms ([Self-Serve Subscription Agreement](https://www.cloudflare.com/terms/),
section 2.2.1). A self-hoster can use their own TURN key.

### 9.5 Relay credentials

coturn uses the TURN REST style ([draft-uberti-behave-turn-rest-00](https://datatracker.ietf.org/doc/html/draft-uberti-behave-turn-rest-00);
coturn `use-auth-secret`):

```text
username   = "<expiry unix seconds>:<first 8 chars of sid>.<side>"    e.g. "1761407200:q7Lw0d3x.0"
credential = base64(HMAC-SHA1(static-auth-secret of that relay, username))
```

- **Secrets.** Each relay has its own `static-auth-secret`, known only to the control service and
  that relay. It is rotated yearly; grants are short, so a
  rotation is a coturn restart of a few seconds after the control service switches.
- **Lifetime.** Grants last 2 hours for both coturn and Cloudflare, and clients renew at 90
  minutes. One grant can move at most 45 GB (2 h at 50 Mbit/s), which bounds abuse per grant. If
  the control service is down, relayed sessions end within 2 hours.
- **Identity.** The username carries no device identity. Logs and dashboards see a session prefix
  and a side.

### 9.6 Abuse limits

| Limit | Default (config) |
| --- | --- |
| Concurrent relay sessions and relayed bytes per node | Designed (4 sessions; 50 GB a day, 300 GB per 30 days), not built |
| Relay grants per node | 120 an hour |
| Per-session bandwidth | 50 Mbit/s each direction on own relays (`max-bps=6250000`); 40 Mbit/s on Cloudflare |
| Relay totals (`bps-capacity`) and allocations (`total-quota`) | Set per relay host ([connect-anywhere-deploy.md](connect-anywhere-deploy.md#3-the-relays)); `user-quota` 2 per username |
| Proof of work | Off (`pow_bits`) |

### 9.7 coturn configuration

coturn 4.18.0 (2026-09-08), image `coturn/coturn:4.18.0` pinned by digest. Host networking, as
coturn recommends for large port ranges
([docker README](https://github.com/coturn/coturn/blob/4.18.0/docker/coturn/README.md)). The design's settings are
below; what runs is [`turnserver.conf.template`](../server/relay/turnserver.conf.template), which has no TLS listener
and no Prometheus:

```text
listening-port=3478
tls-listening-port=5349
listening-ip=<private address>
relay-ip=<private address>
external-ip=<public address>/<private address>
min-port=50000
max-port=59999
realm=bridgey
use-auth-secret
static-auth-secret=<rendered from the environment into a tmpfs at start>
fingerprint
no-multicast-peers
no-tcp-relay
no-tlsv1_2
cert=/var/lib/bridgey-relay/tls/relay.pem
pkey=/var/lib/bridgey-relay/tls/relay.key
user-quota=2
total-quota=2000
max-bps=6250000
bps-capacity=125000000
max-allocate-lifetime=3600
stale-nonce=600
prometheus
prometheus-port=9641
log-file=stdout
simple-log
denied-peer-ip=0.0.0.0-0.255.255.255
denied-peer-ip=10.0.0.0-10.255.255.255
denied-peer-ip=100.64.0.0-100.127.255.255
denied-peer-ip=127.0.0.0-127.255.255.255
denied-peer-ip=169.254.0.0-169.254.255.255
denied-peer-ip=172.16.0.0-172.31.255.255
denied-peer-ip=192.0.0.0-192.0.0.255
denied-peer-ip=192.168.0.0-192.168.255.255
denied-peer-ip=198.18.0.0-198.19.255.255
denied-peer-ip=::1
denied-peer-ip=fc00::-fdff:ffff:ffff:ffff:ffff:ffff:ffff:ffff
denied-peer-ip=fe80::-febf:ffff:ffff:ffff:ffff:ffff:ffff:ffff
```

What these settings mean:

- `no-tlsv1_2` makes TLS 1.3 the minimum. In 4.18.0 the TLS 1.2 default is turned off this way;
  `no-tlsv1` and `no-cli` no longer exist ([release notes](https://github.com/coturn/coturn/releases/tag/4.18.0)).
- The admin CLI is off by default.
- Prometheus listens on localhost only (`--prometheus-address=127.0.0.1`).
- The TLS key is self-signed: the relay agent creates it on first start and reports its SPKI hash,
  which grants carry as `spki`. No certificate authority or renewal is needed, because clients pin it.
- `denied-peer-ip` blocks private, carrier-NAT, tailnet (100.64.0.0/10) and Docker
  (172.16.0.0/12) ranges, so nobody can use the relay to reach internal networks.

The compose file is [`server/relay/compose.yml`](../server/relay/compose.yml).

### 9.8 Ports and firewalls

| Host | Open to the internet | Notes |
| --- | --- | --- |
| A coturn relay | 3478/udp and the relay range, 61000-62999/udp by default | The range stays above Linux's ephemeral ports. TURN cannot pass an HTTP proxy, so its DNS record must be DNS-only. Add the [relay host firewall rule](connect-anywhere-deploy.md#3-the-relays) |
| The control service | 443/tcp, behind a reverse proxy | |
| Servers running a CLI node | 42458/udp, optional | Lets phones behind hard NAT reach the server directly; otherwise sessions use a relay ([agent-cli.md](agent-cli.md#network)) |

## 12. Onboarding and UX

### 12.1 Turning it on

- **Onboarding** gains a step: "Reach your devices away from home?" It explains, in plain words:
  devices connect directly when they can, or through a Round Robin relay that sees only encrypted
  data; no account; it can be turned off at any time. Then it runs the network check.
- **Settings.** "Away from home" sits in the "Devices and permissions" section. It holds the
  switch, "Check this network", "Large transfers on mobile data" (Ask above 500 MB, Allow, or
  Wi-Fi only) and "Reset away-from-home identity".
- **Device page.**
  - A route chip shows the route in use: "Same Wi-Fi", "Private network", "Direct", or
    "Relay (Mumbai)".
  - Tapping it shows the round trip, the current speed and when Bridgey last tried to upgrade.
- **Transfers** say "Paused, will resume" when the connection drops.
- **First relayed transfer.** A one-time notice: "This transfer goes through a Round Robin relay.
  The relay only sees encrypted data and may be slower than a direct connection."

### 12.2 Check this network

Run during onboarding and from Settings; it takes up to 5 s.

| Test | How |
| --- | --- |
| UDP works | STUN binding to the nearest own relay and to `stun.cloudflare.com:3478` |
| NAT mapping | Same mapped port from both servers means an easy NAT; different ports mean a hard one |
| IPv6 | A global IPv6 address |
| Relay over TLS | TCP and TLS reachability of 443 (Cloudflare) and 5349 (own) |
| Path to a paired device | If one is online, a full connect, then the route that won |
| VPN present | A Tailscale or other VPN interface |

Results in plain words:

| Result | Shown when |
| --- | --- |
| "Direct connections work on this network." | Easy NAT, or IPv6 works, or a paired device connected directly |
| "Direct connections may work. Bridgey will try, and use a relay if needed." | Hard NAT on this side, other side unknown |
| "This network blocks direct connections; transfers will use a relay and may be slower." | UDP blocked, or hard NAT with no IPv6 |

Simple fixes, shown only when they apply:

- "Turn on IPv6 on your router": Wi-Fi has no IPv6 but mobile data does.
- "Turn on UPnP or NAT-PMP on your router": a hard home NAT.
- "Tailscale is on. Bridgey will use it when your other device has it too."

The result is cached per network for 7 days, keyed by the network fingerprint of section 4.5
hashed with a local key. It decides route order without probing every time (section 4.3).

The control service gets at most the NAT class as one word (`open`, `easy`, `hard`, `udp_blocked`),
and only if anonymous reports are on. Nothing else about the network leaves the device.

## 13. Upstream angle

Upstream's roadmap lists "Optional end-to-end encrypted relay without making accounts or cloud
service mandatory", "End-to-end encrypted off-LAN relay with direct connections preferred",
"Resume verified transfers after network interruption or application restart", "Resumable
content-addressed transfers with end-to-end integrity verification", "QR-assisted pairing", "One-time
remote permissions, including grants limited to a single session or time window" and "A private
per-device audit log" ([upstream README](https://github.com/singeol/bridgey#readme)). The architecture document already says
"QUIC can be introduced later without changing plugin message contracts". This design keeps to that.

How it stays upstream-friendly:

- **Unbranded names everywhere:** ALPN `bridgey/1`; capabilities `connect.v1`, `transfer.v1` and
  `agent.v1`; labels `bridgey-*-v1`; no "rr" in any wire string.
- **Edition values in one file.** `rr-edition.properties` gains
  `CONNECT_CONTROL_URL=wss://connect.roundrobin.in/v1/ws`. An upstream build ships with no control
  service. LAN and private-network routes still work, and direct and relay routes start working
  once a user enters a self-hosted URL.
- **Self-hostable.** `server/` holds the control service's image and settings and the coturn compose file, all MIT.
  Cloudflare is just one optional provider entry.
- **Optional** and off by default upstream; nothing in a LAN-only setup changes.

What to offer upstream, in this order:

1. The protocol draft as a discussion issue.
2. The QUIC tunnel with the channel-binding transcript, as an optional transport.
3. `transfer.v1`.
4. The rendezvous and relay compose files for self-hosters.
5. Time-window grants and the audit log.

Risk: upstream may not want a Rust library inside its Kotlin and Swift apps. The protocol can be
implemented natively (Network.framework has QUIC on macOS 12 and later); the Rust core is offered,
not required.

## 15. Risks

| Risk | Impact | Mitigation |
| --- | --- | --- |
| Indian CGNAT mostly hard, so more relaying than assumed | Bandwidth use and cost | IPv6 first; port mapping on home routers (phase 2 stretch); 60% sensitivity row in the cost table; caps |
| Jio's aggressive UDP timeouts | Drops, battery | 15 s keep-alives only while a session is active; 5-minute idle close |
| Battery cost of presence and keep-alives | Users switch it off | Adaptive keep-alive; measured exit criterion; FCM or UnifiedPush wake-ups considered later |
| Cloudflare becomes unavailable to the service | No first relay | Cloudflare sits behind a provider interface; every client can use the own pool |
| A relay host runs over its traffic allowance | Throttling or a bill | `bps-capacity` and `total-quota` per host; hard caps on Cloudflare |
| Rust core inside both apps (UniFFI, async, JNI, size, CI time) | Delays P1 | P0 spike measures; transport-only core first; existing LAN TCP stays as fallback |
| Library maturity (`rice-proto` 0.4 with "initial TURN support"; quinn 0.12 API change) | Rework | Sans-IO lets us swap ICE crates; wrap quinn's socket trait; pin versions |
| UDP blocked (hotels, offices) | No direct route | TURN over TLS on 443 through Cloudflare |
| Abuse of an open-source app's free relays | Allowance used up | Node keys, proof of work, per-node caps, hard caps |
| Control service is a single point for off-LAN reachability | No new remote sessions while it is down | LAN and VPN routes keep working; relayed sessions survive up to 2 h |
| New attack surface (UDP listener, signalling, QUIC parsing) | Security | Limits before parsing, QUIC Retry, fuzzing, security review before release |
| macOS firewall prompt for an ad-hoc-signed app listening on UDP | Confusing first run | Test on more than one Mac; the existing local network permission flow |
| Upstream declines | The edition diverges | Keep it optional and unbranded; edition-only until accepted |

## 16. Testing on real devices and networks

Unit and simulation tests come first: sans-IO ICE with virtual NAT types (easy, hard, UDP blocked,
IPv6 firewall), QUIC migration, resume with killed processes, and protocol fuzzing. Then the
real-world matrix, which needs a phone, two Macs, a second SIM or
hotspot and a few public networks:

| Case | Expected |
| --- | --- |
| Phone on Jio 5G, Mac on home broadband (JioFiber or Airtel) | Direct over IPv6 where possible; otherwise relay `bom` |
| Phone on Airtel 4G, Mac on a hotspot from another phone (CGNAT on both sides) | Relay, with one allocation where possible |
| Hotel, airport or cafe Wi-Fi with a captive portal and UDP blocked | TURN over TLS on 443 (Cloudflare) |
| Office Wi-Fi | Direct or relay; record the NAT class |
| Tailscale on both, phone VPN on | Private network route with no control service |
| Walk out of home mid-transfer (Wi-Fi to mobile), then come back | Resumes on direct or relay, then upgrades to LAN within 60 s |
| Airplane mode for 2 minutes; app killed; phone rebooted; Mac sleep and wake | Each resumes the transfer with at most 1 chunk per stream re-sent |
| Screen off for 1 hour with presence on; 24 hours of normal use | Battery Historian under 2% a day for presence; transfers continue under Doze |
| CLI on servers in France and Mumbai, phone on Jio | `ask` round trip; direct path to the public server |
| Stop the relay in use mid-transfer | Moves to another relay within 10 s; transfer continues |
| 20 GB file and a folder of 10,000 small files, both directions | Throughput targets of section 8.1 |
| An upstream Bridgey client | Today's LAN TCP, unchanged |

## 18. Sources

Read 2026-10-25 unless dated:

| Topic | Sources |
| --- | --- |
| T3 Connect | [remote access](https://github.com/pingdotgg/t3code/blob/main/docs/user/remote-access.md) |
| Cloudflare Realtime TURN | [overview](https://developers.cloudflare.com/realtime/turn/), [FAQ](https://developers.cloudflare.com/realtime/turn/faq/), [credentials](https://developers.cloudflare.com/realtime/turn/generate-credentials/), [analytics](https://developers.cloudflare.com/realtime/turn/analytics/), [RFC matrix](https://developers.cloudflare.com/realtime/turn/rfc-matrix/), [what is TURN](https://developers.cloudflare.com/realtime/turn/what-is-turn/), [pricing](https://developers.cloudflare.com/realtime/sfu/platform/pricing/) |
| Cloudflare terms | [Self-Serve Subscription Agreement](https://www.cloudflare.com/terms/) |
| Other Cloudflare | [R2 pricing](https://developers.cloudflare.com/r2/pricing/) |
| coturn | [repository](https://github.com/coturn/coturn), [4.18.0 release](https://github.com/coturn/coturn/releases/tag/4.18.0), [turnserver.conf](https://github.com/coturn/coturn/blob/4.18.0/examples/etc/turnserver.conf), [docker](https://github.com/coturn/coturn/blob/4.18.0/docker/coturn/README.md) |
| Standards | [RFC 8445](https://www.rfc-editor.org/rfc/rfc8445), [RFC 8489](https://www.rfc-editor.org/rfc/rfc8489), [RFC 8656](https://www.rfc-editor.org/rfc/rfc8656), [RFC 6062](https://www.rfc-editor.org/rfc/rfc6062), [RFC 9000](https://www.rfc-editor.org/rfc/rfc9000), [RFC 9001](https://www.rfc-editor.org/rfc/rfc9001), [RFC 9443](https://www.rfc-editor.org/rfc/rfc9443), [RFC 8446](https://www.rfc-editor.org/rfc/rfc8446), [RFC 9266](https://www.rfc-editor.org/rfc/rfc9266), [RFC 8838](https://www.rfc-editor.org/rfc/rfc8838), [RFC 6887](https://www.rfc-editor.org/rfc/rfc6887), [RFC 8831](https://www.rfc-editor.org/rfc/rfc8831), [TURN REST draft](https://datatracker.ietf.org/doc/html/draft-uberti-behave-turn-rest-00) |
| Libraries | [quinn](https://github.com/quinn-rs/quinn), [librice and rice-proto](https://github.com/ystreet/librice), [turn-client-proto](https://docs.rs/turn-client-proto), [str0m](https://github.com/algesten/str0m), [is](https://docs.rs/is), [webrtc-rs](https://github.com/webrtc-rs/webrtc), [libjuice](https://github.com/paullouisageneau/libjuice), [libdatachannel](https://github.com/paullouisageneau/libdatachannel), [iroh 1.0](https://www.iroh.computer/blog/v1), [iroh hole punching](https://docs.iroh.computer/concepts/holepunching), [noq](https://github.com/n0-computer/noq) |
| WebRTC | [prebuilt libraries discontinued](https://groups.google.com/g/discuss-webrtc/c/Ozvbd0p7Q1Y/m/M4WN2cRKCwAJ), [dcSCTP options](https://webrtc.googlesource.com/src/+/refs/heads/main/net/dcsctp/public/dcsctp_options.h), [MDN data channels](https://developer.mozilla.org/en-US/docs/Web/API/WebRTC_API/Using_data_channels), [Apple NWProtocolQUIC](https://developer.apple.com/documentation/network/nwprotocolquic) |
| Android | [FGS timeout](https://developer.android.com/develop/background-work/services/fgs/timeout), [FGS types](https://developer.android.com/develop/background-work/services/fgs/service-types), [UIDT](https://developer.android.com/develop/background-work/background-tasks/uidt), [Doze](https://developer.android.com/training/monitoring-device-state/doze-standby), [background start limits](https://developer.android.com/develop/background-work/services/fgs/restrictions-bg-start), [ConnectivityManager](https://developer.android.com/reference/android/net/ConnectivityManager) |
| Networks | [Google IPv6](https://www.google.com/intl/en/ipv6/statistics.html), [APNIC India](https://stats.labs.apnic.net/ipv6/IN), [Tailscale NAT traversal](https://tailscale.com/blog/how-nat-traversal-works), [Tailscale Peer Relays (India CGNAT)](https://tailscale.com/blog/peer-relays-international-networks), [Tailscale 100.x](https://tailscale.com/kb/1015/100.x-addresses), [Tailscale IPv6](https://tailscale.com/kb/1033/ip-and-dns-addresses) |
