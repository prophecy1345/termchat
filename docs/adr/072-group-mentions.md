# ADR-072: `@all` and mention labels in a group

Status: **accepted on 2026-12-11**. Date: 2026-12-11. Русская версия: [072-group-mentions.ru.md](072-group-mentions.ru.md). PLAN.md K6. Builds on [ADR-025](025-replies-edits-reactions.md) (`Understands` and unknown kinds), [ADR-027](027-small-private-groups.md) (private groups, Megolm, no history for a newcomer), [ADR-028](028-second-device.md) (devices), [ADR-030](030-keys-by-someones-word.md) (unknown kinds and unreadable messages), [ADR-042](042-group-admins.md) (admins and moderators), [ADR-065](065-group-moderation-log.md) (the local moderation log), [ADR-067](067-group-nicknames.md) (effective group names, mention matching and catch-up registers), [ADR-068](068-status.md) (do not disturb) and [ADR-069](069-group-emoji-pack.md) (a shared register written by the main admin). The relay protocol does not change.

## Context

Today a muted group can wake when a new text mentions the reader's effective group nickname; section 7 records a batch-processing defect in the current implementation. That rule works for one person. In a work group two cases are missing:

1. calling everyone in the group, as in `@all, release in ten minutes`;
2. calling one team inside the group, as in `@backend, CI is down`.

The first case needs no wire change: the word stays plain text and every receiver applies its own rule. The second case needs shared group state naming who belongs to which label, so it is a protocol change and therefore needs this ADR.

There is no presence in termchat. Mattermost's distinction between `@here` (people online) and `@all` (everyone) cannot be preserved without adding presence metadata, which PLAN.md rejects.

## Risks

- One word that wakes everyone is an abuse amplifier in a muted group.
- Admin roles can change while a message is in flight. The text carries no proof of the author's role at the moment of writing.
- A mention word or label can collide with a member's nickname.
- A label is social metadata. It must stay inside the group and must not become a profile field, a directory, or a way to search people.
- Label state is input controlled by another member. It needs strict size and character limits and must fail without a panic.
- A joining member has no old group history, so current label state needs a bounded catch-up path.
- Older clients must not break when the new body appears.

## Decision

### 1. `@all`; `@here` is only a synonym

Recognise **both `@all` and `@here`**, with exactly the same meaning: every current member of the group. `@all` is the canonical word in the guides. `@here` is accepted because people coming from Slack and Mattermost will type it; making it silent would surprise them. It does **not** mean “online now”, because termchat has no presence.

The owner chose both words on 2026-12-11; `@all` remains the canonical one in the guides.

The words are plain text. Nothing about them is added to the message wire format. Recognition is local to the receiving client and uses the same rule as `mentions` for nicknames:

- Unicode lowercase comparison;
- the next character after the word must be absent or must not be alphanumeric, `_` or `-`;
- therefore `@allison`, `@all2`, `@all-access` and `@here2` do not count, while `@all`, `@ALL` and `@here` before punctuation or the end count;
- the character before `@` is not examined, exactly as in nickname mentions today.

Only ordinary text messages (`Body::Message`) take part. Polls, events, files, edits, reactions, votes, system rows and moderation actions do not gain a mention exception. An edit that adds a mention later does not create a notification by itself.

This is local notification matching for a feature the receiver asked for, not content scanning for moderation or classification (ADR-006, rule 15).

### 2. Who may wake everyone

A mention of `@all` or `@here` breaks through a group mute only when the sending device resolves to a member who is in the receiver's current `admin_keys()`: the main admin or a helper admin. Moderators are not included. Their role is limited to content moderation; it does not include the group's administrative configuration or relay-token powers.

If the author is not an admin, the word remains plain text for the purpose of waking everyone. It can still be a personal mention of a member whose effective name is `all` or `here`; section 6 covers that collision.

