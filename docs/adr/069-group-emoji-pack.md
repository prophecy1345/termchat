# ADR-069: an emoji pack for a group

Status: **Accepted** (owner, 2026-12-10: main admin alone, path (a) with 16,000 bytes, no local hide, the pack stays when the main admin changes). Русская версия: [069-group-emoji-pack.ru.md](069-group-emoji-pack.ru.md). PLAN.md W11. Builds on [ADR-017](017-documents.md) (documents), [ADR-027](027-small-private-groups.md) (groups, Megolm, padding), [ADR-030](030-keys-by-someones-word.md) amendment 1 (unknown kinds), [ADR-042](042-group-admins.md) (signed admin lists, moderators), [ADR-061](061-emoji-packs.md) (packs: format, limits, canonical file, hash), [ADR-064](064-pinned-message.md) (a shared register shown to everyone), [ADR-065](065-group-moderation-log.md) (the log) and [ADR-067](067-group-nicknames.md) (the `(seq, device)` register and the catch-up copy, audit S1). The relay does not change.

## Context

Emoji packs are personal today (ADR-061). A pack reaches a friend as an ordinary document and is added only by their tap. In a group this means every member has to receive, check and add the same file, or `:pack/name:` shows as text for whoever skipped it. W11: one admin attaches one pack to the group; it reaches every member, their messages in this group draw its sprites, and the composer of this group has a tab for it.

This is a wire change (rule 2): shared state, inside the existing Megolm encryption, in the family of the pin (ADR-064) and the group profile (ADR-067).

## What was measured first

