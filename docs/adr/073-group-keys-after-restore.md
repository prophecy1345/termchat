# ADR-073: group keys after a restored backup

Status: **accepted on 2026-12-11**. Date: 2026-12-11. Русская версия: [073-group-keys-after-restore.ru.md](073-group-keys-after-restore.ru.md). Builds on [ADR-003](003-duress-password.md) (backups and the duress password), [ADR-027](027-small-private-groups.md) (groups), [ADR-028](028-second-device.md) (devices), [ADR-042](042-group-admins.md) amendment 2 (keys through readers).

## Context

A backup holds the identity, contacts and groups, but no sessions: `Client::without_sessions` drops every Olm session and every Megolm group session. The comment there says members share keys anew. Until 0.71.1 nothing started that again:

1. **Our own sending.** The restored device had no outbound Megolm session for its groups. Every group message failed with "could not encrypt the group message" ("group: no session with this contact"). Found by the owner on Android after a restore on 2026-12-11. Fixed in 0.71.1 without a protocol change: `flush_group` starts a session for a joined group that has none, as the weekly rotation does, hands the key to every member, and requeues the messages that failed for that reason. Test: `the_admin_writes_to_the_group_after_restoring_a_backup`.
2. **What the others send.** The restored device also lost every member's inbound session. Members do not know that: they listed it in `shared` long ago and never send their key again. Their messages stay unreadable on the restored device until each member rotates (100 messages or 7 days after their session started, and only when they next write). In a quiet group that can be never.

This ADR is about point 2.

## Decision

### 1. The signal: a known peer starts a new Olm session

A restored device has no Olm sessions, so the first thing it sends to any member, over a chat or through a reader, starts a new one from a prekey. The receiving core already sees this (`Received::new_session`). The chat view already reads it as "they restarted the conversation (restored a backup?)".

The core gains one flag, `Received::restarted`: a new session from a sender with whom we already held one. No new message on the wire, no new `Understands` level.

### 2. The answer: hand our current key again

When `restarted` is set for a sender `k`, the engine, for every group that is joined, not moving, and has `k` among its device rows:

- removes `k` from that group's `shared`, `profiles_sent` and `packs_sent`;
- calls `share_key(g)`, which sends our key over the new session, or claims a key through `k`'s reader when we have no chat with them (ADR-042 amendment 2).

The key is the one `key_for` gives today: from the index `k` was given when they joined or at the last rotation. The restored device gets nothing it could not read before the restore.

### 3. Bounds

- Only devices that are in the group's signed roster get a key. A new session from anyone else changes nothing.
- At most one re-share per sender and group per hour (in memory, not saved). A peer that keeps starting sessions costs us one `GroupKey` per group per hour.
- A first session with a new peer is not a restart and sends nothing new.
- A new session whose message only hands us a group key we already hold is not a restart either. Every key share through a reader starts a new Olm session, so without this rule a rotation through a reader, and every answer to a restart, would bounce keys between two members once an hour. A rotation through a reader still costs one extra `GroupKey` back, and that answer counts toward the hour: a real restore by the same device within that hour waits for our next rotation.
- A device that only lost its Olm session, not its group keys, gets a key it already has. `group_member_key` keeps the existing session, so that is a no-op.

## Threat model

- **A stolen backup.** Someone with the backup file and its password can restore it on their own device. With this change, members hand that device their current keys, so it reads the group from then on. Without the change, it reads every one-to-one chat from then on anyway, and its own group messages already reach the group after 0.71.1. The backup and its password are the identity. ADR-003 says so, and the threat model will say it for groups too. The real device sees "they restarted the conversation" in each chat, and members see the same for that person.
- **The relay** sees one more Olm message per member and group after a restore: the same size and timing as an ordinary key share at a rotation.
- **No new cryptography (rule 1).** Keys travel as `Body::GroupKey` over vodozemac Olm sessions, exactly as at a rotation.

## Old clients

A peer on 0.71.0 or older does not answer a restart. Their messages stay unreadable on the restored device until they rotate, as before. Nothing breaks.

## Consequences

- Core: `Received::restarted`, set in the inbound-session branch when the contact already had sessions. About 5 lines.
- Engine: one function called after `receive` when `restarted` is set, plus the hourly bound. About 40 lines.
- Test: `a_member_reads_the_group_again_after_restoring_a_backup`. A member restores a backup and writes; the others read it. Then the admin, a contact, and a third member who is not a contact of the restored device write, and the restored member reads both: one key over the chat, one through its reader.
- Docs: `docs/guide/safety*.md` and `trouble.md`, where restoring is described: after a restore, group messages from others become readable once each member's app has answered. `docs/threat-model*.md`: the stolen-backup paragraph names groups.