The check is done once, when the message first enters the receiver's visible history, against the admin state already accepted by that receiver. It is not recalculated later. In the normal path the roster and the message travel in the same group queue order, so this approximates the order of events. A direct move or catch-up can still arrive in a different order. Because the text intentionally carries no role number or timestamp, the exact send-time role cannot be reconstructed. Consequences:

- a delayed message can lose its wake-all effect if the author was removed from `admins` before the receiver read it;
- a delayed message can gain the effect if the author became an admin before the receiver read it.

The exposure is bounded to the group itself and to at most four people already trusted with admin powers. Adding role metadata to every text would weaken the rule that a mention is plain text and is rejected.

### 3. Mention labels: one complete shared register

A **mention label** is a short name such as `backend`, plus the member identity keys it names. It exists only inside one group. It is not a personal profile field and not a capability role.

One plaintext kind is appended to `proto::Body` immediately before `Unknown`, keeping existing discriminants. `KNOWN_KINDS` becomes 57:

```rust
pub struct GroupLabel {
    pub name: String,
    pub members: Vec<Ed25519Key>,
}

Body::GroupLabels {
    group: GroupId,
    seq: u64,
    device: Ed25519Key,
    labels: Vec<GroupLabel>,
}
```

`labels` is the complete replacement state, not a delta. An empty vector is the reset. The register shape follows ADR-069:

```rust
GroupLabelsWrite {
    seq: u64,
    device: Ed25519Key,
    labels: Vec<GroupLabel>,
    broadcast: bool,
}
```

Inside Megolm, `group` must equal `GroupInner.group` and `device` must equal `GroupInner.sender`; a mismatch is dropped. One-to-one, the same body is only the catch-up copy of section 8. It is never valid inside `Copy` or `Note`.

`GROUP_LABELS_LEVEL = 17`. `UNDERSTANDS` rises to 17 only at the end of the implementation, in the audit S1 order: proto without announcing, engine, tests, apps, then the level.

### 4. Label limits and malformed input

Constants:

```rust
MAX_GROUP_LABELS = 16
MAX_GROUP_LABEL_NAME_CHARS = 24
MAX_GROUP_LABEL_NAME_BYTES = 64
MAX_GROUP_LABEL_LINKS = 64
```

A label is valid when all of these hold:

- `name` is 1 to 24 Unicode scalar values and at most 64 bytes;
- the first character is alphanumeric (`char::is_alphanumeric`); every later character is alphanumeric, `_` or `-`;
- names are unique after Unicode lowercase comparison; no Unicode normalization beyond that comparison is promised;
- `all` and `here` are reserved after the same comparison and cannot be label names;
- `members` is not empty, has at most `MAX_GROUP_MEMBERS` entries and has no duplicates;
- the sum of all `members` lengths is at most 64;
- `seq != 0`.

The size bound is deliberate: even the largest valid list is about 3.2 KB before envelope overhead, so a direct copy fits the 4096-byte bucket. At the same limit the group write also stays in the 4096-byte group plaintext bucket; smaller states use smaller buckets.

Static violations are `Error::Malformed` while decoding (`Error::TooLarge` where the existing style uses it) and errors when building. Trailing bytes and non-canonical postcard encodings remain malformed. A malformed write never replaces a good register and never panics.

`proto` cannot know the current roster, so it does not reject unknown member keys. The engine filters keys that are not current members when computing the effective labels. A removed member stops counting while outside the group. A label whose effective member set is empty does not wake anyone and is not shown, but it remains in the stored register for ordering and rejoin semantics. If the same identity later rejoins, a key still present in the shared register becomes effective again. This is acceptable because a label grants no power; it only affects notification matching. The main admin can remove the key explicitly when the social meaning differs.

### 5. Who writes labels

Only the **main admin** writes the label register: the first key in `admins`, as for the group name, timer, pin and group emoji pack. Helper admins and moderators do not write it. Any device of the main admin may write, because the role needs no relay token or extra signature, following the pin and group-pack rule.

