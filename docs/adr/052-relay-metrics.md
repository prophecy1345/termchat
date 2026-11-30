# ADR-052: Relay metrics for its operator

Status: **accepted** (owner, 2026-11-30). Русская версия: [052-relay-metrics.ru.md](052-relay-metrics.ru.md). Builds on [ADR-005](005-relay-storage.md) (what the relay stores) and [ADR-023](023-anonymous-queues.md) (anonymous queues). PLAN, D3 item 4.

## Context

A relay operator today sees only the systemd journal: warnings, no numbers. To know whether the relay is healthy (connections, backlog on disk, clients hitting limits) they read the SQLite file by hand. Operators who already run Prometheus, Grafana or Uptime Kuma (the same people D3 items 1–3 serve) want a scrape target.

The relay process already knows everything a metric could say, and more: IP addresses in memory, queue IDs, arrival times. Metrics must not become a second, longer-lived copy of that.

## Decision

### 1. A separate listener, loopback only, off by default

```sh
termchat-relay --listen 127.0.0.1:8090 --metrics-listen 127.0.0.1:9464
```

- `GET /metrics` on its own socket, never on the WebSocket listener: that one is published through nginx or Caddy, and a route on it would be public.
- The relay refuses to start if the address is not a loopback address (`127.0.0.0/8`, `::1`). No flag overrides this. Remote Prometheus reaches it through an SSH tunnel or a local agent, by the operator's own choice.
- Without the flag nothing listens and no counter is exposed.
- Plain HTTP, no token: only local users reach it, and the numbers are aggregates.

### 2. What is exposed, Prometheus text format

Only relay-wide aggregates. No label carries a queue ID, an IP, an origin other than "direct"/"onion", a size bucket or anything per user.

| Metric | Type | Meaning |
|---|---|---|
| `termchat_relay_build_info{version}` | gauge, 1 | the running version |
| `termchat_relay_connections{via}` | gauge | open connections now, `via` = `direct` or `onion` |
| `termchat_relay_connections_total{via}` | counter | connections accepted since start |
| `termchat_relay_queues_online` | gauge | queues with a reader connected now |
| `termchat_relay_stored_bytes` | gauge | ciphertext waiting on disk (the figure the relay already keeps for `max_queue_bytes`) |
| `termchat_relay_envelopes_total` | counter | envelopes accepted into queues |
| `termchat_relay_envelope_bytes_total` | counter | their bytes, as stored (padded) |
| `termchat_relay_errors_total{code}` | counter | error frames sent to clients, `code` = the `ErrorCode` name (`rate_limited`, `queue_full`, `malformed`, `too_large`, `unknown_queue`, `no_keys`, `unsupported_version`, `internal`) |

Counters are in memory and start at zero on restart. Nothing is written to disk.

### 3. Implementation limits

- No new dependency: the text format is a few `format!` lines; the listener is the `axum` already in the relay.
- Counters are plain fields in the existing relay state, under its lock; a scrape takes that lock once, as `cleanup` does.
- Docker (self-host option A) is not covered: loopback inside the container is not reachable from the host. The guide says so; bare binary + systemd (option B) is the supported way.

## Threat model

- **Nothing new for the operator**: they run the process and can read its memory and database. The metrics show less than that.
- **What is new is retention.** The relay deletes an envelope once delivered; Prometheus keeps the series for its retention (15 days by default). On a relay with a handful of users, `envelopes_total` sampled every 15 s shows *when* someone was active, though not who. The guide says so and recommends a scrape interval of 60 s or more and short retention on small relays. The threat model gets one line under metadata.
- **A local attacker** (another user on the server) can read the counters. They learn the same timing-of-activity aggregate and nothing per user. Operators who share the machine should not enable the flag.
- **No new input from the network**: the listener is on loopback, answers one path, reads no body.

## Rejected

- **A route on the main listener with a token**: a token in a reverse-proxied path is one config mistake away from public, and the token would sit in Prometheus configs.
- **Per-queue or per-IP series, histograms of envelope sizes**: they would identify users or narrow the padding buckets.
- **Report counts** (ADR-006): the operator reads the journal itself; a counter adds nothing.
- **Unix socket**: Prometheus does not scrape Unix sockets without an extra proxy.

## Acceptance

- Without `--metrics-listen` no extra port is open.
- `--metrics-listen 0.0.0.0:9464` and `--metrics-listen 10.0.0.1:9464` refuse to start with a clear message; `127.0.0.1` and `[::1]` start.
- A test drives a send, a rate-limit refusal and a disconnect, then reads `/metrics` and sees the counters and gauges move; the output contains no queue ID and no address.
- `promtool check metrics` accepts the output.
- self-host guide (en/ru): a "Metrics" section with the Prometheus snippet, the SSH-tunnel note, the retention warning and the Docker limit; threat-model gets the retention line.
