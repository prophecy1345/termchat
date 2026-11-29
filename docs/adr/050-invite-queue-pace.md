# ADR-050: invite queues pay for size

Status: **accepted** (owner, 2026-11-29). Русская версия: [050-invite-queue-pace.ru.md](050-invite-queue-pace.ru.md). Changes the relay pace from [ADR-043](043-large-documents.md) amendment 1 and [ADR-047](047-faster-documents.md) for invite queues only ([ADR-023](023-anonymous-queues.md), section 5). Encryption, the protocol and the clients do not change.

## Context

From the 2026-11-29 review (SWE 2.1, [review-2026-11-29b](../security/review-2026-11-29b.md), residual risk 3).

An invite queue is the only queue a stranger can write to: its `send_id` is in every invite the owner hands out, and a public invite is posted for anyone. The threat model accepts that a stranger can flood it, and the answer is the queue quota (10 MiB, 1000 envelopes), the TTL, and making a new invite queue.

ADR-047 changed how fast that quota fills. Every queue now has two budgets:

- `sends_per_queue`: 30 in a burst, then 1 a second, for bodies up to 8 KiB (`MEDIUM_BODY_BYTES`);
- `parts_per_queue`: 60 in a burst, then 10 a second, for anything larger.

A flood of 64 KiB envelopes therefore fills an invite queue's 10 MiB in about 15 seconds. With small envelopes it takes about 16 minutes (1000 envelopes at 1 a second). The parts budget exists for documents between two contacts. On an invite queue it only helps a flood.

What an honest client sends to an invite queue:

- `ContactRequestV2`: identity, nickname (64 bytes), note (256 bytes) and the code. It fits the 4 KiB bucket.
- Rarely, more: the person who sent the request may write or send a file (up to 1 MiB, 16 KiB chunks) before the owner accepts, because until then the owner's invite queue is the only address they have (`out_addr`). Large documents (ADR-043) never go there: their parts follow a request from the receiver, which arrives after the owner's `QueueOffer`.

The relay can already tell an invite queue: only an invite queue has a fallback key (`queues.fallback_key`, ADR-023). Contact queues get one-time keys only.

## Decision

### 1. On an invite queue, size costs pace

When the target queue has a fallback key:

- every envelope draws from `sends_per_queue`, never from `parts_per_queue`;
- an envelope costs one token for each started 8 KiB of body (`MEDIUM_BODY_BYTES`): a small one costs 1, as today; a 16 KiB-bucket one costs 3; a 64 KiB-bucket one costs 9.

Contact queues and groups keep the ADR-047 pace.

### 2. What this gives

| Flood into an invite queue | Fills the quota in |
|---|---|
| 64 KiB envelopes, now | about 15 s (10 MiB) |
| 64 KiB envelopes, after | about 23 min (10 MiB) |
| small envelopes, now and after | about 16 min (1000 envelopes) |

The fastest way to fill an invite queue is no longer the large bucket. The flood still works in the end: this decision slows it to the pace the threat model already accepts, it does not stop it.

An honest request costs 1 token, as today. A 1 MiB file sent before acceptance takes about 3 minutes instead of seconds. The client already sends one frame at a time per queue and retries `RateLimited` with backoff, so nothing is lost and no client changes.

### 3. Implementation

- `Bucket::take` takes a token count.
- `put` asks the database whether the queue has a fallback key: one primary-key read per send, next to the two `put` already makes. Nothing is cached, so a new fallback key counts at once.
- A test: 64 KiB envelopes into an invite queue are refused after the burst at the new pace; into a contact queue at the old one.

## Metadata

Unchanged. The relay stores the fallback key already, so it already knows which queues are invite queues. An honest client never sees the difference, since its requests are small.

## Rejected

- **Refusing large bodies on invite queues**: a file sent before acceptance would be refused for good, and the client would retry it forever.
- **A smaller byte quota for invite queues**: it fills faster, not slower.
- **A slower pace for queues "the owner never wrote to"**: the relay does not know who writes (ADR-023), so it cannot tell.
- **Leaving it**: ADR-047 made the large-envelope flood about 60 times faster than the threat model assumed.

## Rollout

Relay only. It goes out with the next release and the relay redeploy (ADR-010). Old and new clients work with it unchanged.