A single logical writer avoids the cross-admin race that a helper-writable register would need. The transport already authenticates the sending device inside Megolm, and the receiver checks the identity behind it against the accepted admin list. A separate signature would not protect against the current main admin, who can replace the state anyway, and a stale signed state from a former admin is exactly what receivers must not accept.

When writing, `seq = max(stored seq + 1, now)` with a checked overflow, as in ADR-067 and ADR-069. Whoever has seen the current state beats it, and a state restored from a backup still wins.

The receiver applies a write to the effective register only when all of these hold:

1. the body passed section 4;
2. the sender's authenticated device key resolves to a current member identity through the roster's primary key or that member's accepted signed device list;
3. that member is the main admin of the receiver's accepted admin state at first read;
4. `(seq, device)` is strictly greater than the stored pair;
5. `seq` is not more than 24 hours ahead of the receiver's clock.

A write read after the signer stopped being main admin is dropped. No pending copy is kept for a write whose admin proof has not arrived; the writer must send again. This chooses revocation over late application, as the pin and group pack do. A handover or resignation does not erase the labels: the last valid state stays, and the new main admin can replace or clear it. Two devices of the main admin that write concurrently converge by `(seq, device)`. An exact repeat first held as a catch-up copy and later heard inside Megolm does not rewrite the value, but upgrades its provenance bit to broadcast.

When the main admin saves labels locally, the complete state is applied optimistically, as pins and group-pack writes are. The group keeps `labels_undo`, the register before the oldest unsent local write. If such a write is still unsent when a roster takes the role away, it is removed and the best previously valid state is restored: `labels_undo`, unless the complete broadcast baseline `labels_heard` of section 9 has a newer `(seq, device)`. That baseline can be newer when a valid broadcast arrived while the unsent local write was winning the visible register; using it prevents rollback from losing a write already verified from the group. The undo state is discarded when the pending write leaves the outbox; after that, losing the role cannot undo it through rollback. While an earlier complete `GroupLabels` body is still waiting in the group outbox, a newer local save replaces that queued body instead of adding another one. This avoids one padded group write per keystroke and, while the device or relay is offline, can collapse several member edits into one write. It does not delay or batch a write that was already sent. As with the group pack, a broadcast write whose echo has not been heard is queued again while the writer is still main admin and no copy is already waiting; resending the same `(seq, device)` is idempotent for receivers.

### 6. How labels and collisions affect mentions

Any current member may use a label in a text message. There is no author-role restriction for `@backend`: the main admin curates the list, but the point of the feature is that ordinary members can call the team. Abuse is handled by the existing member mute, removal and reporting paths. A label covering the whole group is not forbidden; it deliberately delegates an `@all`-like wake word to every member, so the main admin should not create one unless that delegation is wanted.

A label mention breaks through the receiver's group mute when all of these hold:

- the text has `@` followed by the label name under the section-1 boundary and lowercase rule;
- the label exists in the receiver's effective register at first read of the message;
- the receiver is a current member named by that label.

This uses the register accepted when the message is first read, not the register as it was when the author wrote it: a text carries no label snapshot. A delayed message can lose its label wake after a removal, or gain it after an addition. The race is bounded to current shared state controlled by the main admin and is preferred over adding ordering metadata to every text.

Personal nickname mentions keep their ADR-067 semantics. A message can wake the union of people matched by their names, by labels and, when section 2 allows it, by `@all`/`@here`. No sender or receiver learns anything outside the group from this matching.

The main admin's client refuses to save a label whose lowercase name collides with the effective base name of a current member. This is a local writing rule, not a decoding rule: receivers cannot prove that every other member's profile state is the same. A member can also change their group nickname later and create a collision. In that case the mention can wake both the labelled members and the person, exactly as two members with the same nickname can both be woken today. It never changes authorship.

ADR-067 section 4 gains one display rule: a member base name also receives the five-character fingerprint suffix when it collides case-insensitively with `all`, `here` or a current mention label. The suffix is only a display warning. Mention matching still uses the base name, as ADR-067 already specifies for member-name collisions.

### 7. Mute, do not disturb and batches