- **A group message is at most 16,384 bytes.** `GroupInner::to_padded` pads to `SMALL_BUCKET` and rejects larger bodies; the 64 KiB bucket is for `FilePart` only and never in a group (ADR-043, `GroupInner::from_padded`). One byte goes to the `0x80` pad marker. The group header (`sender` 32, `group` 16, kind 1, then the body's `group` 16, `seq` up to 10, `device` 32, option and length 4) is at most about 111 bytes. So a pack in one group message can be at most **16,272 bytes**. A direct (Olm) `Inner` has the same bucket and a header of about 137 bytes, so the same pack fits a one-to-one copy.
- **`MAX_PACK_FILE_BYTES` is 64 KiB, but no valid pack reaches it.** A canonical file is at most about 206 bytes of header plus 100 sprites of at most 36 + 16 × 17 = 308 bytes, about **31 KB**. A usual pack of 8×8 sprites is about 9 KB. With 16×16 sprites with 10-letter names, 16,000 bytes holds about 50 sprites.
- **The group catches a newcomer up through the key share.** A new device gets our Megolm key over Olm next to the first key share; ADR-067 hangs one profile copy on it, guarded by `Group.profiles_sent`, which survives rotations. There is no history for a newcomer (ADR-027), and ADR-064 deliberately gives them no pin.
- **Group documents exist** (`send_group_file`, 16,000-byte chunks, up to 1 MiB), which is how a pack is forwarded into a group today. They go into the feed as documents and have no register.

## Risks

- A member, a moderator or a helper admin attaches a pack by sending the body.
- Two devices of the main admin write at once; writes arrive in different orders; an old write returns after a removal.
- The main admin dates a write far ahead (`seq` near `u64::MAX`) so nobody can replace it (the poison ADR-064 section 4 bounds with 24 hours).
- A hostile pack: oversized, malformed, a decoder bomb (ADR-061 risk 1; rule 9).
- A pack changes what members see **without their tap**. This departs from ADR-061 section 8 ("nothing is installed automatically"); see section 5.
- State growth: every group may carry up to 16 KB; there is no cap on the number of groups.
- Relay load: a 16 KiB group message is replicated for every reader of the queue; a flood of changes fills the queue.
- Old clients do not understand the new kind.

## Decision

### 1. Who attaches

**Decision (owner, 2026-12-10): the main admin alone**, the first in `admins` of the admin list in force (ADR-042), as for the pin, the name and the timer (ADR-064 section 2). Not helper admins, not moderators. Each receiver checks, itself, at the moment the body is read, that the member behind the sending device **is the main admin** of the list **it has accepted**. Same trust chain as `Pin`, with no extra signature. A body from anyone else is dropped without a trace in the feed.

One person decides what is drawn over everyone's text, there is no overwrite between admins, and the receiver's predicate is one comparison. A helper who should attach is made main admin by handover, as ADR-042 already provides. W5-style widening to another role would need its own level, because a client of this ADR drops other senders' bodies.

### 2. How it travels: one body, the canonical file inside

Compared with the task's two paths:

| | (a) the file in the group body | (b) a document, the body names its hash |
|---|---|---|
| Size | at most 16,000 bytes (a message is 16 KiB) | up to the document limit; a 31 KB pack is 2 chunks |
| Register | one write is the whole state | the body and the document can arrive in any order or one can never come; a half state to handle |
| Catch-up | one direct copy | a one-to-one chunk transfer with acknowledgements, per newcomer |
| Feed | nothing (no row) | a document row appears for everyone, or a hidden kind of document is needed |
| New code | one `Body` kind | `Body` kind plus a hidden group document, matching and timeouts |

(a) does **not** fit at the pack limit of ADR-061 (31 KB at most, against 16.2 KB), but it fits a pack of roughly 50 sprites of 16×16 or 100 sprites of 8×8. **Decision: (a), with a group limit `MAX_GROUP_PACK_BYTES = 16_000`** on the canonical file, the same number as a document chunk. A larger pack is refused on the admin's device before sending ("this pack is N bytes; a group pack is at most 16,000"), nothing is split silently. The honest cost: a rich 16×16 pack of more than about 50 sprites cannot be a group pack; its author splits it in two, and members can still pass the whole file around as a document. If the owner wants the full 100 × 16×16, only (b) works, at the price in the table; this ADR does not choose it.

```rust
/// ADR-069: attach `pack` (the canonical file) to the group, or detach with `None`.
GroupPack {
    group: GroupId,
    seq: u64,
    device: Ed25519Key,
    pack: Option<Vec<u8>>,
}
```

Differences from the task's sketch (`seq`, `pack`), with reasons:

- `group` and `device` as in `GroupProfile` (ADR-067 sections 1 and 5): inside Megolm both are redundant and **checked**, in a one-to-one catch-up copy they name the group and the original writer's device, so the copy is byte-for-byte the same write and cannot be replayed into another group.
- `pack` carries the canonical bytes **as the sender's engine built them**; the receiver does not trust that.

`KNOWN_KINDS` becomes 56, the variant is appended right before `Unknown`. `proto` checks only what it can: `seq != 0`; `Some` is not empty and at most `MAX_GROUP_PACK_BYTES`; trailing bytes and non-canonical postcard are `Malformed`; the variant inside `Note` or `Copy` is `Malformed`. The pack check needs the engine (`check_pack`), so `proto` does not run it.

### 3. Checking on the receiver

On receipt, and again **before every draw** (and on state load, ADR-061 section 6), the engine runs `check_pack` on the bytes. It then stores the pack **parsed**, and what it forwards or copies is `canonical(pack)` rebuilt by the engine, never the received bytes (rule 9). It also requires that `canonical(pack)` equals the received bytes: a non-canonical file from a modified client is refused instead of silently fixed, so the sender, the receiver and the hash agree on what was attached.

A pack that fails is dropped as a whole: the register is **not** updated (an invalid write must not erase a good pack or win an order), the feed gets no row, and only the status line says "a group emoji pack was not accepted" (no content of the file, ADR-061 section 6). A stored pack that fails the check on load is kept, not drawn, counted, and replaced by the next valid write, as in ADR-061.

### 4. The register, order and races

Each group keeps one register, `GroupPackWrite { seq, device, pack: Option<Pack>, broadcast: bool }`, the same shape as the profile register of ADR-067 and with the same rules:

- Order is `(seq, device)` lexicographically; the write replaces the stored one only when strictly greater. A repeat and an older write change nothing. A removal (`None`) is a write too and **is kept**, so an older attach does not come back after it.
- Sending: `seq = max(known seq + 1, now)` with an overflow check, so whoever has seen the current state always beats it, and a state restored from a backup still wins (ADR-067 section 3).
- **A bound that ADR-067 did not need.** A profile write changes only the writer's own profile; a pack write changes shared state that the next main admin must be able to replace. A body whose `seq` is more than **24 hours ahead** of the receiver's clock is dropped, as for the pin (ADR-064 section 4). A dishonest main admin can date a write at most a day ahead, and anybody who has seen it still beats it with `known + 1`. The main admin's own devices are the only writers, so no cross-admin race exists.
- Main-admin check at read time (section 1). A write read while its sender is not the main admin of the accepted list is dropped. If the admin list reaches us **later** than the write, the write is dropped as well; the sender must attach again (same rule as the pin; the Megolm queue is read in one order by everyone, so this is rare).
- **The main admin changes (handover, resignation, removal).** The pack stays: it was valid when read (as the pin, ADR-064 section 5). The new main admin replaces or removes it. A late write of the previous main admin is dropped by receivers that accepted the new list.
- Two devices of the main admin at once: both bodies are valid; every device keeps the greater `(seq, device)`.
- Admins are never muted (ADR-042 amendment 5), so a mute needs no case here.

### 5. Where it lives on the receiver, and names

The group pack is **not** installed. It lives in the group's data, does not enter `emoji_packs`, does not use `MAX_PACKS`, and is not offered to Forward from the personal list.

- **Cap.** All group packs together take at most `MAX_GROUP_PACKS_BYTES = 256 KiB` of canonical data, the same number as `MAX_PACKS_BYTES` (sixteen full group packs). The number of groups has no cap today, so this one is needed. When a new valid write would pass it, the **register is updated but the pack is not kept** (state "not shown here: too many group packs"); the group shows `:pack/name:` as text and the status line says why. Leaving a group frees its share; there is no automatic eviction of another group's pack.
- **Names.** References stay `:pack/name:`. In this group the resolver first looks at the group's pack: if its `name` equals `pack` and it has sprite `name`, **it wins** over personal packs of the same name, whatever their hash. If the group's pack has no such sprite, the lookup falls through to personal packs as today. So a personal pack with the same name and other sprites is not broken. The pack picker marks the group's tab as the group's and, when a personal pack of the same name exists, marks that one as shadowed (ADR-061 section 7), and every pack list shows the author, version and short hash as for personal packs, so people can tell whose it is.
- **The honest cost.** The main admin can make `:mine/heart:` look different in this group than in the member's own packs; that is a pixel grid of at most 16×16, drawn inline, never a system event (ADR-061 risk 3). Messages are resolved when displayed, so a change of pack redraws old messages of this group (as installing a personal pack does, ADR-061 section 7). Forwarded or copied text stays the source `:pack/name:`.
- **A departure from ADR-061 section 8, stated plainly.** There, nothing changes what a device draws without a local act. Here the main admin of a group a person chose to join decides what `:pack/name:` looks like **inside that group**, without a tap. The scope is kept small: one group, one pack, only the pack's own name as prefix (it cannot override built-in `:name:`), nothing enters the personal list, leaving the group removes it. Open question 3 below.
- **Add to my packs.** A button on the group pack copies `canonical(pack)` into the personal list through the same `install_emoji_pack` (limits, hash dedup, a second press does nothing). Nothing is added by itself, and one group never feeds another.

### 6. New members

A newcomer's device gets the current state the way ADR-067 gives profiles, with one change that keeps the cost bounded.

- **Trigger.** When a device first appears in the roster or in a member's signed device list, next to the Megolm key share (`share_key` in `group.rs`, where `profile_copy_for` is called), **the main admin** sends one direct copy of its current register, **if it holds a pack**, to that device. `Group.packs_sent: Vec<Ed25519Key>` (serde default, reset when the device leaves, like `profiles_sent`) makes it once per device: rotations, moves, reconnects and restarts do not resend. The copy is `GroupPack` unchanged, with the original `seq` and `device`.
- **Why the main admin alone, unlike profiles.** Every member holds the same pack, so letting every member send would give a newcomer up to 31 identical copies of 16 KiB (about 496 KiB), and a group built one join at a time about 7.75 MiB to the newcomers. With one sender a newcomer gets one copy, 16 KiB, only for that device and not replicated to the readers of the group queue. If the main admin is offline, the copy comes when they are online and see the roster; until then the newcomer sees text.
- **Receiver.** A copy is accepted if its sender is the main admin of the accepted list and it passes sections 3 and 4. It may create or replace the register only while the receiver has accepted **no broadcast write** (the `broadcast` bit of ADR-067 section 5); after a broadcast write a copy never replaces it. A copy that does not name a current pack (`None`) is never sent: nothing to catch up on.
- **Below the level.** A direct copy is not sent to a known contact below `GROUP_PACK_LEVEL`; it would only be an unknown kind there. Group members who are not contacts have no known level and get the copy.
- **Honest limit.** As in ADR-067, the main admin can show a newcomer an older `seq` or a pack different from the group's: the direct copy has no group-wide consensus. The effect is bounded to that newcomer until the next broadcast write beats it, and to the 24-hour bound of section 4. The relay can fork or withhold group traffic anyway.
- Our own **linked devices** (ADR-028) are devices in the member's signed list, so they follow the same trigger. A linked device of the main admin is itself a writer and, once it holds the pack, a sender of copies for devices that appear later, each device once.

### 7. Moderation log

Two new rows, written by the engine after the write is verified and applied (not for catch-up copies, which are not history), in the manner of `MessagePinned` (ADR-065):

- `GroupPackSet { by, name, version, hash8, seq }`: "Alice attached pack garden v3 (a1b2c3d4)";
- `GroupPackRemoved { by, seq }`: "Alice removed the group pack".

`seq` makes two attaches of the same pack distinct, so the exact-match dedup of `modlog_push` still collapses repeats. The log is bounded (`MODLOG_LIMIT`), and no sprite or author text goes into it beyond name, version and the short hash. The pack's `author` is attribution text, not an identity (rule 14); it appears only where packs are listed.

### 8. Rule 18, rule 15

- **Group without a pack: nothing new.** No empty tab, no placeholder. Only the main admin sees **Group emoji pack** in the group menu, and only when they have at least one personal pack or the group already has one (no empty item). Everyone else, helpers included, never sees an "attach" action. It lists their packs, and **Remove** when one is attached (no ellipsis, rule 16). There is no switch (emoji are part of conversation, owner decision 2026-12-07).
- **Rule 15.** No catalogue of group packs, no link to download, no sharing of packs between groups without a person doing it: the only paths out of a group are a person's tap on **Add to my packs** and then an ordinary Forward of their own copy. The group pack is not forwarded from the group menu.
- Nothing is scanned or filtered: the check is format only (ADR-006).

### 9. Level, old clients, old files

`GROUP_PACK_LEVEL = 16`, `UNDERSTANDS = 16`. There is no per-member level in a group (ADR-057, ADR-067 section 9), so the main admin may always attach. A client below 16 cannot decode the kind inside Megolm and drops the ciphertext (ADR-030 amendment 1 gives no "missing" gap for clients with the fix); it sees `:pack/name:` as text, which is what ADR-061 already promises. When the main admin attaches, the engine looks at the known levels of the members who are contacts and the status line says how many are known to be older ("3 members' apps are older and will see text"), as `OLDER_APP` does in a chat; members who are not contacts are counted as unknown. Older clients drop the body without a crash.

Order, as audit S1 requires: `proto` without announcing, `engine`, tests, apps, and only then the rise of `UNDERSTANDS`.

### 10. Storage, backup, leaving

`Group` gets `#[serde(default, skip_serializing_if = "Option::is_none")] pub pack: Option<GroupPackWrite>` and `packs_sent` with `#[serde(default, skip_serializing_if = "Vec::is_empty")]`; an old file opens as "no pack" and a group without one is written as before. The pack is stored parsed; the canonical file is rebuilt when needed. The encrypted backup keeps the register with the group, as it keeps profile registers: stripping it would roll the `seq` back and later writes would lose to the group's. A backup that carries a pack carries up to 16 KB per group. When we leave, are removed, or delete the group (`lose_group_access` and the group's deletion), the register and the pack are erased; old messages go back to `:pack/name:` text. WIPE and the duress password erase it with the rest.

