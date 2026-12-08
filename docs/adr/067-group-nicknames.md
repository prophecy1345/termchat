# ADR-067: a member's own name and icon in a group

Status: **Accepted** (maintainer, 2026-12-08; menu label **Your group profile**). Русская версия: [067-group-nicknames.ru.md](067-group-nicknames.ru.md). PLAN.md W10. Builds on [ADR-025](025-replies-edits-reactions.md) (`Understands`), [ADR-027](027-small-private-groups.md) (groups, rosters, Megolm), [ADR-028](028-second-device.md) (one member, several devices), [ADR-042](042-group-admins.md) (signed roles), [ADR-057](057-group-polls.md) and [ADR-066](066-group-events.md) (last-write registers), and [ADR-065](065-group-moderation-log.md) (names in the moderation log).

## Context

Today a group member's name is `RosterMember.nickname`. The admin who adds the member copies the nickname that member chose for their identity, or, when that cannot be learned, uses the admin's own nickname; the roster is then signed. The roster remains the signed truth about membership, but it is the wrong place for a member's later choice of name: the member cannot change it, while an admin would have to republish membership truth for a purely presentational change.

The local contact-icon picker already has fifteen of our own drawings (`contact_icons::ALL`). That choice currently never leaves the device. W10 asks for a member-controlled nickname and, optionally, one of those icons, separately in each private group. It is not a profile system: no picture upload, real name, status, biography, phone, email, location or any other personal field (rules 9 and 14).

The decisions needed are the wire write, ordering across devices, display and impersonation rules, how a joining device learns current values, what former members keep, and how older clients behave.

## Risks

- A member can choose another member's name, or a word such as "admin", hoping to be mistaken for them or for a role.
- Two devices of one member can write concurrently; relays and devices can receive writes in different orders.
- A member who is not in the roster, a former member, or a device outside the member's signed device list must not write the member's profile.
- A direct catch-up path can let a dishonest member show inconsistent profiles to different recipients. The design must bound and state that risk honestly.
- A joining member has no old group history (ADR-027), so the register state needs a catch-up path without weakening that rule.
- Icons must never become remote images or decoding of attacker-controlled image formats.
- Older clients must keep reading the group even though they do not understand the new body.

## Decision

### 1. Wire format

Append one variant to `proto::Body` immediately before the skipped `Unknown` sentinel, keeping all existing discriminants. `KNOWN_KINDS` becomes 54:

```rust
GroupProfile {
    group: GroupId,
    seq: u64,
    device: Ed25519Key,
    nickname: Option<String>,
    icon: Option<u8>,
}
```

`UNDERSTANDS` becomes `GROUP_PROFILE_LEVEL = 14`.

`group` is present because the same body also has the one-to-one catch-up use of section 5: there it must name the group unambiguously and cannot be replayed into another group. Inside Megolm the field is redundant and therefore checked rather than trusted.

The write belongs to the member whose device sends it. Inside a group's Megolm message, `group` must equal `GroupInner.group` and `device` must equal `GroupInner.sender`; a mismatch is dropped. The receiver resolves the sending device through the roster and the member's signed device list, exactly as for other group bodies. A write from a non-member, from a former member, or from a device that does not speak for a current member is ignored.

`device` is the device whose write this is in the `(seq, device)` ordering. It is in the body, rather than only implicit in the Megolm sender, so that a catch-up copy (section 5) can repeat the original write byte-for-byte. Inside Megolm it is redundant and is checked; in a copy it is ordering data supplied by the same member. It never names whose profile is being written: membership is always derived from the authenticated transport sender. Even a dishonest member who puts an arbitrary key there can affect only the tie-break of their own profile.

`nickname: None` means no group-specific nickname; the roster nickname is shown. `icon: None` means no group icon; the letter fallback is shown. A body with both fields `None` is a valid reset write.

### 2. Limits and malformed input

- `nickname`, when present, passes the existing `check_nickname`: non-empty after trimming, at most `MAX_NICKNAME_BYTES` (64 bytes), and no control characters. As everywhere else, display additionally passes it through `clean`, which removes bidi controls.
- `icon`, when present, is smaller than `proto::GROUP_ICON_COUNT`. `GROUP_ICON_COUNT` is 15. `proto` cannot depend on the engine, so the engine has a test that this constant equals `contact_icons::ALL.len()`. Once this ADR is implemented, the order of `contact_icons::ALL` is wire-stable: entries may not be reordered, and adding one requires a deliberate protocol change rather than a silent renderer change.
- Static violations return `Error::Malformed` while decoding and are also rejected when a body is built. Trailing bytes and non-canonical postcard encodings remain malformed. `seq == 0` is not a write and is ignored by the engine, matching the reserved zero sequence of the event registers.
- The body is small enough for the 512-byte one-to-one padding bucket in normal use, and always far below the 16 KiB group bucket.