- A group mute lets through a personal mention, a label mention that names the receiver, and an admin's `@all`/`@here`. Nothing else changes.
- ADR-068 does not change: our own **do not disturb** suppresses all group notifications, mentions included. The per-contact “notify during do not disturb” mark applies only to direct messages, not to groups.
- Polls, events and their updates keep their current behaviour and do not use the mention exception.
- A message dropped because its author is under an active moderation timeout never reaches mention matching; the usual ADR-042 drop happens first.
- Unread counts still grow when a notification is suppressed.
- Role or label changes never create a retroactive notification for a message already read.

Existing implementation finding, recorded here rather than hidden: `Engine::quiet_muted` currently inspects only `g.messages.last()`. Usually one relay event carries one message, but when a newly arrived group key decrypts several `early` messages in one event, several alerts can be filtered using only the newest text. A mention in an earlier message can then be lost, and a mention in the newest message can keep alerts caused by earlier non-mention messages. Phase 2 must make the alert filter evaluate the message that caused the alert, or equivalently the exact newly accepted text rows, before implementing the wider rules here. This is a small local correctness fix, not a protocol change.

### 8. Joining members and linked devices

A newcomer receives no old group history (ADR-027), but labels are current shared state, like the group pack. When a device first appears in the roster or in a member's signed device list, the main admin sends one direct copy of the current non-empty register next to the first Megolm key share. The copy keeps the original `seq`, `device` and complete `labels` value.

`Group.labels_sent` follows the `profiles_sent`/`packs_sent` pattern: one copy per receiving device, serde-defaulted, cleared when that device leaves. Rotations, moves, reconnects and restarts do not resend the same state. ADR-073's `reshare_after_restart` also removes the restarted device from `labels_sent`, together with `shared`, `profiles_sent` and `packs_sent`, so a restored device receives the register again with the reshared key. Any device of the main admin that holds the register may send it; each sending device keeps its own `labels_sent`, so two online devices of one main admin can each send at most one copy. A copy is accepted only from the member who is the main admin in the receiver's accepted state. Before any broadcast write exists, a copy may create the register or replace an earlier catch-up copy only by the strict `(seq, device)` order. A locally authored write and a write received inside Megolm have broadcast provenance; only a one-to-one copy has catch-up provenance. A copy cannot replace a register already learned from a broadcast write. Once a broadcast write exists, later writes are accepted only inside Megolm.

A known contact below `GROUP_LABELS_LEVEL` is not sent a direct copy, and that skip does not mark the device as sent. Members whose level is unknown receive it. If the contact's known level later reaches 17, the main admin sends the current non-empty register then, to each current device of that member that has not received it; otherwise an updated client could wait indefinitely for the next label change. If the main admin is offline, the newcomer starts with no labels; the next broadcast write corrects that. The direct path can give different newcomers different first states, but the main admin can already write the shared state, and the 24-hour sequence bound limits poisoning. This is the same catch-up trade-off as ADR-069, with a much smaller payload.

### 9. Moderation log

Changing labels is a use of the main admin's power over shared group state, so verified broadcast writes produce local ADR-065 rows. Catch-up copies and the initial state seen when joining produce none.

Two event kinds are enough because labels are only sets of members:

```rust
GroupLabelMemberAdded {
    by: Ed25519Key,
    label: String,
    member: Ed25519Key,
    seq: u64,
}

GroupLabelMemberRemoved {
    by: Ed25519Key,
    label: String,
    member: Ed25519Key,
    seq: u64,
}
```

The effective register cannot be the log baseline, because the main admin's own write is applied there optimistically before its echo. The group therefore also keeps `labels_heard`: the highest `(seq, device)` heard from the group queue and the complete bounded `labels` value that came with it. It is the broadcast-side equivalent of `pin_heard`, not a second user-visible state.

