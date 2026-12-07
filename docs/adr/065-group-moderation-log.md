# ADR-065: a local moderation log for a group

Status: **Accepted (2026-12-07)**. Русская версия: [065-group-moderation-log.ru.md](065-group-moderation-log.ru.md). PLAN.md W7. Builds on [ADR-027](027-small-private-groups.md) (groups), [ADR-028](028-second-device.md) (devices and identity), [ADR-042](042-group-admins.md) (rosters and admin lists), [ADR-062](062-group-quote-author.md) (an id alone does not name a group message or its author) and [ADR-064](064-pinned-message.md) (the pinned-message register).

## Context

Members of a group can already receive and verify the important moderation facts: signed rosters and admin lists, authenticated goodbye messages, the direct removal notice, and pin writes from the main admin. Today those facts either disappear into the ordinary message flow or are not shown to non-admin members at all.

W7 adds a **local moderation log**. It answers simple questions: who added whom, who removed whom from the member list, who said they were leaving, who changed admin roles, and who pinned or unpinned a message.

The log is derived only after the engine has already verified and applied the underlying action. It is never sent. Nothing is added to `proto`, nothing is sent over the wire, and relay does not change.

## What the device can already verify

| Event | Existing evidence | Attributed author |
| --- | --- | --- |
| Member added to the roster | Accepted roster signed by `roster.admin`; the right to invite is checked against the accepted `AdminList` chain | Identity key of the roster signer |
| Member removed from the roster | Accepted roster or completed move signed under ADR-042 | Identity key of the roster signer, except resignations and handovers covered below |
| Member said they were leaving | `GroupLeave` inside the authenticated group session, with the sending device resolved to the member's identity key; for a resigning main admin, also the signed resignation in the next admin list | The member's identity key |
| This device was removed | Direct `GroupLeave` over the authenticated one-to-one session from the main admin | The main admin's identity key |
| Admin role granted or removed | Accepted `AdminList` signed by the main admin after the ADR-042 rights check | The list signer's identity key |
| Helper admin stepped down | Accepted `AdminList` signed by that helper | The helper's identity key |
| Main admin handed over | Accepted `AdminList` signed by the outgoing main admin, with the successor first | The outgoing main admin's identity key |
| Main admin succeeded after a resignation | Accepted successor `AdminList` carrying the outgoing main admin's signed `resign` | The outgoing main admin's identity key caused the change; the successor is the subject |
| Message pinned or unpinned | Authenticated group `Pin` body; the sender is accepted only if the identity behind that device is the main admin of the accepted admin list, as in ADR-064 | The main admin's identity key |

Reality is deliberately separated from intention. A roster addition proves that the signing admin added the key; it does not prove cryptographic consent of the added member. A roster removal proves that the signer removed that key from the member list; by itself it does not prove whether the member had already decided to leave. A `GroupLeave` body proves that the member said they were leaving. These are separate facts and are logged as such.

An assertion with no cryptographic or authenticated evidence is not written at all. The only partial exception is a catch-up gap described in section 4: the final roster itself is verified, so the resulting membership difference is recorded, but the actor is marked as unverified.

## Decision

### 1. Events in the log

The log contains these local events:

1. **Added** — actor, member, roster number. The signing admin added this member key to the member list. The initial roster seen when this device joins produces no entries.
2. **Removed** — actor, member, roster number when known. The signer removed this member key from the member list. The row is factual: it does not by itself claim a kick. If the member's authenticated goodbye was seen, that is a separate **Left** row.
3. **Left** — member, roster number when the proof is a roster signed by the member themselves; otherwise no roster number. The member said they were leaving.
4. **Made admin** — actor, member, roster number.
5. **Admin removed** — actor, member, roster number.
6. **Stepped down** — member, roster number.
7. **Handed over** — outgoing main admin, successor, roster number, and whether the outgoing admin left the group.
8. **Became main admin** — outgoing main admin, successor, roster number; used when the successor list carries the outgoing admin's signed resignation.
9. **Pinned** — actor, target id, target author's identity key, and the pin register's ordering time.
10. **Unpinned** — actor, the previous target id and target author when locally known, and the unpin register's ordering time.

