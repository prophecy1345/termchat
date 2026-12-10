# ADR-030: keys known by someone's word, and addresses from peers

Status: **accepted** by the maintainer (2026-11-19), whole. Sections 2, 3, 5, 7 and finding 8 shipped in 0.16.1; sections 1, 4 and 6 in 0.17.0 (level 4). §7: a fair share once full, in 0.17.1. Русская версия: [030-keys-by-someones-word.ru.md](030-keys-by-someones-word.ru.md). Amendment 1 (why messages are missing) accepted 2026-12-08. Amendment 2 (a repeat after a lost ack) accepted 2026-12-10.

## Context

The third source review ([review-2026-11c](../security/review-2026-11c.md)) found that ADR-027 and ADR-028 let a third party say which Curve25519 key belongs to an Ed25519 key:

- a `RosterMember` is vouched for by the admin, a `Device` by the owner of the list; neither carries the consent of the key it names;
- the core stores such a pair like a contact that came with a signed `Identity`;
- fingerprints and safety numbers are computed from the Ed25519 key alone.

From this follow findings 1, 2, 4 and 5: a planted contact with someone else's fingerprint, erased sessions, messages moved between chats, a member removed by a non-admin. Findings 3, 6 and 8 are separate gaps in the same new code.

## Decision

### 1. A device proves that it belongs to the list

`Device` gains `proof`: the device's own Ed25519 signature over `"termchat-device-v1" || identity || curve25519`. `verify_devices` checks it for every entry. A key that did not sign cannot be listed.

- The same shape as `Identity` (an Ed25519 key signs a Curve25519 key), with the identity it joins added. No new primitive (rule 1).
- The new device makes the proof when it confirms the link and sends it with `DeviceLinked`.
- Wire change: `Understands` goes to 4. Lists from level 3 are refused; devices linked under 0.12 to 0.16 are linked again. Devices shipped on 2026-11-18, so few exist.

### 2. The core keeps peers and members apart

- A **peer** is known by a signed `Identity` (invite, contact request, link code, or handed over by our own primary). A **member** is known by a roster or a device list.
- A member entry never counts on an invite queue: `decrypt(None, …)` looks only at peers, and a stranger's request is always checked against its signed identity.
- `add_contact` with a signed `Identity` replaces a member entry for the same key.
- A roster entry with a Curve25519 key that differs from the one we hold for a peer is refused, and the roster with it.

### 3. One key, one owner

A device list is refused if it names a key that is already our identity, one of our devices, a contact, or a device of another contact. Sessions are forgotten only for keys that the list itself brought in. In a group, a device key that is also a roster member's key is ignored.

### 4. A copy says which chat it is for

Messages between our own devices that mirror what was sent to a contact travel as `Body::Copy { contact, body }`; the receiving device files it under `contact` only if it arrived in its queue for that contact. Needs level 4 as well.

### 5. Addresses from peers

- Every address a peer sends (`GroupInvite`, `GroupMove`, `QueueOffer`, `Devices`, `SiblingQueue`, `LinkedContact`) passes one check at receipt: `wss://` only, or `ws://` to an onion host; a loopback address only if our own relay is one (tests, a relay on the same machine).
- With Tor on, an address without an onion URL is kept but not dialled; the chat says the contact cannot be reached over Tor.
- `start_links` never fails as a whole: a link that cannot start is skipped with a note, so the state always opens.
- The threat model says that without Tor a contact who names their own relay learns our IP address.

### 6. Groups notice gaps and refuse strangers on readers

- `Groups::decrypt` returns the Megolm message index; the engine shows "messages missing" per sender device when indexes are skipped within a session, as chats do.
- Olm envelopes on a group reader are read only with sessions of group members and only for `GroupKey`; they never create a contact request.
- The threat model says that a reader past its quota or rate limit loses group messages, and that the admin holds every reader's token.

### 7. Relay

- Reports are limited per queue, not per connection.
- A fair share once the relay is full (decided 2026-11-19, 0.17.1): past the 10 GiB cap only queues holding less than 1 MiB take more, up to a tenth over the cap. Large queues filled on purpose no longer stop everyone else. The relay keeps no origins (ADR-005), so a share per origin was not possible; a per-queue limit below 10 MiB was rejected, since an offline reader with a few documents passes 1 MiB, and in groups a refused write is a lost message. Proof of work on queue creation stays an option for later.

## Order

Sections 5 (links never fail to start, the address check) and 3 need no wire change and can ship first as a patch release. Sections 1, 2, 4 and 6 follow with level 4.

## Rejected

- **Local rules only, no proof (sections 2 and 3 alone):** stops the attacks found, but a list could still name a key we have not met yet, and every new feature would need to remember the rule.
- **A fingerprint over both keys:** every contact would have to verify again.

## Amendment 1 (2026-12-08, accepted): why messages are missing

Today a gap in `seq` (chats) or in Megolm indexes (groups, section 6) shows one line, "⚠ N message(s) missing so far", with no reason. This amendment says the reason when the device really knows it, and says "reason unknown" when it does not (rule 10). Nothing new goes on the wire, no level changes, and the cryptography does not change.