When a valid broadcast body is read and its `(seq, device)` is greater than `labels_heard`, the engine diffs the labels in `labels_heard` (empty at first) with the body's complete labels, emits rows, and replaces `labels_heard`. Valid here means the section-5 sender, binding and clock checks; only the effective-register ordering check is set aside. This happens even when the body does not win the effective register because a higher local write is still waiting for its echo. A body at or below `labels_heard` produces no rows. A catch-up copy never updates `labels_heard` and produces no rows; if the same write is later heard inside Megolm, that broadcast is the first verified copy here and can produce rows.

Rows are emitted in a deterministic order: label names in byte order of their lowercase form, then member keys in byte order. Removing a label produces one removal row for each of its members; no separate label-lifecycle row is needed because empty labels are invalid. `seq` makes redelivery collapse under the existing exact-match deduplication and distinguishes a later removal from an earlier one.

Rows store keys and the label, never message text. `by` is the member identity behind the writing device, not the device key, following ADR-065. They follow the existing 500-row cap, are never sent, are cleared with the moderation log under ADR-065, and are excluded from backups with it.

### 10. Interface and rule 18

Mentions are part of ordinary conversation, so there is no feature switch and no new persistent element on the chat list or main screen. A `GroupLabels` write itself is not a chat message: it adds no feed row, unread count, sound, toast or notification. Its visible effect is the member list and the moderation log.

- Every member sees the labels of members in the existing **Members** screen/list, as short `@name` text next to the member. There is no badge, tab, unread count or banner.
- The main admin sees **Mention labels** in the existing member menu in the TUI, desktop and Android apps. Labels are edited for one member at a time. The form has one line with the member's labels separated by commas and **Save**. Commas are not part of names and surrounding whitespace is ignored. An empty line removes that member from all labels; a label left with no members is omitted from the complete write. Buttons and menu items have no ellipsis.
- The form is prefilled from the current register. Saving validates the section-4 limits and the section-6 nickname collision, rebuilds the complete register and queues one write. The outbox coalescing rule of section 5 applies.
- Ordinary members do not get an edit action. A non-admin cannot remove a label from themselves in the shared state in this first version; they can ask the main admin. Allowing self-removal would add a second writer per member and a conflict layer that the feature does not justify yet.
- There is no autocomplete and no mention highlight in the first implementation. If highlighting is wanted later, the engine should return mention spans so the TUI, desktop and Android do not grow three different parsers.
- After saving, the same status-line pattern as the group pack can say how many members are known to use an older app and how many are unknown. It must not block the save.

The owner accepts this rule-18 decision: mention labels are part of ordinary conversation, not optional complexity. The update adds no persistent element to the chat list or main screen. Its only new control is **Mention labels** inside the existing member menu for the main admin.

### 11. Older clients

`@all`/`@here` needs no `Understands` level because nothing goes on the wire. A client before this feature treats it as ordinary text and does not wake a muted group for it.

For labels there is no per-member gate for a broadcast in a group, as in ADR-057, ADR-067 and ADR-069: membership does not give the writer a reliable current capability list for every member. A client below level 17 therefore still receives the group ciphertext, cannot decode `Body::GroupLabels` inside Megolm and drops it. It keeps ordinary group operation, personal nickname mentions and its current view of member names; it simply does not wake for `@backend`. The level gates the direct catch-up copy, not replication of the group queue. Versions with the [ADR-030](030-keys-by-someones-word.md) amendment-1 fix do not show a missing-message gap for the unknown body; older versions can show the cosmetic unreadable/missing count already described in ADR-067. A one-to-one catch-up copy is ignored by the unknown-kind path. Nothing is sent to a contact known to be below level 17.

### 12. Storage, backup and erasure

The effective register and the bounded `labels_heard` baseline are stored in the encrypted group state with serde defaults, as the profile and pack registers are. Backups keep them: stripping the effective register would roll back `seq` and make later writes lose against the group's newer register; stripping the baseline would make pre-existing label memberships look like new additions in the first broadcast diff after a restore. `labels_undo` is stored with a serde default so a restart keeps the rollback state of an unsent write, but it is only rollback state for the outbox: when a backup is made while a label write is still unsent, the backup carries the state that rollback would restore rather than the optimistic pending write, and `labels_undo` itself is not carried. The register is current shared state, not conversation history, so **Clear history does not clear it**. The moderation log follows its own ADR-065 erasure rules.

