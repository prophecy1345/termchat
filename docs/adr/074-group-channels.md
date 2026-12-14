# ADR-074: channels inside a private group

Status: **accepted 2026-12-12**; section 3 amended by [ADR-075](075-group-fan-out-pace.md); announcement channels added by the [I17 amendment](#i17-announcement-channels) 2026-12-13; slow mode and stage channels added by the [I16 amendment](#i16-slow-mode-and-stage-channels) 2026-12-13; a repeat broadcast after an upgrade by [amendment 3](#amendment-3-2026-12-14-accepted-by-the-owner-a-repeat-broadcast-after-an-upgrade) 2026-12-14. Date: 2026-12-12. Русская версия: [074-group-channels.ru.md](074-group-channels.ru.md). PLAN.md W1. Builds on [ADR-027](027-small-private-groups.md), [ADR-042](042-group-admins.md), [ADR-069](069-group-emoji-pack.md) and [ADR-072](072-group-mentions.md). No relay change.

## Context

A team wants to read releases in `#general`, follow replies to a build failure in `#dev` and silence `#random`. Everyone already has an invitation to the same group. W2 collects replies under one message. A channel collects many such conversations and has its own unread count and mute.

Two details of 0.73.0 constrain the design. In `crates/core/src/group.rs` **each sending device** has an outbound Megolm session for the group. In `crates/proto/src/lib.rs`, `GroupInner::from_padded` requires an exact postcard encoding. Adding a field to `Message` breaks old decoders even if the field has a default. Putting the only copy of the text in a new body makes old decoders skip the text.

## Risks

- A member can mistake silence for access control. Anyone with the group keys can read, copy and disclose every channel available during their membership.
- The relay can delay, drop or reorder a channel tag separately from its message. That can change which mute applies. Two sends consume queue space and rotation budget faster.
- A member can reuse an id or send invented channel ids. A stale admin device can overwrite a concurrent list edit. A filtered row number can refer to a different message after expiry.
- Deleting a channel could hide history, strand a draft or send a queued document to the wrong place. No channel operation can retract copies already read.

## Decision

### 1. Choose A, an encrypted channel id

Keep one group queue, one reader per device and the current vodozemac Olm and Megolm sessions. Each device shares its sending key as today. The engine files messages by channel after decryption. No channel membership, join operation or key change on create, rename, reorder, mute or delete. The creation form says **Everyone in the group can read this channel**.

| | A. Shared group sessions | B. Separate sessions per channel |
|---|---|---|
| Member outside the channel | Even a device that never opens it receives and can decrypt all its traffic. | With keys distributed only to authorised devices, an excluded device on the same queue sees ciphertext, session ids, sizes and timing. A group-wide list still reveals names. Prior readers keep old keys and copies. An authorised reader can disclose content. |
| Relay | Sees the sending connection, queue and readers, visible Megolm session id, times and padded sizes. A small frame followed by content can suggest a channel post. Neither name nor id is cleartext. | More distinct session ids let the relay cluster activity. Key-share bursts can suggest subsets and changes. Separate queues would reveal distinct reader sets. A shared queue still delivers to every reader. |
| Compatibility | Existing content bodies reach old clients once in the common feed. Only metadata is new. | Requires channel-aware key binding, membership and recovery. An old client cannot safely participate in a restricted channel. Sending a group-readable fallback would disclose it. |
| Implementation including tests | About 2,600–4,000 lines. | About 4,400–7,000 lines including the shared UI work. The extra work is mainly in core, key distribution, revocation and mixed-version tests. |

For D devices and N channels, a full round of sharing by all senders costs at most D × (D − 1) directed key deliveries in A, before retries. With 32 devices that is 992. In B with full overlap it is 992 × N, or 15,872 at 16 channels. For smaller subsets sum the same product per subset. Losing access requires rotating each affected sender session, including after a device revocation. New members must start at their join index in each session. The current four retained inbound sessions per sender in a group cannot cover 16 active channels.

A keeps the existing group rotation and removal rules. Its cost is per post instead. Section 3 adds one 512-byte plaintext bucket before encryption per non-default post, up to 32 reader deliveries, and one additional relay acknowledgement round trip. Fifty such pairs use the current 100-message rotation budget if there is no other traffic. A list change is one padded broadcast plus the usual catch-up traffic on joining. Timing, bursts and size buckets remain observable in both designs. Neither hides traffic analysis.

This proposal covers **A only**. Any future restricted channel needs its own ADR and fresh keys. It cannot make the history of an open channel private. Rule 1 applies throughout. No new cipher, signature scheme, key derivation or dependency.

### 2. One ordered list per group

Reserve the all-zero 16-byte id for `#general`. It exists implicitly, always comes first and cannot be renamed, moved or removed. The **main admin alone**, on any of their current devices, creates, renames, removes and orders the other channels. Helpers can invite and moderators keep their moderation powers. Neither can change the list. Use `Group::main_admin()`. Before the first admin list this is the roster admin. Afterwards the first key of the accepted signed admin list decides even when another admin signed the roster.

Append two body kinds immediately before `Unknown`. At level 17 there are 57 known kinds. Reserve tags 57 and 58 and level 18 for W1, raising `KNOWN_KINDS` to 59 and `UNDERSTANDS` to 18 if still free at implementation.

```rust
GroupChannels { group: GroupId, seq: u64, device: Ed25519Key, channels: Vec<Channel> }
ChannelOf { channel: [u8; 16], target: ChannelTarget }
```

`Channel` holds an id and a name. `ChannelTarget` has four alternatives, `Message(u64)`, `Poll(u64)`, `Event(u64)` and `File(u32)`. The enclosing `GroupInner` binds group and sending device. Only `GroupChannels` also travels directly over Olm for catch-up. Reject both inside `Copy` and `Note`, and reject direct `ChannelOf`. Neither is a chat row, a script record or an alert.

- At most **16 live channels including general**. The vector holds 0–15 entries in display order. An empty vector resets the group to general and retains its version. Generate a fresh random nonzero 128-bit id as for group ids. Renaming preserves the id. Reusing a name gets a fresh id.
- A name has 1–24 Unicode scalar values and at most 64 UTF-8 bytes. Use Unicode alphanumeric characters with ASCII `-` and `_` allowed after the first character. Reject unsafe characters, whitespace and any `#`. The UI draws the single leading `#`. Reserve `general`, `all` and `here`. Reject reserved names and duplicate names under Rust `str::to_lowercase`, including `Dev` and `dev`. No Unicode normalisation or guarantee against lookalikes.
- Check on send and receive. Reject the complete write on invalid input, zero sequence, zero or duplicate id, excessive count or invalid name. Bound lengths before allocation. Even 15 × (16 + 1 + 64) = 1,215 bytes of entries fit with either header in the 4,096-byte bucket. Reject trailing bytes and noncanonical encodings. A tag with the zero id is invalid.

### 3. One readable copy of each post

For example, a message in `#dev` travels as two ordinary group sends from the same device. First comes `ChannelOf(dev_id, Message(42))`, then the unchanged `Message` with id 42. Only the latter contains text. A poll, event or document uses its own target kind. A file needs one tag before chunk zero. General and all existing history need none. No prefix in text, Markdown, a filename or an id. All existing payload limits remain available.

**Sender.** Save the selected id with the queued row. In `flush_group` and `send_group_chunks`, send the tag first and wait for its own `Accepted(client_id)` before releasing the content. Persist ratchet advances before sending. Give content its own client id. Only its usual acknowledgement can complete the send. A failed save, refusal or disconnect during the tag step leaves the content available for retry with a fresh tag. After a move recheck access and resend the tag on the new queue. Never send to general on failure. Keep existing content retry and file pacing rules. Recheck the group timer, membership and moderation timeout at transmission.

**Receiver.** Treat tags as user content for the ADR-042 timeout on send and receive. After authentication and the member checks, remember a tag under (group, sending device, target kind, target id). A matching creation consumes it once, including a dropped or duplicate creation. Bind the id to the stored row, including an incomplete file. Other chunks follow the existing assembly checks. Another device, even of the same member, cannot supply the tag. Ignore identical repeats and keep the first pending value on conflict. Ignore later tags for an existing row. Save pending tags with replay state before acknowledging delivery. Keep at most 50 per device, evict oldest first, expire after 14 days and clear on device removal, move or history clearing. Apply existing duplicate checks across the whole group.

**Failure cases.** A tag alone displays nothing. A creation without a tag appears immediately in general, except for a resolved reply in section 5. A dropped or late tag can therefore bypass a channel mute and different placement on two devices. An unknown nonzero id with a valid tag keeps the content accessible under section 6 until the list arrives. It never creates a channel. No second notification on resolution. Never wait for metadata to show readable content.

**Older clients.** Group membership gives no reliable capability table for every device. Broadcasts cannot depend on `Contact.understands`. [ADR-030](030-keys-by-someones-word.md) amendment 1 clients skip the new kinds without a gap. Earlier builds may show an unreadable counter. A level-17 client gets one ordinary feed with the original bodies, edits and files, its existing group mute and one pin. Older levels retain their existing limits for polls and events. An upgrade cannot reconstruct tags skipped earlier. [ADR-033](033-scriptable-private-groups.md) sends to general and receives the original group texts from all channels, with the existing independent fetch markers and acknowledgement rules.

The pair is not atomic. As today, missing keys, eviction and relay refusal can prevent delivery. In particular the current `MAX_EARLY = 50` holds only 25 pairs before a key arrives. Test this pressure explicitly. On upgraded receivers allow up to 100 frames with at most 50 larger than 1 KiB, regardless of arrival order. This bounds the extra storage to 50 KiB of ciphertext. Old receivers keep their original cap. No delivery guarantee beyond the existing transport.

### 4. Register, joining and moderation log

Follow `crates/engine/src/labels.rs`. A write replaces the entire vector. Use `seq = max(previous + 1, now)` in Unix seconds with checked addition. Compare `(seq, device)` lexicographically. Accept only a strictly higher pair, at most 24 hours ahead. On first read require the right group, current access, the authenticated sender mapped to the current main admin through the roster or signed device list, and `device == sender` on Megolm. Reject unproven or former admins immediately. Authority comes from the signed admin chain and authenticated delivery. No extra signature or change to signed roster bytes.

Concurrent saves on two devices can lose an edit. Show the winning list. Keep the last accepted state across handover. Coalesce unsent local saves, preserve the value before the first in `channels_undo` and display the new list optimistically. Wait for the group echo before enabling posts to a newly created id. On loss of role remove unsent writes and restore the greater of undo and `channels_heard`. Discard undo once sent. A higher accepted write supersedes pending changes. Requeue an unheard local broadcast once on restart while still main admin. A persistence failure must leave the prior state recoverable.

**Catch-up.** Each main-admin device sends the latest confirmed register, including a versioned reset, once per receiving device alongside the first key share over Olm. Use the contact, linked-device and reader paths. No copy for an untouched group. Keep the original writer and sequence. Skip known levels 1–17 without marking sent, try unknown levels and catch up on upgrade. Clear the per-device sent mark on departure and on [ADR-073](073-group-keys-after-restore.md) re-share under its hourly bound. No extra history, pin or earlier key index. Recheck membership at send time.

The direct sender must currently represent the main admin. A copy may advance an earlier copy only until a local or received broadcast exists. An identical broadcast upgrades provenance. Copies never update the log baseline. A newcomer can wait for the main admin or the next broadcast. A restored device with an older broadcast may also need that next broadcast. A direct copy cannot roll back a verified list.

**[ADR-065](065-group-moderation-log.md).** Diff each higher verified Megolm write, including own echo, against the complete highest broadcast `channels_heard` (initially general alone), even under an optimistic local write. Advance that baseline once. Emit `ChannelRemoved`, `ChannelCreated`, `ChannelRenamed` in that order, sorted by id within kind, then one `ChannelsReordered` if the relative order of surviving ids changed. Record actor identity, version pair, affected ids and relevant old/new names. A rename never becomes a delete/create pair. Direct copies, tentative changes, repeats and broadcasts below the baseline make no rows. The first broadcast after a copy can describe existing channels. The log records what this device heard, up to 500 local rows, with no message text, transmission or backup.

### 5. What belongs where

Keep one `Group.messages` history and the existing group-wide id spaces. Add a defaulted channel id to `Msg`. Filtering is a view. Revalidate group, channel and stable message key at action time. Never use a filtered index to mutate the original history.

| Operation | Scope |
|---|---|
| Text, Markdown, documents, [polls](057-group-polls.md), [events](066-group-events.md) | The selected channel at creation. Forwarding creates a fresh post at the chosen destination. Documents stay opaque with existing size, decoder and explicit-open rules. |
| [Replies](025-replies-edits-reactions.md) and W2 | Send in the root's channel. Apply [ADR-062](062-group-quote-author.md) once across the group. A uniquely bound parent supplies the channel even for an old sender. On an explicit conflicting tag keep the text in its tagged channel with no quote or thread link. Missing or ambiguous parents stay unresolved. Clear `reply_to` on conflict so the load-time binding pass cannot restore the link. |
| Edits, deletes, moderator deletes, reactions | Follow the stored target. No retagging. Preserve author, role and tombstone checks. A legacy reaction lacks the target author. On an id collision clear marks for that id and ignore ambiguous reactions so a later expiry cannot transfer them to the surviving row. |
| Votes, close, RSVP, time changes and cancellation | Follow the original author and id. Keep existing permissions, reminder lifecycle and notification rules, applying the target channel's mute to alerts. |
| [Pin](064-pinned-message.md) | One per group, main admin only. The bar in every channel names the destination when known. Open the target channel and thread if present. No jump or text when the target is unavailable. |
| Membership, roles, timeout, timer, profiles, emoji pack, mention labels, moderation log | Group-wide. A timeout applies everywhere. Keep group system rows in general. No channel roles or local override of moderation. |

### 6. Removing a channel and keeping history

Removal drops the id from the live list. It sends no message deletes. One **Earlier channels** view in group history shows all locally held rows whose nonzero ids are absent, including late posts and messages received before catch-up. Group them by id, with a short distinguishing id when no name is available. Derive this view from retained rows. Never allocate an unbounded list of channels from incoming tags. A winning list containing the id restores its view. A reused name cannot collect the old rows.

Reading, searching and existing target updates still work. Disable new posts and replies there. Keep author and moderation deletion available. A device with a stale list can still post. Preserve drafts and queued or scheduled work with the original id. Stop unsent creations, show the failed destination and allow explicit recovery or cancellation. Finish an already started file under its original id subject to group access. Never silently retarget a draft.

Existing group expiry, retention and local **Clear history** cover every channel, including earlier ones. Keep the existing exception for in-flight work. Clear history resets counts and the log and preserves the live register. Erase live channel state, pending tags and mutes on leave or removal. A retained read-only history keeps row ids. Local group deletion, WIPE and account deletion erase the corresponding data.

Store additions with serde defaults in encrypted state. A backup keeps the confirmed register, heard baseline and active mute preferences. Apply the unsent-write rollback to the backup copy first. Strip undo, pending tags, channel send state, rows, drafts, scheduled work, unread counts and log in `strip_conversations`. Reset catch-up bookkeeping on restore. A backup made before deletion can contain the previous list. Nobody can erase another member's exports.

### 7. Unread counts and silence

Track the open (group, channel) and local unread counts in the engine. Replace whole-group resets in the TUI, desktop and `ffi::open_group` with the same engine operation. Migrate the old unread total and draft to general. Count each accepted incoming row outside the open view once, including thread replies and completed documents. Opening a channel clears only its count, including its replies. Opening earlier history clears that aggregate. The group list sums all channels, including muted and earlier rows. On a list change transfer outstanding counts with their ids. If the open channel disappears, close its composer and return to the selector or the group list without marking another feed read. Bound unknown-id accounting by retained rows. No unread increment for metadata, own echoes or updates.

A group mute **or** a channel mute silences the row. Use the existing mute durations. Earlier channels without a live preference follow group mute alone. Unmuting either leaves the other in effect. Mutes are local per device and keyed by id. Evaluate each new row separately, including batches decrypted after a key arrives. Apply moderation first. Then apply the [ADR-072](072-group-mentions.md) exceptions to both mutes at first read. Personal mentions and matching labels work for any member. Only main and helper admins can wake everyone with `@all` or `@here`. The audience is group-wide, even from `#dev`. Only that channel gains an unread and there is at most one alert. No such exception for non-text updates.

[Do not disturb](068-status.md) suppresses every group alert, mentions included. Direct-contact exceptions never apply. No retrospective alerts on list, role or label changes. No names or ids in push payloads, notifications, errors or diagnostic logs. Use a local reference for navigation after unlock.

### 8. Interface and privacy

Channels are part of group conversation under rule 18. With general alone keep today's feed, header and group list. No empty selector, tab, badge or switch. The main admin starts from **Create channel** inside existing group management. Show **Earlier channels** only when there is retained material. With two live channels show the current destination above the composer and counts in the selector. Keep drafts by id. Switching closes the thread and clears reply mode without losing typed text.

The chat list shows a group's channels when it has at least two live channels or retained history under **Earlier channels**. Selecting a channel opens that feed and uses the same unread count as the selector. The list starts expanded and selecting the group name toggles it in client memory only. This changes no protocol messages.

- **TUI** opens a list from group actions. Arrows and Enter select, Esc returns.
- **Desktop (egui)** uses the group header as a keyboard-accessible selector. The existing group menu holds management actions.
- **Android** opens a list from the group title. Back returns from thread to channel, then to group navigation. Expose the destination, mute and unread count to accessibility services.

Use **Rename**, **Move up**, **Move down**, **Delete** and **Mute channel** without ellipses. Confirm removal with the history rule. The engine builds W2 threads on change from same-channel edges. In-channel search limits the rows before applying the result limit. [ADR-071](071-search-all-chats.md) global search visits each eligible row once and opens the channel or earlier history, then the thread. Recheck the target after expiry. No disk index or search over channel names.

A name describes a topic inside E2EE. Rules 14 and 15 exclude personal fields, public channels, separate invitations, directories, discovery and scanning content for moderation. Keep rule 9 for documents and links. Members can type identifying text despite the naming rule. Only existing group access conveys channel state.

## Required implementation tests

1. Round-trip both kinds and the direct register. Pin old discriminants and bucket bounds. Reject invalid contexts, noncanonical bytes, truncation, trailing input, forged lengths, duplicate ids, reserved and case-colliding names, unsafe characters and zero sequence. Test 15/16/17 live channels, 0/1/24/25 Unicode scalar values and 64/65 bytes. Fuzz both decoders.
2. Use the previous decoder and a mixed group. Read text from general and another channel, edits, a poll, an event and a maximum-size file exactly once. Check old state, upgrade, a legacy reply, scripts, unknown kinds and the next readable message.
3. Exercise late and duplicate acknowledgements after retries, save failures, rate limits, disconnects, moves, missing keys, 50 pairs before a key, rotation between frames, replay, wrong device, missing, conflicting, late and orphan tags. Bound memory. Measure a 32-device burst. No false success or lost queued content.
4. Test helpers, moderators, revoked devices, handover, clock bound, overflow, concurrent saves in both orders, rollback under a higher heard value, own echo, restart, reset, log order and cap. Check direct copies via every path, upgrade and restore without past messages.
5. Cover cross-channel id collisions, unresolved and conflicting quotes across restart, deleted roots, ambiguous reactions, moderator tombstones, file assembly, reminders, poll and event updates, pin navigation and stale search hits.
6. Cover removal and name reuse with unread replies, drafts and in-flight work. Check expiry, clear, backup inspection, restore, leave and WIPE. Check group/channel mute combinations, all mention roles, DND and mixed early batches.
7. On all three clients verify the unchanged single feed, accessible selection, draft and reply reset, destination after a rename or deletion, filtered actions after expiry and private notifications.

## Consequences and limits

Later, when versions without W1 are gone, the two sends can become one wrapper body. That needs its own amendment; nothing changes now.

W8 still needs a separate assessment of key sharing and queue load at 100–200 members. A avoids multiplying keys by channel count but extra frames still reach every reader. K2 can reuse ids and views where the whole organisation shares access. Neither larger groups nor restricted organisation channels are approved here.

## Rejected alternatives

- B solves subset confidentiality at a cost W1 does not require. Hiding a channel in the UI cannot provide that property.
- A wrapper around the only copy, a trailing field or a text prefix would respectively hide content on old clients, break exact decoding or change user data and script output.
- Separate groups split invitations, roles and history management. Per-channel pins require a new register and would disagree with legacy unpin actions.

## Rough implementation estimate

Approximate changed lines including tests, excluding generated bindings and guides.

| Part | Lines |
|---|---:|
| proto, validation, compatibility fixtures and fuzz | 240–360 |
| engine, register, send and receive, storage, alerts, search and tests | 1,250–1,850 |
| Rust FFI | 140–220 |
| Android Kotlin | 350–550 |
| desktop egui | 310–500 |
| TUI | 310–520 |
| **A total** | **2,600–4,000** |

First land decoding, register, catch-up, persistence and mixed-version tests. Then complete routing, retries, unread counts, mute and navigation in the engine and FFI. Enable creation and publishing with all three clients together after the compatibility tests pass. Update both guides and threat models then. No implementation before owner approval and a separate task.

## Questions for the owner

1. Accept A with group-wide visibility and one extra send per non-default post, including possible fallback to general when a tag is missing?
2. Keep list changes with the main admin, general fixed first, 16 channels in total and names up to 24 characters?
3. Keep earlier history readable, one group pin and group-wide mention audiences with the same exceptions to both mutes?
4. Treat channels as ordinary group conversation with a selector only from the second channel and launch creation on all three clients together?

The owner answered yes to all four questions on 2026-12-12. The work is split into three slices: wire format and register, then engine and FFI, then the three interfaces and guides.

## I17. Announcement channels

**Amendment accepted by the owner 2026-12-13.** The owner answered yes to all three questions: `#general` stays open and helpers publish, thread replies are allowed, the mixed-version limits are accepted. Changes sections 2–8 only as specified below. The single-frame format from [ADR-075](075-group-fan-out-pace.md) applies.

### I17.1. Channel setting

Each explicit channel entry has an `admins_only` flag, off by default. Only the main admin (`Group::main_admin()`) can change it through the full register write in section 4, just like names and order. A helper cannot change even a single flag. Implicit `#general` always allows ordinary conversation subject to group moderation. It has no list entry and stays available to older clients and scripts.

### I17.2. Who can publish

The main admin and helpers can publish announcements, matching `@all` and `@here` in ADR-072. A moderator role alone grants no publishing rights (ADR-042, amendment 5). After membership and device checks, the engine maps the authenticated Megolm sender to an identity under section 4 and checks it against the current `admin_keys()` from the accepted signed admin list. Before the first list, use the signed roster admin. An unproven role grants no publishing rights.

### I17.3. Engine checks

Check the channel and permission for the action at enqueue and transmission, including retries and scheduled sends. On loss of permission stop the send and keep the draft or job for explicit recovery or cancellation under section 6. Never change the destination.

The receiver resolves the channel using `InChannel` and the binding rules in section 5. Discard a forbidden action before history insertion, file assembly, script output, unread counts, mentions or alerts. No placeholder or diversion to `#general`. Keep normal replay protection and delivery acknowledgements. Decide on a file at chunk zero. Later chunks can only continue an accepted transfer under existing rules.

### I17.4. Actions by non-admins

| Action | Decision |
|---|---|
| New text, Markdown, forward, document or image, new poll or event | Deny. Each creates a standalone feed entry. |
| Reaction, vote, RSVP | Allow under section 5. These update an existing entry. |
| W2 text reply | Allow in a thread. Members can discuss an announcement while keeping the feed for new posts. |
| Edit and delete | Authors may edit their own thread replies and delete their own messages within existing permissions. Editing an older top-level text requires publishing rights. Preserve moderator deletion rights. |
| Close own poll, reschedule or cancel own event | Keep section 5 author permissions even after a role change. |

The W2 exception requires a unique binding to an available root in the same channel under ADR-062 and W2. A `reply_to` alone is insufficient. Apply the new post rule to conflicting, cyclic, missing or ambiguous links. If the link later disappears, a reply admitted under this exception stays a reply and never enters the main feed, even after restart. Group restrictions including moderation timeouts apply in threads too.

### I17.5. Delivery order

Decide once at first processing of the decrypted action using this device's latest confirmed register and current roles. A tentative local form change has no effect on reception. Ignore sender timestamps. Posts accepted before enabling the flag or receiving a role revocation remain. After revocation discard the former admin's next post while the flag is on. Turning it off or promoting a member never restores discarded posts. Section 6 of the original decision covers unknown ids. A late list can reveal an already accepted row in the channel. Devices can disagree on history.

### I17.6. Consequences and limits

Keep `GroupChannels` (57) for unrestricted lists including resets. Decode every flag in such a write as `false`. Exact postcard encoding precludes extending the old vector in place. When any flag is on, send `GroupChannelsV2` instead (59, `Understands` 19 if free). Keep the same fields in order with a mandatory `admins_only: bool` after each entry's name. Keep section 2 bounds and checks. Reject V2 with all flags off. Both formats replace one register ordered by the same `(seq, device)`. Olm catch-up preserves the winning format and section 4 rules. For V2 skip known levels below 19 without marking sent and try unknown levels. Broadcasts never depend on member levels. A client that accepted an older list over Megolm before upgrading needs the next broadcast to learn missed flags under section 4.

**Clients enforce this rule.** A modified client can still send a post. Neither Megolm nor the relay prevents it. A level-18 client skips V2 and displays a non-admin post normally under its last known list or in Earlier channels. It can miss a rename too. Older clients without W1 skip `InChannel` itself (58). A higher write under section 4 from an older main-admin device clears restrictions. Members still see each other and can read all channels. Keys, membership and relay-visible metadata stay the same. The flag is encrypted and there is no separate queue.

### I17.7. Interface

In the TUI, desktop and Android, only the main admin sees **Only admins can post** in the channel creation and edit form. In a restricted feed everyone without publishing rights sees one line in place of the composer, **Only admins can post. Reply in a thread.** Keep text input inside threads. Hide unavailable posting actions. Ordinary conversation without announcement channels gains no new UI.

### I17.8. Backup

Store the flag alongside the name in local state with `serde(default)`, including rollback and `channels_heard`. Under section 6 of the original decision the backup keeps the confirmed value. Restore preserves it and resets catch-up marks. Old state and backups default to off.

## I16. Slow mode and stage channels

**Amendment accepted by the owner 2026-12-13**, with the proposed answer to each question in I16.8. PLAN.md I16. Builds on I17 and on the timeout in [ADR-042](042-group-admins.md), amendment 5. No relay change, no new primitive, no new dependency.

### I16.1. What it is

- **Slow mode:** in one channel, a member may add new content at most once every N seconds.
- **Stage:** an announcement channel (I17) where the main admin names extra **speakers** who may publish besides the admins. Everyone else asks in threads, as I17.4 already allows.

Both are cooperative, like the timeout in ADR-042 amendment 5. A modified client can ignore them; the answer to that stays mute and removal. Documentation and UI say "slow mode" and "only speakers post", never that writing is impossible.

### I16.2. One rules register per channel

A new body kind, appended before `Unknown` as tag 60, with `UNDERSTANDS` 20 if still free at implementation:

```rust
ChannelRules {
    group: GroupId,
    channel: [u8; 16],
    seq: u64,
    device: Ed25519Key,
    slow: u16,                  // seconds; 0 = off
    speakers: Vec<Ed25519Key>,  // the complete set, not a delta
}
```

- One register per channel, `#general` included, ordered by `(seq, device)` as the channel list in section 4. Only the main admin (`Group::main_admin()`) writes it, on any current device. A write from anyone else is dropped.
- `slow` is one of 0, 10, 30, 60, 300, 900, 3600. Any other value is `Malformed`.
- `speakers` has no duplicates and at most `MAX_GROUP_MEMBERS` keys (32 × 32 bytes fits the 4,096-byte bucket). Every speaker must be a current member who is not an admin; a key that stops being a member stops being a speaker even before the next write. Speakers matter only in a channel with `admins_only`; in `#general` the set must be empty, else the write is dropped. *Clarified during implementation (2026-12-13):* in another channel that is open on this device the speakers are kept and count once it becomes a stage, because the relay can deliver the rules before the list that sets the flag.
- A separate register, not a third channel-list format: the speaker sets of 15 channels do not fit one bucket with the names, and `#general` has no list entry to carry a flag.
- Rules for an id not in the register yet wait, at most 16 per group, and apply when the id appears. Removing a channel drops its rules. Group traffic only, plus the Olm catch-up that already carries `GroupChannels`; rejected inside `Copy`, `Note` and direct chats.
- Moderation log (ADR-065): one row per accepted change, `ChannelSlowSet { by, channel, slow }` and `ChannelSpeakers { by, channel, added, removed }`, keys only.

### I16.3. Slow mode

- Counted: new content, that is `Message` (thread replies too), `Poll`, `Event` and a first `File` chunk. Not counted: `Edit`, `Delete`, `React`, `Vote`, `Rsvp`, `PollClose`, `GroupLeave`.
- Not limited: admins and moderators.
- **Sender only.** The engine refuses to queue new content in that channel while the member's last own content there is younger than `slow`, by local time, across all of their devices (their own posts come back through the group). The refusal says when the next post is possible. A scheduled send that comes due too early waits, as it waits out a timeout.
- **Receivers hide nothing.** A receiver cannot tell when a post was written: the sender's clock is not evidence, and after a time offline posts arrive together. Hiding by first-read time, as the timeout does, would drop honest posts after every catch-up.

### I16.4. Stage

- In a channel with `admins_only`, the posting check of I17.2 and I17.3 becomes: an admin **or a speaker** in the confirmed rules. Everything else in I17.3 to I17.5 applies unchanged: checks at enqueue and transmission, the decision once at first processing, no restore of discarded posts.
- Non-speakers keep what I17.4 gives them: thread replies, reactions, votes, RSVP. There is no single questions thread; every post on the stage can collect its own.
- A speaker removed from the set loses publishing at the next accepted rules write; posts accepted before it stay.

### I16.5. Older clients

- A client before level 20 skips `ChannelRules`. It does not slow its own user, and it drops a speaker's post in an announcement channel as a non-admin post (I17.3). Speakers' posts are therefore missing on those devices until they update. The main admin's form says so when a member's known level is below 20.
- Nothing is sent as fallback text.

### I16.6. Interface and rule 18

- Only the main admin sees **Slow mode** (a plain list: Off, 10 s, 30 s, 1 min, 5 min, 15 min, 1 h) in the channel edit form, and **Speakers** (a member checklist) only when **Only admins can post** is on.
- A member sees one line above the composer only while slow mode is on in that channel, **Slow mode: one message every 30 s**, and a countdown after posting. A speaker sees the normal composer. A group without these settings shows nothing new.

### I16.7. Tests before release

Register order and repeats; a write from a helper, a moderator or a former main admin dropped; bad `slow` values and an oversized or duplicate speaker list `Malformed`; rules that arrive before their channel; a speaker posting in a stage on a level-20 receiver and dropped on a level-19 one; a speaker removed from the group losing the role; slow-mode refusal and the scheduled send that waits; edits, votes and leaving not counted; admins and moderators not limited; restore from backup keeps the rules.

### I16.8. Owner's answers (2026-12-13)

1. Non-speakers ask in the threads of any stage post; no dedicated questions thread.
2. Moderators are exempt from slow mode.
3. Stage only in announcement channels; `#general` stays open.

### I16.9. Rejected

- **Receiver-side slow mode.** See I16.3: drops honest posts after a catch-up.
- **Speakers inside `GroupChannelsV2`.** Does not fit one bucket and cannot cover `#general`.
- **Making speakers helpers.** Helpers hold relay rights and can invite (ADR-042); a speaker only posts.

## Amendment 3 (2026-12-14, accepted by the owner): a repeat broadcast after an upgrade

**Found.** A main admin created an announcement channel on the desktop (0.82). The same person's linked phone ran a version below 19, so it read the `GroupChannelsV2` broadcast as an unknown body and marked that index read for good. After the update the phone announced level 19 and the desktop sent the Olm catch-up copy, but section 4 refuses a copy once any broadcast has been heard. The phone showed the channel only with the next broadcast, when another channel was created. Section 4 and I17.6 name this limit; in practice it hides a channel until the main admin happens to change the list again.

**Decision.** When `Understands` from a member device rises from below a register's level to that level or above, and the confirmed register was written by this device (`device == me`) as a broadcast, this device queues the same write once more on the group queue: the same `seq`, `device` and value, over Megolm. Labels, channels and channel rules follow the same rule. Receivers apply it under the existing section 4 rules:

- a device that already holds this write sees an identical broadcast and changes nothing; the moderation log gets no rows, because the baseline already has this pair;
- a device that missed it, because it could not read it, accepts a strictly higher broadcast pair as usual and logs it once against its own baseline.

Nothing about copies changes: an Olm copy still never overrides a heard broadcast, so a main admin cannot show one member a list the rest of the group does not get. A main-admin device that is not the writer cannot repeat the broadcast (section 4 needs `device == sender`); it still sends its Olm copy, and the writer device repeats when it hears the same `Understands`. At most one repeat per upgrade event per group, only when the register needs the new level; no new body kind and no relay change.

**Limits.** If the writer device is gone or offline, the late device still waits for the next broadcast, as before. Every member sees one more identical message on the group queue; the relay sees one more group write of the usual size.

**Tests.** A device that read a broadcast as unknown and later upgrades gets the register from the repeat; a device that already had it changes nothing and logs nothing; a non-writer main-admin device does not repeat; a repeat is not sent for an untouched group or for a register below the old level.