`GroupProfile` is group traffic. It is not a contact-request field, not a contact profile, not a `Note`, and not something relayed through `Copy` as chat content. The only one-to-one use is the catch-up copy in section 5.

### 3. The register

Each group keeps one register per current member identity:

```rust
ProfileWrite {
    seq: u64,
    device: Ed25519Key,
    nickname: Option<String>,
    icon: Option<u8>,
}
```

Ordering is lexicographic `(seq, device)`, the same rule as poll ballots and event RSVPs. A write replaces the stored one only when its pair is strictly greater. An exact repeat changes nothing; that also makes catch-up copies idempotent. An older write is ignored. A conflicting second write with the same `(seq, device)` cannot be produced by an honest client and is ignored after the first, as in the existing registers.

When a member writes locally, the next sequence is the larger of the best sequence their device knows plus one and the device's current Unix time in seconds. Ordering still uses only `(seq, device)`; the time component is a Lamport-style way to keep the number moving, not a trusted timestamp and not a display or validity time. This is a deliberate difference from poll and event counters: a backup restore can otherwise bring back a smaller local counter whose later writes would forever lose to the register the rest of the group already has. Two devices that write before seeing each other can still use the same sequence; the device key is the deterministic tie-break, and later group traffic makes the devices converge. A badly wrong clock can make that member's writes dominate or look odd in ordering, but only for their own profile, which they control anyway. The local write is applied when queued, as votes and RSVPs are, so the caller sees their own choice immediately and the same value goes out of every app surface.

A roster change does not rewrite or re-sign profile state. The roster remains the signed truth about membership; the profile register is the member's own truth about presentation. Admin and moderator powers give no control over another member's profile.

While a member is under an active moderation timeout, their new `GroupProfile` writes are ignored together with their other content writes, under the same first-read rule of ADR-042, amendment 5. The profile form is unavailable for writing then, as the message input is; a modified client can still write, but receivers ignore it. A timeout does not erase a profile already received before it, just as it does not erase old messages.

### 4. Display and impersonation

The engine gets one resolver for a group member's display name and one for the icon. All group surfaces use them instead of reading `RosterMember.nickname` directly:

- the group feed, including replies, polls, events, removal lines rendered at display time, and exports;
- the member list (Ctrl+R in the terminal, the members dialogs on desktop and Android);
- confirmation dialogs and moderation actions;
- the moderation log, subject to the ADR-065 exception below;
- `@nickname` mention detection;
- future notification surfaces that ever show an author. Current notifications and toasts deliberately do not show group message authors or text, so no notification format changes.

A profile write itself is not a chat message: it adds no history row, unread count, sound, toast or notification. Its effect is that existing and future key-based rows resolve to the new presentation. No profile-change line is added to the feed: such a line would freeze one presentation in immutable history and add noise for every icon edit, while authorship rows already show the effective name through the resolver.

The base name is the profile nickname when present, otherwise the roster nickname. Because wire validation is deliberately the same as for other nicknames while display is stricter, a profile nickname that becomes empty after `clean` is treated as absent for display; if the roster fallback is also empty after `clean`, the existing empty-name fallback of the surface applies. The base icon is the profile icon when present; `None` means no icon. In a direct chat or contact list the viewer's local contact icon remains in force, but inside a group the profile choice is authoritative. In particular, a reset to `icon: None` really shows the letter fallback to everyone; otherwise the reset would be invisible to anyone who had a local icon, and the same member would look different in the same group.

A display name is decorated with the first five fingerprint characters, `Alice·48213`, when any of these holds:

1. after `clean`, trimming and Unicode lowercase comparison it equals another current member's base name;
2. it equals one of the role labels shown by the apps, `main admin`, `admin` or `moderator`, using the same case-insensitive comparison;
3. it mixes Latin, Cyrillic and Greek letters in the way the existing contact-name check already treats as suspicious.

