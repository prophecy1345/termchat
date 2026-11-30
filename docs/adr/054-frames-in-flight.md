# ADR-054: several sends in flight to one queue

Status: **accepted** (owner, 2026-11-30). Русская версия: [054-frames-in-flight.ru.md](054-frames-in-flight.ru.md). Changes section 2 of [ADR-020](020-send-retry.md); answers the note of 2026-11-25 in [ADR-047](047-faster-documents.md). Nothing about encryption or the wire format changes.

## Context

ADR-020 keeps at most one unanswered `Send` per recipient queue on the wire, so a refused frame is never overtaken by a later one. Two things need that order: the receiver drops a document part whose `index` is not the next one and cancels the transfer (`take_part`, ADR-043), and small-document chunks are taken only in order (`take_chunk`, ADR-017).

The cost is one round trip per frame. A measurement on 2026-11-30 (0.48.3, the public relay, a 20 MiB document) shows what it means:

| Over Tor | Time | Rate |
|---|---|---|
| nobody | 37 s | about 570 KB/s, at the relay's budget of 10 parts a second |
| the sender | about 5 min | about 68 KB/s, 1.1 parts a second |
| the receiver | 107 s | about 196 KB/s |

A round trip to the relay's onion service takes about 0.9 s, so a sender on Tor gets about one part a second. Neither Tor's bandwidth (the receiver on Tor gets three times more) nor the relay's budget is the limit; our own wait is.

## Decision

### 1. The relay keeps the order after a refusal

Per connection, the relay remembers, for each queue it refused a `Send` to with a temporary code (`RateLimited`, `QueueFull`, `Internal`), the `client_id` it refused.

- While it holds one for a queue, every later `Send` to that queue on that connection with a larger `client_id` is refused with the same code, without being stored and without drawing from any budget.
- The entry is cleared when a `Send` with that same `client_id` comes again (the client's retry, ADR-020 section 1) and is accepted. If it is refused again, the entry stays.
- The memory is per connection and dies with it. A reconnect starts clean, as the client already sends every pending frame again in order (protocol.md, section 13).
- This holds text too: a text written behind a refused part on the same connection is refused with it. The client already keeps it behind that part (ADR-020), so nothing waits longer than today. Text from another connection, for example another device, keeps its own budget (ADR-047).
- Group sends (ADR-027) are not covered and stay at one in flight: they fan out to many queues.

So a frame written behind a refused one is never stored before it, whatever the client sends meanwhile.

### 2. The client keeps up to 8 frames in flight to one queue

On a relay of this version or later (known from `x-termchat-version`, as in ADR-047), the relay link puts up to **8** unanswered `Send` frames to the same queue on the wire, in `client_id` order. On an older relay, and for group sends, it keeps one, as today.

- On a temporary refusal the link stops writing to that queue, waits as ADR-020 says, and sends the refused frame and the ones the relay refused behind it again, in order. The back-off counts once per refusal of the first frame, not once per frame refused behind it.
- The pace (ADR-047: a part every 0.12 s, burst 30) and the window (64 parts unacknowledged) do not change. With 8 in flight a round trip of up to about 0.8 s no longer slows the pace.

### 3. Why 8

- vodozemac keeps at most 40 skipped message keys per chain (ADR-020 section 2). Even if a relay broke the rule above, 8 frames cannot overtake one by 40.
- 8 frames in flight at the 0.12 s pace cover a round trip of about 1 s, which is Tor's.
- At most 8 × 72 KiB of frames sit unanswered in a connection: within what the relay already buffers.

## Expected result

A sender on Tor: up to about 8 parts a second instead of 1.1, so 25 MiB in about one to two minutes instead of about 6, if the circuit carries it. A far relay without Tor gains the same way. Nearby, nothing changes: the relay's budget is the limit there.

## Security and honest limits

- **No crypto change, no new `Body`, no new protocol level.** Receivers of any version keep getting parts in order, because the relay stores them in order.
- **Metadata:** the relay already sees the timing of each `Send`; frames now arrive closer together, as they already do on a fast link. No new information.
- **The relay's work:** a refused frame behind a refused one costs a lookup in a small per-connection map, less than a refusal today. A client that sends many frames behind a refusal only gets more refusals; `frames_per_connection` (20 a second) still bounds it.
- **A relay that breaks the rule** (a modified or buggy one) can store a part out of order. The receiver then cancels the transfer with "did not arrive whole", as it would today if the relay dropped a part. A relay can already drop envelopes; this adds no new power.
- **Self-hosted relays** keep the old pace until they are updated.

## Rejected

- **Receivers that take parts out of order** (a bitmap of received parts, writes without cutting the spool): works with any relay, but only between two new apps, needs a new `Understands` level, and changes the spool's crash semantics (ADR-047 amendment). More code for the same gain on our relay.
- **Larger parts:** rejected in ADR-047; with one frame in flight it would only help four times, with more padding and a bigger frame limit.
- **A notice that Tor is slow, and nothing else:** honest, but the slowness is ours, not Tor's.

## Rollout

The relay goes first (ADR-010: it is redeployed with the release). A client sees the relay's version and only then keeps more than one frame in flight.

## Dependencies

None new.
