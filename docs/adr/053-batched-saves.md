# ADR-053: Incoming messages are saved together, at most a second apart

Status: **accepted** (owner, 2026-11-30). Русская версия: [053-batched-saves.ru.md](053-batched-saves.ru.md). Extends the [ADR-047 amendment of 2026-11-28](047-faster-documents.md) (document parts saved once a second) to every incoming envelope. From the [tenth review](../security/review-2026-11-30c.md), G12; the owner chose this over a history limit.

## Context

The engine saves the whole state after each incoming envelope before it acknowledges it to the relay: every Olm session exported, the whole history serialized, encrypted and written with fsync. A contact may send up to ten envelopes a second of up to 16 KiB each (the relay's budget for larger bodies). Each one then costs a full write of a state that grows with them: a kilobyte in, megabytes written. On a phone that is battery and flash wear, and a contact can cause it on purpose.

Document parts already avoid this since the ADR-047 amendment: their acknowledgement is held, and one save about a second later covers all of them.

## Decision

1. Every envelope taken in from a contact or a group reader is acknowledged to the relay only after a save that holds it, as now. That save no longer happens per envelope: the acknowledgement is held, and the held ones go with the next save, for any reason, or by the timer in `tick` at most about a second later.
2. Unchanged: anything we encrypt and send is saved before it goes (`transmit`). A sending ratchet never steps forward unsaved. Receipts, answers and a `FileAck` therefore still save at once.
3. Unchanged: actions of the person on this device (send, edit, delete, settings) save at once.
4. Where an observer waits for texts (the daemon, ADR-032, ADR-049, ADR-051), an original direct text and a group envelope still save at once, so the observer hears only saved texts, as now. Everything else there is batched too. A secret's value is still never stored.
5. A state that cannot be saved holds the acknowledgements, as it does now after a failed save.

## Why this is safe

The reasoning of the ADR-047 amendment holds for any envelope:

- **Nothing is lost.** The relay deletes an envelope only after the acknowledgement, which comes only after a save that holds it. If the app stops in between, the relay delivers the unacknowledged envelopes again.
- **Replays decrypt.** The saved Olm and Megolm state is older than those envelopes, so it opens them again. Only receiving chains step forward unsaved, never a sending one, so no message key is used twice.
- **Duplicates are dropped** as today (`CoreError::Duplicate`, ids of messages already in the history).
- **Forward secrecy:** a received message key lives on disk at most about a second longer, in the encrypted state, before the next save replaces it.

## Honest limits

- After a crash or a killed app, up to about a second of messages arrives again and may notify again.
- The relay holds received envelopes about a second longer than now.
- The daemon still saves once per direct text: a flood of texts to a script identity on a server still costs a save each.
- A flood still costs one full save a second. A history limit per chat (rejected for now, see below) would bound the size of that save.

## Rejected

- **A history limit per chat** as the first step: it changes what people keep, needs a setting and a decision per chat type, and does not cut the number of writes. It stays possible later.
- **Saving only the changed part of the state:** a new storage format; the batch gives most of the gain without one.

## Acceptance

- A test: a burst of 50 texts from a contact causes at most a few saves, and every one of them is in the history after a restart.
- A test: stopping the engine after the texts are shown but before the save, then starting again, shows each text once.
- The ADR-047 tests of documents still pass unchanged.