When this device itself is removed, the verified direct notice from the main admin produces the **Removed** row even though the device will never see the removing roster; that row has no roster number.

When a verified handover or resignation itself accounts for the outgoing main admin leaving the member list, no separate **Removed** row is written for them: **Handed over** with the leave flag, or **Became main admin**, carries that fact and prevents the successor from being falsely shown as the remover. In the abnormal but valid case of a signer removing themselves outside those flows, the row is **Left**, not **Removed**, because the signer's own roster signature is the strongest available evidence of their choice.

Membership and role entries are written only for a roster that has become settled locally under ADR-042:

- an incoming roster or move counts when it passes verification and is accepted;
- a roster this device proposed counts when its echo or move completion makes it the accepted roster;
- a losing proposal is never logged. If its action is repeated on top of the winning roster, that later winning action is logged once at its new number.

Pin entries are written only when a verified pin write actually becomes the current pin register. A valid write that already loses the ADR-064 register race is an attempted write, not an effective moderation decision, and is not written. If a pin wins and is later replaced, both effective writes are present. An unpin stores the previous target when the local register still has it; if the target has already been lost locally, the unpin is still logged without the target. A pin written on this device is not logged when it is queued; it is logged only if its echo is accepted and becomes effective under the same rule, so a pin withdrawn before sending because the writer lost the role leaves no row.

Entries whose action fails verification — wrong signer, insufficient right, bad or stale `AdminList`, wrong group, forged pin sender, bad pin time, or malformed body — never enter the log. Duplicate delivery does not duplicate an entry. Roster and admin-list entries are naturally keyed by their roster/list number and subject. A pin entry is keyed by the pin register tuple `(at, writer key, target)` already used by ADR-064. A repeated goodbye in the same membership epoch — since that member's latest roster addition, or since this log began for a member already present then — is written once.

The event enum is local storage, not a wire format. Variant names `MemberMuted` and `MemberUnmuted` are reserved for W5 and are never produced by this ADR. W5 can add its fields to those variants without changing this log's existing rows.

### 2. Who the author is

Actors and subjects are stored as full Ed25519 identity keys internally. They are never keyed by message id, display name, or position in a list. For pin targets the pair `(message id, target author key)` is stored, following ADR-062.

Group messages authenticate a device key, while moderation rights belong to the identity. When a pin comes from a linked device, the log attributes it to the identity key that the accepted admin list authorizes, not to the device. The exact device is not shown: devices of one identity are interchangeable under ADR-028, and showing device keys would not help a member decide whom to trust.

At display time the engine resolves a stored key in this order:

1. this device owner's key — `you`;
2. a contact key — the contact name exactly as contacts show it;
3. otherwise a current or former group nickname, cleaned by the same `clean` path as every other displayed nickname, followed by the existing short fingerprint form;
4. if no name is known — the existing short fingerprint form.

Names are display labels only. They are not stored in log rows and are never treated as evidence. Full keys and full fingerprints are not printed in application logs or errors.

### 3. Order and time

Rows are ordered by when the underlying verified state became effective locally, not by sender clocks:

- membership and role rows follow accepted roster numbers and the `AdminList` chain;
- when one accepted object changes several keys, rows inside that object are emitted in a deterministic order: role changes by ascending admin-list number (inside one list, removals in key byte order and then additions in their order in `admins`), then member removals in key byte order, then member additions in key byte order;
- pin rows follow the pin-register order of ADR-064, subject to the rule that only effective writes are logged;
- rows from different mechanisms are appended in the order the engine accepts them. Their relative interleaving is local evidence ordering, not a protocol ordering claim: rosters and moves can travel by direct messages while pins travel in the group queue.

Each row also stores `learned_at`: the local Unix time when this device first learned the fact. The interface labels the time column as local time. `learned_at` is for human orientation only and is never used to reorder rows.

If two admins race, the log follows the roster that the membership rules make final. The losing roster contributes no rows. Therefore the membership rows converge with the final member list to the same extent that ADR-042 itself converges; the log does not invent a new consensus mechanism.

### 4. What a new member knows

