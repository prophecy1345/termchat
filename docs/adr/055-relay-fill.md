# ADR-055: a relay filled on purpose

Status: **accepted** (owner, 2026-11-30): A, B and C; C gets its own ADR with the details before any code. Русская версия: [055-relay-fill.ru.md](055-relay-fill.ru.md). Answers the question left open in [ADR-030](030-keys-by-someones-word.md) §7: a share of the relay per origin.

## Context

The relay keeps at most 10 GiB in all queues together (`max_queue_bytes`). Past that, only queues holding less than 1 MiB take more, up to a tenth over the cap (ADR-030 §7, 0.17.1). A share per origin was not possible then, because the relay stores no origins (ADR-005).

What an attacker needs to fill the public relay today:

| From | New queues | Bytes it can fill | 10 GiB full after |
|---|---|---|---|
| one IP address | 20 an hour (`queues_per_ip`) | 200 MiB an hour (10 MiB a queue) | about 51 hours |
| 50 IP addresses | 1000 an hour | 10 GiB an hour | about an hour |
| Tor | 200 an hour, shared by every Tor user (`onion_queues`) | 2 GiB an hour | about 5 hours |

A queue fills in about 16 seconds at 10 parts a second, and its envelopes stay for 14 days, so the attacker refills about every two weeks. Their queues are never read.

What breaks while the relay is full:

- Text keeps working. Queues under 1 MiB still take messages.
- A document waiting for an offline contact is refused with `QueueFull`. The sender retries (ADR-020), so nothing is lost; it arrives late.
- A group message to a reader that holds more than 1 MiB is lost for that reader. In groups a refused write is a lost message (ADR-027).
- Over Tor there is a second problem that does not need a full relay: someone who spends the shared 200 queues an hour stops every Tor user from making new queues, that is new invites, contacts and devices, for that hour.

Real load today: the public relay's database is 1.4 MB, and the server has 128 GB free.

## Options

### A. A larger cap, set by the operator

`--max-queue-gib N` on the relay, 10 by default; the public relay runs with 50. Filling it takes five times longer: about 10 days from one IP, 5 hours from 50 addresses, a day over Tor. No change for clients. The fair-share rule stays as it is.

### B. A pool for young queues

Bytes in queues younger than 7 days count against a pool of their own, 2 GiB by default. Past it, a young queue holding more than 1 MiB takes nothing more, exactly as when the relay is full. Older queues are not touched by the pool.

- An attack with fresh queues fills the pool, not the relay; everyone with a contact older than a week keeps documents and group messages.
- To fill the relay itself the attacker has to create queues and wait a week, and still pays the queue limits above.
- Cost to honest users: a document over 1 MiB to a brand-new contact who is offline may wait while the pool is full. It is retried, not lost.
- The relay already stores when each queue was created (`created_at`), so nothing new is kept. The young queues' bytes are a running count beside the relay-wide total, so a write costs no extra query; the ten-minute cleanup recounts it as queues grow older than 7 days.

### C. Proof of work on new queues

A client solves a small puzzle before the relay creates a queue, for example Equi-X, which Tor uses for the same purpose on onion services. It makes creating queues in bulk cost CPU time, which also protects the shared Tor budget.

- It adds a primitive and a wire change, so under rule 1 it needs the owner's explicit OK and its own ADR.
- Every honest queue costs battery on a phone: an invite, each contact and each device make several.
- The public onion service already has Tor's own proof of work on, which slows floods of connections, not of queues.

### D. A budget of bytes per origin, in memory

Like `queues_per_ip`: a bucket per IP address for bytes written, never stored, gone on restart. It does not help against many addresses, and all Tor users share one origin, so a Tor attacker would block writes for every Tor user. Rejected.

## Proposal

A and B as code in one release. C next, in its own ADR (wire format, difficulty, when it is asked for, the new dependency). D rejected.

The threat model says plainly what still holds: an attacker with many addresses, or with patience, can fill a relay; text keeps working; documents wait; group messages to readers holding more than 1 MiB can be lost; and one person over Tor can stop new queues over Tor for an hour.

## Not changed

No crypto, no client change, no wire change. Queue quota (10 MiB, 1000 envelopes), TTLs and rate limits stay as they are.