Leaving a group, losing access after removal, deleting the local group object, WIPE and account deletion erase the register and its heard baseline with the rest of the shared group state, as the group pack is erased. A read-only message copy does not keep live label state; rejoining starts empty until the catch-up copy or the next broadcast arrives.

Label names and member assignments never appear in application logs, errors, push payloads or notifications. They are not sent to contacts outside the group.

### 13. What the relay and outsiders see

`@all`/`@here` adds no traffic.

A label change is one ordinary padded Megolm ciphertext in the group queue, replicated to readers as other group messages are. The relay sees its time, padded size, queue fan-out and the sending connection; it cannot read the label, the member keys or the fact that the ciphertext changes mention state rather than carrying other group content. A direct catch-up copy is one Olm ciphertext per device, usually next to the key-share burst that already reveals a join; a copy triggered by a level upgrade instead follows the contact's `Understands` update. Empty-state changes are the same padded size as other small group bodies.

Members of the group can read and copy the labels. Outsiders cannot learn them from the protocol. There is no catalogue, search or use of labels outside the membership of that group. The relay protocol, queue rules, padding buckets and frames do not change.

`docs/threat-model.md` and `.ru.md` gain one sentence in phase 2: the main admin chooses mention labels visible inside the group; changes are ordinary encrypted group messages, and relay sees only their timing, padded size and fan-out.

### 14. No new cryptography and no new dependencies

The change adds one plaintext variant inside existing Megolm and Olm sessions. vodozemac, Olm, Megolm, roster/device/admin signatures, relay frames, queue rules and padding rules do not change. No primitive is combined in a new way. No dependency is added.

## Required implementation tests

1. proto: round trip; canonical encoding; trailing bytes; `seq == 0`; empty, overlong, control, whitespace, punctuation and non-alphanumeric-start names; duplicate names after lowercase folding; reserved names; duplicate members; empty member lists; too many labels or links; nested `Copy`/`Note` rejection; the existing body/inner fuzz target covers the variant.
2. `@all`/`@here` from a main admin and a helper breaks a muted group; the same text from an ordinary member or moderator does not; `@allison`, `@all2` and `@here2` do not count.
3. `@backend` wakes a member named by the label and does not wake others; matching is case-insensitive and respects the continuation rule; a collision with a member name wakes both sides as specified.
4. Do not disturb suppresses personal, label and wake-all mentions; unread counts still grow; polls and events do not use the exception.
5. Several early messages decrypted after one key arrival are filtered per message, so an earlier mention is not lost and a later mention does not keep unrelated alerts.
6. A write from a non-admin, helper admin, moderator, former main admin, non-member or mismatched `group`/`device` is dropped; malformed input does not replace the register or panic.
7. Repeats, stale `(seq, device)`, concurrent writes by two devices of the main admin, future-dated writes beyond 24 hours, a lost echo requeued once, rollback through `labels_undo` and `labels_heard`, replacement of an unsent write by a newer save, backup restore and handover converge as specified.
8. A newcomer and a newly linked device receive the current register once; copies cannot replace broadcast state, a later copy can replace an earlier catch-up copy only by `(seq, device)`, an exact broadcast repeat upgrades provenance, copies are not resent after rotation or reconnection, a restarted device is removed from `labels_sent` with `shared`/`profiles_sent`/`packs_sent` and receives the copy again, and copies are not sent to a contact known to be below level 17 until that contact's level rises to it.
9. Removal from the group makes the key ineffective while outside; rejoining restores it only if the shared register still names it.
10. Moderation rows appear once per verified member addition/removal, never for catch-up copies or rejected writes, and survive redelivery only once; the control write itself adds no feed row, unread count or alert.
11. Old state files open unchanged; old clients continue group operation; `UNDERSTANDS` rises only after the apps are ready.
12. FFI exposes what Android needs; TUI, desktop and Android forms have no ellipsis and no new persistent navigation element.