### 11. Relay and outsiders see

Ciphertext only. Honestly (rule 10):

- A change is one group message in the group queue, replicated for every reader. If the pack is above about 4 KiB it is in the 16 KiB bucket, the same as a document chunk in a group, and the relay **cannot tell it from a document**. A small pack falls in the 512 or 4096 bucket; a removal is in the 512 bucket. The relay sees a size burst and who wrote, as for any group message.
- 16 KiB times the readers (up to 32) is about 512 KiB of queue storage per change; the per-queue limit is 10 MiB, so about 640 changes fill it for a reader who stays offline. The engine therefore refuses a second change from the same device within 60 seconds. This is a courtesy against a client bug, not a defence: the main admin can already send other 16 KiB messages, and the relay's ingress budget (ADR-060) is the real bound.
- Direct copies are one Olm message per new device, in the 16 KiB bucket, next to the key-share burst that already shows a join.
- Members can read and keep the pack file. The pack protects nothing.

`docs/threat-model.md` gets one sentence in the groups section: the main admin chooses which pixels the group's `:pack/name:` references draw; and one in the metadata list: a pack change is a message of up to 16 KiB.

### 12. No new cryptography, no new dependencies

A new plaintext kind inside the existing Megolm and Olm sessions. vodozemac, the sessions, padding, the relay and `cargo deny` are untouched. The hash is the existing SHA-512 helper of ADR-061 (used for deduplication and the short id, not as a protocol).