The log starts empty when this device joins the group. The initial roster, initial admin list and initial pin register are state, not log entries. Even the roster carried by the accepted invite is a trust starting point rather than a transition this device witnessed, so it produces no retroactive row. Nothing before that moment is reconstructed, because nobody sends old history and no new wire message may exist.

A departing member who later rejoins starts a new empty log with the new local group state. Every linked device keeps its own local log.

If a device catches up after missing roster numbers, the final roster and admin chain may still be verifiable while the exact roster on which a membership change happened is not. In that case:

- role changes are still written from each verified `AdminList` in chain order;
- net member additions/removals are written once against the final roster number with the actor absent;
- the interface marks those rows as **attribution not verified** rather than guessing the signer.

This is the only form of unverified row. It is allowed because the net membership difference is still part of a signed final roster, while only individual attribution is missing.

### 5. Storage, limits and lifetime

`crates/engine/src/data.rs` stores the log inside `Group` as two fields following the existing serde pattern:

```rust
#[serde(default, skip_serializing_if = "Vec::is_empty")]
pub modlog: Vec<ModLogEntry>,

#[serde(default, skip_serializing_if = "is_zero")]
pub modlog_dropped: u64,
```

A `ModLogEntry` is logically `{ learned_at, event }`, where `event` is the enum from section 1. Keys are stored as keys, not names. The entry does not store message text, file metadata, full signatures, or copies of wire bodies. Roster numbers and pin-register ordering fields are enough to deduplicate and explain order.

The limit is **500 entries per group**. When a new entry would exceed the limit, the oldest entries are evicted and `modlog_dropped` counts how many were dropped. This is a bounded recent-activity log, not a complete audit archive.

Old state files open unchanged: both fields default to empty/zero and are not written back while empty. No migration is needed.

The group disappearing-message timer does **not** erase moderation rows. They contain no message text and exist precisely to keep moderation visible; the fixed cap is the storage bound instead.

**Clear history does clear the log for that group on this device.** A local log cannot be stronger evidence than the device owner's own data anyway, and a user clearing local history should not be left with a hidden parallel record of the same social facts. Future actions start the log again.

When the user chooses to leave a group, the log is erased once the group is marked as left. The read-only copy of ordinary messages may remain according to existing behavior, but its moderation log does not. When the user is removed, the log up to and including the removal remains visible in the read-only copy. The apps currently have no separate Delete group action for that copy, and this ADR does not add one; when such an action exists or the group object is otherwise deleted locally, the log goes with the whole `Group` object. Rejoining later starts a new empty log. WIPE and account deletion erase it with the rest of the state.

**Backup deviation from the W7 suggestion:** the moderation log is not included in backups. ADR-003 backups already strip conversations; the log is a compact but still sensitive copy of who interacted with whom and when. It is closer to stripped system history than to state needed to continue using the group. Unlike the pin register, old rows are not needed to interpret future writes. Excluding it keeps the backup smaller in sensitive metadata at the cost of losing past rows on a restored device. New rows still accumulate after restore. If the owner prefers continuity instead, keeping the fields in backups is a one-line change in the stripping logic, but this ADR recommends exclusion.

### 6. Interface and rule 18

Every member can open the log, not only admins. The evidence is already sent to every member or is derivable from state every member receives; restricting the menu would hide abuse from exactly the people who need transparency.

The only entry point is **Moderation log** in the existing group menu/information screen. There is no tab, badge, unread count, notification, banner, or trace on the main screen.

The screen is a simple newest-first list: `local time · who · what · whom`. It does not quote pinned message text; a pin row says at most that the target was a message by the target author. Rows are plain text with names cleaned through the same engine path as elsewhere. Buttons and menu items have no ellipsis. The empty state says that actions before the log's start are not known: it starts when this device joins the group and starts anew after Clear history or a rejoin.

The engine exposes display-ready rows through ffi so Android does not reimplement key-to-name resolution. Desktop and terminal use the same engine row view.

### 7. What relay and outsiders see

Nothing new. The log is never transmitted, requested, synchronized, or reconstructed on a relay. Relay sees only the already existing encrypted rosters, admin messages, group messages, moves and pin writes it already sees, with the same timing and sizes as before. Outsiders see nothing.