## Consequences and limits

- `@all` is powerful but not exact under an admin-role race. The plaintext rule is deliberately preferred over role metadata in every message.
- The character before `@` is not examined, exactly as in nickname mentions today: `me@all.example` written by an admin wakes the group. This keeps one boundary rule, but an email-like string can be a wake word.
- A non-admin cannot remove a shared label from themselves in this version. This is a deliberate simplification; misuse is corrected by the main admin, member removal, mute or report paths.
- The first interface edits one member at a time. Removing a label from every member can take several saves in a large group; a group-wide editor is deliberately left out of the first slice.
- Labels can collide with nicknames after the fact. The fingerprint suffix warns people, but mention matching remains ambiguous, as it already is for duplicate nicknames.
- The complete register is last-writer-wins. If two devices of the main admin edit different members at the same time, the winning write can replace the other edit; the same person can save it again. Merging per label would need a second conflict rule for renames and removals.
- A joining member can miss labels until the main admin sends the catch-up copy. They still receive ordinary messages and personal mentions.
- An empty reset is never copied one-to-one because a newcomer needs no copy for the empty state. A device that was already caught up but loses that reset while offline can keep stale labels until the next broadcast write; the missing group traffic is visible as a gap or loss as it is for other group content.
- Every label change costs one group ciphertext replicated to readers; under these limits its plaintext padding is at most the 4096-byte bucket. Changes are expected to be rare. Offline unsent edits coalesce, but an online first setup can still cost one ciphertext per member save.
- The terminal still has no system group notifications; its local alert semantics change only where terminal alerts already exist.

## Rejected alternatives

- **Only `@all`, no `@here` synonym.** Cleaner, but silently failing a word people bring from Slack/Mattermost is worse for the K6 use case. The owner rejected this on 2026-12-11; `@all` is canonical either way.
- **Presence-based `@here`.** Requires online/last-seen metadata rejected by PLAN.md.
- **Unrestricted `@all` for every member.** Any member could repeatedly wake a muted group; restricting it to admins keeps the power with at most four already trusted people.
- **Labels in `Roster` or `AdminList`.** Those signed formats cannot be extended compatibly because postcard is positional, and membership truth would be re-signed for presentational metadata.
- **A signed companion bound to one exact admin list, as moderators use.** It would force a no-op roster/admin-list chain for many label edits and inherits the exact-list chain fragility. Labels need no power-bearing consensus; the ADR-069 register is smaller and sufficient.
- **Per-member self-removal or opt-out writes.** A second writer per member and another conflict register for a first version that can be handled by the main admin.
- **Autocomplete and highlight in the first implementation.** Useful, but larger than the notification feature and not needed for correctness.
- **Any relay participation, catalogue or cross-group reuse.** Violates rules 14 and 15 and adds nothing needed for a private group.

## Questions for the owner

The owner answered yes to all five questions on 2026-12-11:

1. `@here` remains a synonym of `@all`, with `@all` canonical.
2. Main admin plus helper admins are the author set for wake-all; moderators are not.
3. Any member may use an existing label.
4. There is no self-removal from labels in the first version.
5. Implementation is split into (a) wake-all and per-message alert correctness, then (b) labels.

## Rough implementation estimate

The split in question 5 keeps the first slice small: about 120–180 lines of Rust in the engine plus tests and guide edits, with no proto, FFI or app UI work.

The label slice, without documentation:

| part | estimate |
|---|---:|
| proto Rust, validation, negative tests and fuzz hookup | 180–260 lines |
| engine Rust, register, catch-up, mention logic, moderation rows and tests | 500–750 lines |
| ffi Rust | 60–100 lines |
| Android Kotlin | 170–260 lines |
| desktop egui | 150–230 lines |
| TUI | 140–220 lines |

Most of the cost is the three client interfaces and the compatibility tests, not mention matching itself.