The third condition is a deliberate addition to the task's sketch: a group nickname is chosen by the peer and faces the same Latin/Cyrillic/Greek look-alike risk that contact names already mitigate, so leaving it out would make profile names weaker than contact names.

Both sides of a collision are decorated. The suffix is computed when displayed and disappears when the collision disappears; it is not stored as part of the nickname. The comparison deliberately is not Unicode normalization or confusable detection: Rust lowercase plus the existing mixed-script rule only. Full homoglyph recognition is impossible without a large table and is not promised (rule 10). Role badges themselves never come from the profile: they are drawn only from the signed roster/admin/moderator lists, and the colour of a name remains derived from the member key, not from the chosen name.

The terminal uses the icon's two ASCII characters; desktop and Android use the same fifteen drawings through the existing `drawing()` data. No image bytes, remote image, emoji font requirement or new decoder is introduced.

### 5. Joining members and newly linked devices

The simple catch-up proposed in the task was to repeat every profile inside the group when a roster adds someone. It is correct, but expensive: every small Megolm plaintext is padded to 16 KiB. In the worst case of a full group of 32 one-device members where all 31 existing members have a profile, one join causes 31 repetitions, about 496 KiB of ciphertext written to the group queue. Because a group queue keeps each ciphertext for every reader until acknowledged, the transient relay storage can approach 15.5 MiB when all 32 readers are behind; for one offline reader it is about 496 KiB. If a 32-member group is formed one join at a time under the same worst case, the cumulative repetition traffic is 496 messages, about 7.75 MiB per fully offline reader before any ordinary conversation, close to the 10 MiB per-queue limit. Several devices per member can multiply the repetitions further unless the devices coordinate which one repeats their shared profile.

The chosen path instead reuses what membership already requires: every existing device already shares its current Megolm key with a joining device over Olm, either through the contact chat or through the joining device's reader. When a device first appears in the roster or in a member's signed device list, each existing member that has a non-default profile sends one copy of its current winning `GroupProfile` write through the same one-to-one Olm channel, next to that first key share. The copy keeps the original `seq`, `device`, nickname and icon unchanged, so it is not a new write and is harmless if duplicated or if the corresponding group write is also seen.

Only the first appearance triggers a copy. Megolm rotation after a removal, a time or message limit, or a queue move resends keys but does not resend unchanged profiles. A member with the default `(None, None)` profile sends nothing. Implementations use the existing contact outbox or `reader_outbox` mechanics; the relay protocol does not change. A one-to-one copy may create the register, or replace an earlier catch-up copy by the normal `(seq, device)` rule, only while the receiver has not yet accepted a write for that member inside Megolm. The register stores one provenance bit for this: a locally authored write and a write received inside Megolm are broadcast provenance; only a one-to-one copy is catch-up provenance. Once a broadcast write exists, later writes are accepted only inside Megolm, so the direct path cannot replace an established broadcast state.

This is much cheaper for the relay. A profile copy fits the small one-to-one padding buckets even with a maximum-length nickname, normally the 512-byte plaintext bucket before Olm overhead, and it is stored only for the recipient device rather than replicated to every group reader. Copies are per sender device, because Megolm keys are: when one device appears in a group that already has 31 readers, at most 31 existing devices send it one copy. If a member brings several devices, each newly appearing device has the same bound, loosely at most four times 31 copies for one member. Filling a group to its 32-reader limit one device at a time creates at most 1+...+31 = 496 direct copies in total, the same count as the worst formation calculation above, but each copy is a small direct envelope instead of a 16 KiB ciphertext replicated to all readers. The burst also coincides with the key-share burst that already reveals a membership change to the relay.

Honest limit: because catch-up copies are one-to-one, a dishonest member can try to give an inconsistent first profile write to a newly joining recipient. If that write carries an inflated sequence, later broadcast writes with a smaller sequence do not replace it for that recipient until the member's sequence passes it. This is still limited to the dishonest member's own profile; it cannot write another member's profile or a role, and it cannot replace a broadcast write the recipient already has. Collision and role-word suffixes are computed locally, so the main impersonation defence does not depend on all recipients seeing the same write. For honest writers the copy is the exact current write, so ordinary in-group writes then converge normally. Repeating profiles in Megolm would avoid this member-originated inconsistency but costs the relay amplification above; the relay can already fork or withhold group traffic in either design, and this ADR adds no consensus mechanism.

A profile copy that never arrives leaves the joining device at the roster fallback. The next profile update in the group corrects it. Copies are not history: they carry only the member-controlled presentational register, not old messages, events, documents or membership secrets, so ADR-027's no-history rule is intact.

