# Running your own relay

Русская версия: [self-host.ru.md](self-host.ru.md).

A relay forwards encrypted envelopes. It never sees message contents, nicknames
or contact lists. See [threat-model.md](threat-model.md) for what it does see.

You need a small Linux server with a domain name (for HTTPS) and, optionally,
Tor (to also offer an onion address).

## What the relay stores

All in its data folder, mode `0600` (ADR-005):

| File | Contents | Kept |
|---|---|---|
| `termchat-relay.db` (+ `-wal`, `-shm`) | anonymous queues (ADR-023): two random IDs and a SHA-256 of the owner's token each, when it was made and last used, a UnifiedPush address if its owner set one; prekeys published on queues; undelivered ciphertext with its queue and arrival time. No user keys, no senders, no accounts | envelopes until delivered or 14 days; queues until 90 days unused |
| `termchat-reports.log` | reports users chose to send you (ADR-006): time and the text they disclosed | until you delete it |

Nothing else: no IP addresses, no access log, no message history.

## Option A: Docker + Caddy (simplest)

```sh
git clone https://github.com/prophecy1345/termchat.app && cd termchat/deploy
# put your domain into Caddyfile in place of relay.example.org
docker compose up -d
```

Caddy gets a Let's Encrypt certificate and forwards WebSocket traffic to the
relay, which listens only inside the Docker network. The relay takes the
client's address from `X-Forwarded-For` only when it comes from Caddy's fixed
address in that network (`--trust-proxy-from 172.30.53.2`). If the subnet
`172.30.53.0/24` clashes with one you already have, change it, Caddy's address
and the flag together. The Caddyfile discards access logs on purpose. Users enter `wss://relay.example.org/` on first run.

## Option B: bare binary + systemd

Download the release for your server (`termchat-…-x86_64-unknown-linux-musl.tar.gz`),
verify it (see the README), then:

```sh
sudo install -m 755 termchat-relay /usr/local/bin/
```

`/etc/systemd/system/termchat-relay.service`:

```ini
[Unit]
Description=termchat.app relay
After=network-online.target

[Service]
ExecStart=/usr/local/bin/termchat-relay --trust-proxy --listen 127.0.0.1:8080
DynamicUser=yes
StateDirectory=termchat-relay
WorkingDirectory=/var/lib/termchat-relay
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
Restart=on-failure

[Install]
WantedBy=multi-user.target
```

```sh
sudo systemctl enable --now termchat-relay
```

Put Caddy (or nginx) in front, terminating TLS and proxying to `127.0.0.1:8080`:

```
relay.example.org {
    reverse_proxy 127.0.0.1:8080
    log {
        output discard
    }
}
```

Only use `--trust-proxy` when a proxy that sets `X-Forwarded-For` itself is
in front, on the same machine. The relay reads the header only from a
loopback peer (ADR-063); keep it listening on `127.0.0.1`. A proxy on
another address (another host, a Docker network) is named exactly with
`--trust-proxy-from <IP>`, repeatable; the relay must not be reachable from
anywhere else. Without it such a proxy still works, but all its clients share
one per-IP budget.

## Adding an onion address (Tor)

Install Tor from your distribution (`apt install tor`; the Debian/Ubuntu package
includes the proof-of-work defence). Add to `/etc/tor/torrc`:

```
HiddenServiceDir /var/lib/tor/termchat/
HiddenServicePort 80 127.0.0.1:8081
HiddenServicePoWDefensesEnabled 1
```

Homebrew's and some other `tor` builds lack the proof-of-work module (it needs
`--enable-gpl`); there, drop the last line or tor refuses to start.

```sh
sudo systemctl restart tor
sudo cat /var/lib/tor/termchat/hostname   # xxxx.onion
```

Then run the relay with the onion port (`--host` is no longer needed since
version 0.7.0, ADR-023; old service files with it still work):

```
termchat-relay --trust-proxy \
  --listen 127.0.0.1:8080 --onion-listen 127.0.0.1:8081
```

Users enter `ws://xxxx.onion/` as the onion URL and answer "y" to "Use Tor?".
Connections on the onion port share one budget (ADR-004), so per-IP limits do
not lock out Tor users.

## Your relay and the public one

People on different relays talk to each other: an invite carries its relay's
address, and the app connects to whichever relays its contacts use. Your queues
stay on your relay; a friend on the public relay keeps theirs there, and your
app writes to it.

So no single server sees both sides of the conversation. Your relay sees when
your queues are written to and read; the public one sees the same for your
friend's. Matching the two by timing would take both operators, or someone
who watches both servers. If your friends set your relay as theirs instead,
both sides are on one server again: yours.