## Consequences and honest limits

- A group pack above 16,000 canonical bytes (about 50 sprites of 16×16) cannot be attached. Splitting the pack is the way; the alternative (b) costs a lot more code for a rare need.
- A main admin who handed over leaves their pack behind until the new main admin replaces or removes it.
- The state of a newcomer depends on the main admin being online; until then they see text. A direct copy may be stale; the next broadcast fixes it.
- Members with too many group packs see text for some groups; there is no eviction.
- Groups of clients on different levels see different things; this is the price of no negotiation inside a group.
- A pack can be ugly or misleading; the checker bounds its format, not its meaning (rule 15).
- The terminal shows `:pack/name:` as text as before (ADR-061 section 1); its composer lists the group pack's sprites.

## Tests required for the implementation

1. `proto`: round trip; `Some(empty)`, over `MAX_GROUP_PACK_BYTES`, `seq == 0`, trailing bytes, cut short, inside `Note` and `Copy`, nested; the group `Body` fuzz target runs the variant; a full-size pack fits one `GroupInner` and one direct `Inner` bucket; one byte over is refused.
2. `engine`: the main admin attaches and a member draws it in this group and not in another; removal returns `:name:` text; a member, a helper admin and a moderator cannot, a body from any of them is dropped; a bad pack (wrong grid, an extra character, over limits, non-canonical bytes) is dropped and personal packs and the old group pack are untouched; a repeat and an old `seq` do nothing; two devices of the main admin at once, `(seq, device)` wins in either order; a handover keeps the pack and the new main admin replaces it; a late write of the old main admin is dropped; `seq` more than 24 hours ahead is dropped; removal is kept and an older attach does not return.
3. `engine`: a newcomer gets the pack once (not again after a rotation, reconnect or restart); only the main admin sends; a copy cannot replace a broadcast write; a copy from anyone else is dropped; a contact below the level gets nothing; a member below the level breaks nothing.
4. `engine`: a name clash with a personal pack goes to the group pack for its sprites and falls through for the others; **Add to my packs** copies the canonical file and a second press does nothing; group packs together over the cap keep the register and show text; leaving or deleting a group erases the pack; an old state file opens; the backup round trip keeps the register.
5. `engine`: the log rows; a catch-up copy writes no row; the second change within 60 seconds is refused locally; the menu item (main admin only) and the tab do not exist for a group without a pack; the "older apps" count.
6. `ffi`, TUI, desktop and Android: the fields and actions above; no ellipsis on any label.

## Rejected

- **(b) the pack as a document with a hash in the body**: a half state, a feed row, a chunked direct copy per newcomer.
- **Chunks of a pack inside several group bodies**: partial state and reassembly in the register for a rare large pack.
- **Putting the pack in the signed roster or admin list**: changes the signed bytes for every old client (as ADR-064 rejected for the pin) and a roster number per pack.
- **Every member sends the catch-up copy** (as for profiles): up to 31 identical 16 KiB copies per newcomer.
- **Sending the pack again on every connect or rotation**: no.
- **A pack for several groups, a catalogue, a link to download**: rule 15.
- **Installing the group pack into the personal list on receipt**: ADR-061 forbids automatic installation.

## Owner's decisions (2026-12-10)

1. **Who attaches:** the main admin alone (variant B), as the pin, the name and the timer.
2. **Size:** path (a), a group pack is at most 16,000 canonical bytes; a larger pack is refused on the admin's device before sending.
3. **The pack is drawn without a tap:** no per-member switch and no local "Hide group pack"; the departure from ADR-061 section 8 stays recorded in section 5.
4. **The main admin changes:** the pack stays; the new main admin replaces or removes it.
