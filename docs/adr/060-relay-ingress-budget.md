# ADR-060: Relay ingress budget in bytes

Status: **accepted** (owner, 2026-12-05). Русская версия: [060-relay-ingress-budget.ru.md](060-relay-ingress-budget.ru.md). Answers finding 1 of the audit of 2026-12-05. Builds on [ADR-005](005-relay-storage.md), [ADR-047](047-faster-documents.md), [ADR-052](052-relay-metrics.md), [ADR-054](054-frames-in-flight.md) and [ADR-056](056-queue-puzzle.md).

## Context

The relay limits frames per connection: a burst of 2000 and 20 a second (`frames_per_connection`). A frame may be up to 72 KiB (`MAX_FRAME_BYTES`). The count ignores size, and a new connection starts with a full bucket. So, without an account:

- one connection may push 2000 × 72 KiB ≈ 144 MiB at once, then about 1.4 MiB/s;
- one IP may hold 50 connections: about 7 GiB at once, then about 72 MiB/s, and each reconnect fills the bucket again;
- over Tor, 2000 connections in all. Tor itself carries far less than the numbers allow; Tor's onion-service proof of work slows new connections under load.

A `Send` to a queue that does not exist is stored nowhere, but it is read, decoded and looked up in SQLite under the relay-wide lock before it is refused. The queue limits (ADR-005, ADR-055) protect the disk; nothing protects the network, the CPU and the lock from a stream of frames that are refused one by one.

Honest traffic is far below these numbers. The fastest honest case is a document: 25 MiB in under a minute (ADR-047), about 0.5 MiB/s per send, a few sends in flight (ADR-054). Acks and small control frames are many but tiny.

## Decision

No wire change. Every limit answers with the `RateLimited` the protocol already has, then closes the connection, as the frame limit does today. Old clients behave as today: they reconnect after a pause.

### 1. Bytes per connection, besides frames

A second bucket per connection counts bytes of every binary frame as received:

- burst 4 MiB, then 1 MiB/s.

The frame count stays as it is, so a burst of small acks after a reconnect still passes. A connection that spends its bytes is closed.

### 2. Bytes per IP, kept across reconnects (direct only)

A bucket per IP in the relay's memory, charged by every connection from that IP:

- burst 16 MiB, then 4 MiB/s.

A reconnect does not refill it. While it holds less than one largest frame (72 KiB), frames from that IP close the connection and new connections from it are refused. Like the per-IP queue budget today, an entry is forgotten once its bucket is full again (the 10-minute cleanup), so the map does not grow forever. Nothing about it is written to disk or exposed in metrics beyond the totals below.

### 3. No shared byte budget over Tor

All Tor users share one origin. A shared byte budget there would let one person lock every Tor user out, the very thing ADR-056 removed for queue creation. Over Tor only the per-connection bucket of point 1 applies, together with today's 2000-connection cap and Tor's own proof of work.

### 4. Unknown sends close the connection

A connection that sends 32 `Send` frames to queues that do not exist (`UnknownQueue`) is closed. An honest client meets an unknown queue only when a contact's queue expired or was deleted, and stops sending there after the error.

### 5. Metrics (ADR-052)

Three aggregate counters, with no IP, queue or per-user label:

| Metric | Type | Meaning |
|---|---|---|
| `termchat_relay_ingress_bytes_total{via}` | counter | bytes of binary frames received, `via` = `direct` or `onion` |
| `termchat_relay_unknown_sends_total` | counter | `Send` frames to a queue that does not exist |
| `termchat_relay_closed_over_budget_total{via}` | counter | connections closed by points 1, 2 or 4 |

## Effect

| | Today | With this ADR |
|---|---|---|
| One connection, at once | ~144 MiB | 4 MiB |
| One connection, sustained | ~1.4 MiB/s | 1 MiB/s |
| One IP, at once | ~7 GiB, again on every reconnect | 16 MiB, once |
| One IP, sustained | ~72 MiB/s | 4 MiB/s |
| Unknown sends per connection | unlimited, within the frame rate | 32 |

## Honest limits

- The bytes are already received when they are counted. The budget bounds how long a flood lasts and what the relay does with it; it does not stop packets at the network card. Volumetric floods belong to the host's network and firewall.
- Many people behind one IP (carrier NAT, an office) share 4 MiB/s. That is several documents at full speed at once; above that, sends wait and the client retries.
- Over Tor an attacker with many circuits still gets 1 MiB/s per connection, up to the connection cap. Tor's own capacity is the real limit there.
- SQLite work stays under the relay-wide lock. The unknown-send lookup is one indexed read; the metrics of point 5 show first whether lock time matters at all.

## Rejected

- **A shared byte budget over Tor:** one person could lock out every Tor user (point 3).
- **A puzzle for heavy senders:** costs every honest phone battery for an attack that the byte buckets already bound; ADR-056 keeps puzzles to queue creation.
- **Moving SQLite off the lock now:** a large change to the relay's core without a measurement that it is needed; revisit with the metrics of point 5.
- **Dropping the maximum frame size:** documents are sent in 64 KiB parts (ADR-043); smaller parts mean more frames and more work per byte.