### 6. Leaving, removal and former members

When a member leaves the roster, their live profile register is dropped. The name frozen into `former` is their last effective base nickname: the profile nickname when one was in force, otherwise the roster nickname. The fingerprint suffix is not frozen because it is a display-time disambiguation mark, not the name.

After that, further writes from the former member are ignored as non-member writes. If the same identity is invited again later, it starts from the roster fallback until it writes a new profile. This avoids keeping presentation state for people outside the group and gives a removed person no continuing control over how they are shown.

`former` does not keep the icon. It exists to make old authorship readable, and the requirement is only that the last displayed name remain stable. Extending its persisted tuple for a decorative icon is not worth a state migration; a former member falls back to the letter.

System lines are immutable history. A line such as "X joined the group" keeps the name that was known when the line was written; it is not rewritten later. In particular, a joining member's own line normally uses the roster nickname because other members' catch-up copies are about existing members, while the newcomer has written no profile yet. Lines rendered from keys at display time (for example poll voter lists and the moderation log) use the current resolver.

### 7. Mentions

`@nickname` detection for breaking through a group mute uses the current effective group display base name, without the fingerprint suffix. When the member has a profile nickname, that is the only name matched; the roster nickname is not matched in addition. The invisible fallback should not create a second wake-up word, and clients that implement this ADR show the profile name as the name to use. When no profile exists, the effective name is the roster nickname, so existing behaviour is unchanged. Before a roster names us, the existing fallback to our identity nickname remains.

If two members share the same base name, a mention of that base name can wake both; that ambiguity affects only the local decision to break through a mute and never changes who authored a message. This is local notification logic only. Nothing about mentions goes on the wire.

### 8. Moderation log

Changing one's own nickname or icon is not moderation and is not written to the moderation log. It is neither a membership fact nor a use of a moderated power, and logging every presentational write would let a member fill the bounded log with noise.

Rows that already exist still resolve names when the log is shown, as ADR-065 does. For a member who is also a contact, the local contact-list name keeps its existing precedence there: it is the viewer's own label and was chosen in ADR-065 to keep contacts apart. Otherwise the resolver in section 4 is used, including profile nicknames, collision suffixes and former names. No profile write itself creates a log row.

### 9. Older clients and old state

`GROUP_PROFILE_LEVEL` is 14 and `UNDERSTANDS` advances to it. There is no per-member gate for sending in a group: group membership does not give every member a reliable current capability list for every other member, and the body is safe to ignore. An older client cannot decode the new variant inside Megolm and drops that ciphertext. Because it then never marks that Megolm index as read, a client older than the fix in ADR-030 amendment 1 counts it as a missing message and shows "⚠ 1 message(s) missing so far" in the group. This is cosmetic and goes away once that client updates. Because the body carries no message content, ordinary group operation continues and the older client keeps showing the roster nickname and the letter/local-icon behaviour it already had. A one-to-one copy decodes as `Unknown` in versions with the existing unknown-kind path and is ignored.

New register fields in the encrypted group state use `#[serde(default)]` and are omitted while empty where that is the existing pattern, so state files written before this feature open unchanged. Profile writes are part of the encrypted local state, are wiped with it, and are not secrets in logs or diagnostics.

### 10. Rule 18 and the apps

There is no settings switch. Group identity in a private group is part of ordinary group messaging, like polls and events after their owner decisions. Nothing new appears outside the group menu. The menu item is **Your group profile** (no ellipsis), next to the other group actions.

The form has one nickname field and the existing fifteen-icon picker plus the letter/no-icon choice. An empty nickname means the roster nickname; choosing no icon means no group icon. Saving sends one `GroupProfile`; saving the all-default state sends the reset write only if the current profile is non-default. Buttons and menu items use plain verbs without ellipsis. Until a member writes a profile, feed and member lists look exactly as they do now apart from using the shared resolver.

## What the relay and outsiders see

Profile writes and catch-up copies are inside existing end-to-end encryption. In the group they are ordinary padded Megolm ciphertexts; one-to-one copies are ordinary Olm ciphertexts. The relay sees only timing, padded/ciphertext sizes, queue fan-out and the already visible bursts around joining, key claiming and key sharing. It cannot read the nickname or icon, tell a nickname reset from a short write by content, or learn which member the profile belongs to.

