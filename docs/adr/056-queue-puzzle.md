# ADR-056: a puzzle for new queues over Tor

Status: **accepted** (owner, 2026-11-30), with the dependency, the primitive and the interpreter-only build. Русская версия: [056-queue-puzzle.ru.md](056-queue-puzzle.ru.md). Option C of [ADR-055](055-relay-fill.md), accepted there in principle; this ADR holds the details and needs its own approval, because it adds a primitive (rule 1) and a dependency (rule 7).

## Context

All Tor users reach the relay from 127.0.0.1, so they share one budget for new queues: 200 an hour (`onion_queues`). One person who spends it stops everyone else over Tor from making invites, adding contacts or linking devices for up to an hour. The relay cannot tell Tor users apart, and should not try (ADR-004, ADR-005).

Tor's own proof of work on the onion service is already on. It slows a flood of new connections; it does not limit what one connection asks for.

## Decision

### 1. Past the budget, a puzzle instead of a refusal

When the onion budget for new queues is empty, the relay no longer just refuses `CreateQueue`. It answers with a puzzle, and a solved puzzle creates the queue without drawing from the budget. Honest users pay a little CPU time; someone creating queues in bulk pays it for every queue.

- The budget stays as it is: while it lasts, nobody solves anything.
- Only onion connections get puzzles. A direct connection has its own address and keeps today's per-IP limit.
- An old client gets `RateLimited` past the budget, as today.

### 2. The puzzle is Equi-X

Equi-X is the asymmetric function Tor itself uses for onion-service proof of work: slow to solve (it builds and runs a random program per challenge), fast to check. We use the `equix` crate from the Arti project, unchanged. No own primitive, no own hash construction.

- Challenge: `"termchat-queue-v1" || seed || nonce || i`, where `seed` is 32 random bytes the relay picks every hour (the previous hour's seed is also accepted), `nonce` 16 random bytes the client picks, and `i` the number of the solution, from 0 to `effort - 1`.
- The client sends one Equi-X solution (16 bytes) for each of the `effort` challenges. The cost grows with `effort`, without a difficulty target on top. About one challenge in eight has no solution, and then the client starts over with a new nonce, so the cost grows faster than `effort` itself: about 10 challenges at 6, about 60 at 16. That is why `effort` stops at 16.
- The relay checks each solution with `equix::verify` and remembers the nonces used under each seed, so a solution set works once. The memory goes with the seed after two hours.

### 3. Effort

`effort` starts at 6. The relay's operator can change it (`--puzzle-effort`, 1 to 16). Several queues at once (an invite and a contact) cost a few seconds, once, and only while someone is draining the budget.

Measured 2026-11-30 with the interpreter, release build, on an Apple Silicon Mac: 29 ms per challenge, 13% of challenges have no solution, a check takes 15 µs. A challenge without a solution means a new nonce, so `effort` 6 takes about 10 challenges on average: 0.3 s on the Mac and, at about a third of its single-core speed, about 1 s on a mid-range phone. The client never solves on the engine's thread.

### 4. Wire

- Past the budget the relay still answers `CreateQueue` with `RateLimited`, so an old client never meets a frame it cannot read.
- `ClientFrame::GetPuzzle`: a client of this version asks for a puzzle after that refusal, only on a relay of this version or later and only over Tor.
- `ServerFrame::Puzzle { seed: [u8; 32], effort: u8 }`: the answer to `GetPuzzle`.
- `ClientFrame::CreateQueueSolved { seed: [u8; 32], nonce: [u8; 16], solutions: Vec<[u8; 16]> }`: at most 64 solutions; anything else is `Malformed`.
- A client sends `CreateQueueSolved` only to a relay of this version or later (`x-termchat-version`), so an older relay never sees an unknown frame.

## Honest limits

- It raises the price, it does not stop anyone: someone with many CPU cores still creates queues, about one per core-second. What changes is that they can no longer lock everyone out for free.
- `CreateGroup` and `AddReader` draw from the same budget and get no puzzle: while someone drains it, creating a group and adding members over Tor wait as before.
- The client solves only a puzzle it asked for, so a relay cannot make it burn CPU at will.
- Battery: an honest phone solves only while the budget is drained, which should be rare.
- The relay spends a check per solution, well under a millisecond each, and at most 64 per frame, still within `frames_per_connection`.

## Dependency

`equix` 0.8.1 (Tor Project, Arti repository), with `hashx`, `arrayvec`, `num-traits` and `thiserror` (already ours), built with `default-features = false`. License LGPL-3.0-only: compatible with our AGPL-3.0, and our whole source is public, so relinking is always possible; `deny.toml` gets this one license added. The relay uses it to check and the engine to solve; `core` and `proto` stay free of it, since the frame carries plain bytes.

`hashx` compiles each challenge to machine code by default (a JIT, executable memory). We turn that feature off and use its interpreter: slower, so the default effort is measured with it, but no executable memory in the app or the relay.

## Rejected

- **A difficulty target on a hash of the solution**, as in Tor's v1 scheme: it combines Equi-X with Blake2b, which would be our own construction unless we took Tor's implementation, and that one is not published as a crate.
- **A per-connection limit on new queues over Tor**: a Tor attacker opens more connections; Tor's own proof of work only slows that under load.
- **Puzzles for everyone, always**: battery for every invite and contact, for an attack that has not happened.