The strongest setup is two people with a relay each:

| | Alice | Bob |
|---|---|---|
| Her or his relay | `wss://relay.alice.example/` | `wss://relay.bob.example/` |
| Their own queue lives on | Alice's relay | Bob's relay |
| Writes to the other's queue on | Bob's relay | Alice's relay |

Each sets their own relay at first run and they exchange invites as usual;
nothing else to configure. Alice's server sees only when her queue is written
to and read, Bob's only his. Neither operator holds both sides, and each of
them controls only their own. Two relays run by one person on two servers do
not give this: one operator still sees both sides; it only helps if one of the
servers is seized or broken into.

## Disk for queues

All queues together keep at most 10 GiB. A relay with more disk can keep more:
`--max-queue-gib 50`. Past the limit, only queues holding less than 1 MiB take
more, so text keeps flowing while documents wait. Queues younger than a week
share 2 GiB of their own, so someone who makes fresh queues to fill the relay
fills that instead (ADR-055).

Over Tor everyone shares one budget of 200 new queues an hour. Past it, a
client pays for each queue with an Equi-X puzzle: 6 solutions by default,
about a second on a mid-range phone. `--puzzle-effort 1` to `16` changes
that (ADR-056).

## Metrics (Prometheus)

Off by default. To turn on, add a loopback address (ADR-052):

```sh
termchat-relay --listen 127.0.0.1:8090 --metrics-listen 127.0.0.1:9464
```

`GET http://127.0.0.1:9464/metrics` gives relay-wide numbers only: open and
total connections (direct and onion), queues with a reader online, bytes
waiting on disk, envelopes and bytes accepted, error frames by code, bytes
received, sends to unknown queues, and connections closed over a byte budget
(ADR-060). No
queue IDs, no IP addresses. The relay refuses any address that is not
loopback; reach it from another machine through an SSH tunnel.

```yaml
scrape_configs:
  - job_name: termchat-relay
    scrape_interval: 60s
    static_configs:
      - targets: ["127.0.0.1:9464"]
```

- **Keep the interval long and the retention short** on a small relay. The
  relay deletes an envelope once delivered; Prometheus keeps its series (15
  days by default). With few users, `envelopes_total` every 15 s shows when
  someone was active, though not who.
- **Do not enable it on a shared machine**: any local user can read it.
- **Docker** (option A) is not supported: loopback inside the container is
  not reachable from the host.

## Running it well

- **Availability alerts.** Put a `termchat watch` watcher on a separate host.
  Its heartbeats use ordinary contact queues. If you want an alert when your
  relay itself goes down, use an independent relay for the alert recipient.
  [Set up server monitoring](https://termchat.app/docs/scripts/#get-a-message-when-a-server-goes-quiet)
- **Script approvals.** Run `termchat ask` on the host that runs the script.
  Its daemon sends the question to a verified contact over the existing
  relay connection. [Set up script approvals](https://termchat.app/docs/scripts/#ask-for-approval-before-a-script-step)
- **Backups.** Losing the database loses undelivered messages and prekeys
  (clients republish keys on their next connection). Back up with
  `sqlite3 termchat-relay.db ".backup backup.db"`; the backup holds the same
  metadata, so protect it the same way.
- **Reports.** Read `termchat-reports.log`, act, then delete the reviewed
  lines. A report holds only the time and the text: the relay does not know
  who wrote it, so there is nobody to ban (ADR-023). The reporter's client
  has already deleted that contact's queue.
- **Disk encryption.** Use full-disk encryption on the server: deleted rows can
  linger on SSDs until TRIM.
- **Upgrades.** Stop, replace the binary, start. The schema version is stored in
  the database (`PRAGMA user_version`); version 3 (0.7.0, anonymous queues)
  starts empty and erases everything from before on its first start (ADR-023). Clients compare their version with the one your
  relay reports and tell their users when it is newer (ADR-010), so keep the
  relay current: an old relay keeps quiet about new releases.
  If an older relay left the upgrade from schema version 3 to 4 halfway done,
  starting relay 0.48.2 or later finishes it.
- **Shutting down for good.** `systemctl stop termchat-relay`, then delete the
  data folder. With Docker: `docker compose down -v`.

## A warrant canary

relay.termchat.app has a monthly signed canary: [docs/canary.md](https://github.com/prophecy1345/termchat.app/blob/main/docs/canary.md). Its key's fingerprint is `10422 63112 96412 43123 36994 56792`. For your own relay you can do the same with `termchat sign`; `scripts/canary.sh` names relay.termchat.app, so change the name and the URL in it.