Members who can decrypt the group can see the chosen group nickname and icon and can copy them. Contacts in other groups and one-to-one chats do not learn this group's profile from the protocol. The roster nickname remains visible as the fallback and in old system lines. Roles come only from signed role lists, never from display names.

## Storage

The register is stored in the encrypted group state, keyed by the member identity key, with `seq`, writer device, optional nickname, optional icon and the catch-up/broadcast provenance bit. New fields use serde defaults. Catches-up that cannot yet be attributed because a device list or roster has not arrived are either dropped or held in the same small bounded pending style as early group keys; they must never be unbounded. No plaintext profile appears in logs, error strings, push payloads or notifications.

Backups keep the current profile registers, as they already keep group membership and roster nicknames, while conversation rows are stripped. This is deliberate: stripping the register would roll back the sequence counter and make later profile writes lose against the group's newer register. A group profile is current presentation state, not message history, and the backup is encrypted as the roster already is. This feature adds no new secret key material. WIPE and account deletion erase the register with the rest of the encrypted state.

## No new cryptography and no new dependencies

The change adds plaintext variants inside existing Megolm and Olm channels. vodozemac, Olm, Megolm, roster/device/admin signatures, relay frames, queue rules and padding rules do not change. No primitive is combined in a new way. No dependency is added.

## Required implementation tests

1. Wire round-trips, canonical encoding, trailing bytes, nested-body rejection, malformed nicknames, malformed icon indices, `seq == 0` handling, and the existing body/inner fuzz target covering the new variant.
2. An engine test that `proto::GROUP_ICON_COUNT == contact_icons::ALL.len()`.
3. A member sets a nickname and icon; other members see them in feed, member list, polls/events and moderation dialogs. Resetting to `None` restores the roster nickname and letter fallback.
4. Repeats, stale sequences, equal-sequence device tie-breaks, writes from non-members and former members, and writes whose `group` or Megolm `device` binding is wrong have no effect.
5. Two devices of one member converge after concurrent writes; the winning write is copied byte-for-byte to a joining device.
6. Collision with another member, case-only collision, role words and mixed scripts produce the five-character fingerprint suffix; removal of the collision removes it. Role badges still come only from signed lists.
7. A joining member and a newly linked device learn existing non-default profiles through the catch-up path; competing catch-up copies follow `(seq, device)`, a direct copy cannot replace a broadcast write, rotations and moves do not rebroadcast unchanged profiles, and missing copies fall back to the roster.
8. A departing member's `former` name is the last effective base nickname, later writes are ignored, rejoining starts from the fallback, and the icon is not kept for former members.
9. Mentions follow the effective group name only; reset restores roster-name mentions.
10. Active moderation timeouts suppress new profile writes as other content writes without erasing already received state.
11. Old state files open unchanged, a client below level 14 continues ordinary group operation while showing roster names, and a member restored from an older backup can still write a winning sequence.
12. FFI exposes the resolved name and icon needed by Android; terminal, desktop and Android forms have no ellipsis and no new persistent navigation element.

## Rejected alternatives

- **Changing `RosterMember.nickname` for every profile write.** The roster is signed membership truth. Presentation would require admin cooperation, race with admin changes, and re-sign membership for no membership reason.
- **Repeating every profile inside Megolm on every join.** Simpler and broadcast-consistent, but the worst-case relay amplification calculated in section 5 is high because group plaintexts are padded to 16 KiB and replicated per reader.
- **Sending profiles in the roster or in an admin-collected batch.** The admin could then write members' presentation, and members could not independently update it without another mechanism anyway.
- **A catch-up copy without the original writer device.** It would make the same write appear under different `(seq, device)` keys on old and new devices, so equal-sequence concurrent writes could converge differently. Carrying `device` makes the copy the same write.
- **Treating a missing icon as permission to show the viewer's local contact icon in the group.** Then `icon: None` would not be a real reset and the same member would not have a consistent group appearance.
- **A global profile outside groups.** It would widen metadata sharing beyond the task and belongs, if ever wanted, to a separate ADR.
- **Logging profile changes in the moderation log.** They are not moderation facts and would noise a bounded security log.
- **Unicode confusable detection as a promise.** The mixed-script and fingerprint-suffix rules mitigate common spoofing, but no complete homoglyph detection is promised.

## Maintainer decision

The menu label is **Your group profile** (2026-12-08): it reads as the member's own appearance in the group, not as settings of the group itself.