No new dependency, primitive, key, signature scheme, or wire format is introduced. The engine only stores facts after checks already required by ADR-027, ADR-042, ADR-062 and ADR-064.

## Consequences and honest limits

- This is local transparency for the member's own device, not cryptographic evidence for a third party. A user can edit or erase their local state, and rows do not carry the original signatures.
- The 500-entry cap means old moderation facts disappear even if the group lives long. `modlog_dropped` makes that visible internally, but the simple interface need not turn it into a counter or warning.
- A relay can delay, withhold or reorder ciphertexts and can fork what different readers see. The log then mirrors the group state that this device actually accepted; it cannot repair a fork in the underlying group protocol.
- A malicious main admin can still abuse powers the group protocol already gives them, including confusing direct moves. The log makes ordinary verified actions visible; it does not create consensus or prove intent.
- Because voluntary departure and roster removal are separate facts, a normal voluntary departure can produce both `Left` and `Removed` rows: the member's own goodbye and the admin's later roster cleanup. This is deliberate. Collapsing them into one inferred “left” or “kicked” row would make attribution depend on delivery order and would let a relay hide the goodbye to make a departure look like a kick.
- Conversely, a `Removed` row without a visible `Left` row is strong evidence of a kick under normal operation, but not cryptographic proof of intent: the goodbye may have been withheld or lost. The UI uses neutral wording “removed from the member list”.
- The local clock can be wrong. Order does not depend on it, but displayed local times can be inaccurate.
- A pin row proves that the writer was accepted as main admin when the write became effective. It does not identify which of that person's devices was used.
- Entries for membership changes across a catch-up gap can lack attribution. They are marked rather than silently trusted.
- On a device that was itself removed, the final row comes from the main admin's authenticated direct notice. The device cannot verify the removing roster after being cut off; no stronger local evidence exists.
- Restoring a backup loses prior log rows. That is the cost of excluding this metadata from backups.
- The threat model gains one sentence: every device keeps a bounded local record of the moderation actions it verified in a group; the record is never sent and follows the erasure rules here.

## Required implementation tests

1. Each event appears exactly once, including redelivery of the same encrypted body, roster, admin list or pin write.
2. Rejected actions — non-admin, bad signature, old admin-list number, wrong group, forged pin sender — produce no row and no panic.
3. A two-admin roster race leaves rows consistent with the final member list; the loser contributes nothing and a repeated winner appears once.
4. Two group authors with the same message id do not cause a pin row or target to be attributed to the wrong author.
5. Eviction keeps the newest 500 rows and increments the dropped count.
6. An old state file without the new fields opens unchanged and does not rewrite them while empty.
7. Leaving a group erases its log; deleting the local `Group` object erases it with the group (no separate Delete group UI is added by this work); Clear history clears it; a backup stripped by ADR-003 contains no log rows.
8. A catch-up gap marks net membership rows as unattributed instead of guessing.
9. A voluntary goodbye followed by roster cleanup yields the separate factual rows defined here, without duplicates on redelivery.

## Rejected alternatives

- **Sending the log or log entries to members.** This would need a new wire format and consensus rules, leak old actions to new members or require re-encryption of history, and violate the constraint that relay and proto must not change.
- **Storing original signatures or whole wire objects as proof.** Large and still not meaningful third-party evidence without the full chain and context. The device already verified them once.
- **Inferring one semantic row — either “left” or “kicked” — from the combination of goodbye and roster removal.** Attractive for brevity, but the protocol has no cryptographic ordering/intent marker linking the two facts. Neutral factual rows are harder for a relay to turn into false blame.
- **Only admins may open the log.** The underlying evidence is already visible to members, and transparency toward non-admin members is the point.
- **Applying the disappearing-message timer.** It would destroy the moderation record while providing little privacy benefit because rows contain no message text; the fixed cap is clearer.
- **An unlimited log.** Local metadata would grow without bound for no benefit to ordinary use.
- **A separate tab, badge or unread state.** Violates rule 18 and turns a diagnostic transparency feature into another thing competing for attention.
