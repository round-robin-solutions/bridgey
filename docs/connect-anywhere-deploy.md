# Connect anywhere: running the servers

The published apps use Round Robin's control service at `connect.roundrobin.in`, with Cloudflare's TURN service as the
first relay and one coturn relay as the backup. This page is for anyone who wants to run their own. Design:
[connect-anywhere.md](connect-anywhere.md).

You need a control service and at least one relay. Apps read the control service's address when they are built:
`CONNECT_CONTROL_URL` in `rr-edition.properties`. Empty means the setting says "not available".

## 1. Secrets

One TURN secret per coturn relay, in lowercase hex so the relay's entrypoint can render it safely:

```bash
umask 077
openssl rand -hex 32 > turn-secret
```

The control service gets every relay's secret, under the name in that relay's `secret_env` in
`server/rendezvous/bridgey-rendezvous.toml`. Each relay gets only its own, as `TURN_SECRET`. To rotate one, change the
control service first, then restart the relay. Grants last 2 hours.

## 2. The control service

- **Image:** `server/rendezvous/Dockerfile`, with the repository root as the context. It needs BuildKit. The build
  cross-compiles a static binary for `linux/arm64` or `linux/amd64`; the runtime image is `scratch` with the binary and
  the settings file, run as user 65534.

  ```bash
  docker buildx build --platform linux/amd64 -f server/rendezvous/Dockerfile -t bridgey-rendezvous .
  ```

- **Settings:** `server/rendezvous/bridgey-rendezvous.toml`, built into the image: limits, relays and `public_host`.
  Change `public_host` to the name your clients connect to, because clients sign it, and replace the `[[relays]]`
  entries with your own.
- **State:** mount a volume at `/var/lib/bridgey-rendezvous`. A named volume takes the image folder's owner, so the
  service can write there; a bind mount needs the owner set to 65534. The file holds which Cloudflare credentials are
  out. Without it, a start assumes the whole budget is out, and Cloudflare grants return gradually over 6 hours.
  Presence and rate limits are in memory.
- **Run one instance.** Two would not share presence. If the port is published on the host, stop the old container before
  starting the new one. Clients reconnect by themselves.
- **Health:** `/health` and `/health/ready`, or `/bridgey-rendezvous --health` inside the container.
- **Reverse proxy:** serve `/v1/ws` as a WebSocket over TLS, with read and send timeouts of 900 s or more, and pass the
  client's address in `X-Real-IP`. The service believes that header only from loopback and private addresses
  (`trust_proxy`). Do not put it behind a proxy that closes idle WebSockets after about 100 s, because phones would have
  to send keep-alives every 45 s. With nginx:

  ```nginx
  location = /v1/ws {
      proxy_pass http://127.0.0.1:8080;
      proxy_http_version 1.1;
      proxy_set_header Upgrade $http_upgrade;
      proxy_set_header Connection "upgrade";
      proxy_set_header X-Real-IP $remote_addr;
      proxy_read_timeout 900s;
      proxy_send_timeout 900s;
  }
  location ~ ^/health(/ready)?$ {
      proxy_pass http://127.0.0.1:8080;
  }
  ```

- **Keep `/v1/status` private.** It shows usage, limits and relay errors.

## 3. The relays

`server/relay/compose.yml` runs coturn 4.18.0, pinned by digest, on the host network. The secret is rendered into a
tmpfs and never appears on a command line. The settings deny relaying to private, carrier-NAT, tailnet, Docker,
link-local and reserved ranges, with no TCP relay and no admin CLI.

| Variable | What |
| --- | --- |
| `TURN_SECRET` | This relay's secret |
| `EXTERNAL_IP` | The public IPv4, or `public/private` behind 1:1 NAT |
| `LISTENING_IP` | The address to listen and relay on. Set it on a host with more than one |
| `MIN_PORT`, `MAX_PORT` | The relay range, 61000 to 62999 by default, above Linux's ephemeral ports |
| `TOTAL_QUOTA` | Allocations at once, 300 by default |
| `BPS_CAPACITY` | Bytes a second in total, 25,000,000 by default |
| `COTURN_CPUS` | 1.0 by default |

Open UDP 3478 and the relay range, in the provider's firewall too if there is one. The relay's DNS name must point
straight at the host.

**Relay host firewall.** coturn has to relay to its own public address, because two devices can be on the same relay, so
it cannot be told to refuse it. Keep relayed traffic away from the host's other UDP services with a firewall rule
instead, with the relay's public IPv4 and range:

```bash
iptables -I INPUT -p udp -s <public IPv4> --sport 61000:62999 ! --dport 61000:62999 -j DROP
```

Make it persistent the way the host keeps its other rules, and check with `ss -ulpn` which UDP services listen on the
public address.

**Check a relay from another host** before you add it to the control service, so clients are never sent to one that does
not work:

```bash
cargo build --release --example turn_check --manifest-path rust/Cargo.toml -p bridgey-connect
TURN_SECRET=<secret> rust/target/release/examples/turn_check relay.example.org:3478
```

The control service skips a coturn relay whose secret is not set.

## Cloudflare relay

Optional. With a TURN key from Cloudflare Realtime, clients that can use it get Cloudflare first and your own relay as the
backup. The control service reads four variables:

| Variable | What |
| --- | --- |
| `CF_TURN_KEY_ID` | The TURN key's ID |
| `CF_TURN_API_TOKEN` | The TURN key's API token |
| `CF_ACCOUNT_ID` | The account, for the usage reading |
| `CF_ANALYTICS_TOKEN` | A token with Account Analytics Read on that account only |

Without the first two the `cf` relay is skipped. Without the last two there is no usage reading, so no Cloudflare grants.
Either way every client gets your own relay. Usage caps are in the settings file (`soft_gb`, `hard_gb`), and the
credential budget is described in [connect-anywhere.md](connect-anywhere.md#94-cloudflare-realtime-turn).

To turn Cloudflare off, remove the variables or set `enabled = false` on the `cf` relay, then restart. Allocations already
made end when their grant does.

## Try it on one machine

`server/local/` has a compose file and settings for a control service and a relay on one host.

## If a server is down

Devices still reach each other on the same Wi-Fi and over private networks. Relayed sessions end within 2 hours of the
control service stopping. If one relay stops, new sessions use the others.