### Findings

1. **A newer format, in a group.** `GroupInner::from_padded` has no unknown-kind path, unlike `Inner`. A body kind added after the reader's version (polls, events, pins, ADR-067 profiles) fails to decode. `Groups::decrypt` returns before it marks the index as read, so the next message from that device makes it a gap. Older clients see "missing" lines that are only a version difference.
2. **A newer format, in a chat.** An unknown kind already decodes as `Body::Unknown`, counts in `seq` and is skipped (protocol.md, section 7). A known kind that fails to decode or breaks a limit (a newer field, or a broken client) does not: Olm has already advanced, and `seq` is never accepted, so it becomes a gap.
3. **Not decrypted.** `seq` and the sender are inside the ciphertext, so a failed decryption cannot be tied to a number. A relay can also put garbage in any queue. It stays in the status bar, as now.
4. **Offline too long.** The relay drops envelopes older than `QUEUE_TTL_DAYS` (14). The engine does not record when it last fetched.
5. **The queue is gone.** On `UnknownQueue` for our own queue (idle for 90 days, or the relay lost its database) the engine makes a new queue. What was in the old one is gone.
6. **Not gaps:** `QueueFull` and rate limits (the sender retries), the disappearing timer and deletion (the message arrives and its `seq` counts).

### Decision

1. **Groups skip unknown kinds as chats do.** `GroupInner::from_padded` gets the same unknown-kind path as `Inner`: after a valid head (`sender`, `group`) a kind at or past `KNOWN_KINDS` decodes as `Body::Unknown`. Sender and group are checked as for any group message, the index is marked as read, and the engine ignores the body. A newer ignorable kind is then no gap and shows nothing, as in chats.
2. **Authentic but unreadable is counted apart.** When the plaintext is authentic but does not decode (finding 2, and a known group kind that fails), the core reads only the head. If the head is valid and names the right sender and recipient or group, the core accepts the `seq` or index and adds one to an `unreadable` counter in the same session state (`#[serde(default)]`). If the head is not valid either, nothing changes from today. The engine shows a separate line: "⚠ N message(s) could not be read, probably a newer format. Update termchat.app". The count comes only from messages that the sender's own session authenticated, so a relay cannot raise it.
3. **Last contact is kept.** Per relay, the engine keeps the last time a link to it was up (`synced_at`, updated while connected and saved with the next save). When a link comes up again more than 14 days after `synced_at`, the engine records that absence (`away: Option<(from, to)>`, the latest one only).
4. **Queue loss is kept.** When the engine renews a chat's queue after `UnknownQueue`, it records the time on that chat (`queue_lost_at`, the latest only). A group's lost reader already shows its own line (ADR-042, A1).
5. **The reason is chosen when the line changes.** The missing line becomes "⚠ N message(s) missing so far: REASON", where REASON is the first that applies:
   - "the relay lost this chat's queue" (chats only), if `queue_lost_at` is after the last message read before the gap;
   - "you were offline longer than the relay keeps messages (14 days)", if a recorded absence is after that message;
   - otherwise "reason unknown: the relay or the network may have lost them".
   It is the same text in the TUI, desktop and Android. There is no Update button: termchat.app is updated by brew, F-Droid, Play or a download, and the app does not know which.
6. **Decrypt failures stay in the status bar** (finding 3). The chat must not hold a line a relay can cause at will.
7. **Not in backups.** `synced_at`, `away` and `queue_lost_at` are local facts about this device and are not backed up. The `unreadable` counter lives in the session state and goes wherever that state goes.

### Limits

- A client older than this amendment keeps showing "missing" for newer group kinds; only an update stops it.
- The reasons in 5 are inferred from timing, not proven per message. "Reason unknown" is the honest default.
- A relay that withholds messages while we stay connected still shows as "reason unknown", which is what section 6 is for.

### Tests

Each reason has a test: a new group kind is no gap; a malformed known kind in a chat and in a group counts as unreadable and not as missing; a bad head leaves today's behaviour; an absence over 14 days and a renewed queue pick their text; the order in 5; old state files open unchanged.

## Amendment 2 (2026-12-10, accepted): a repeat after a lost ack

The engine acks a delivery only after the save. When the ack is lost (a mobile network drops the link at that moment), the relay delivers the envelope again on the next connect. Olm has already used that message key, so the second decryption fails, and Android showed "a message could not be decrypted" with no message missing.

### Decision

1. The engine keeps the first 16 bytes of SHA-512 over each envelope it has decrypted, the latest 256 (`read_envelopes`, in the state file, `#[serde(default)]`).
2. An envelope whose digest is in that list is acked at once, without decryption and without a note.
3. Every other failure still goes to the status bar (amendment 1, decision 6).
4. Not in backups: like `synced_at`, it is a fact about this device.

### Limits

- A relay can only make us skip an exact copy of an envelope we have already read. It could withhold that envelope anyway.
- A repeat older than the latest 256 reads still shows the note.

