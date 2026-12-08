# ADR-066: events in groups

Status: **Accepted** (maintainer, 2026-12-08). Русская версия: [066-group-events.ru.md](066-group-events.ru.md). PLAN.md W12. Builds on [ADR-025](025-replies-edits-reactions.md) (message ids, `Delete`, disappearing messages), [ADR-027](027-small-private-groups.md) (groups), [ADR-028](028-second-device.md) (devices), [ADR-042](042-group-admins.md) (admins and moderators), [ADR-057](057-group-polls.md) (the poll pattern), [ADR-062](062-group-quote-author.md) (an id alone does not name a group message) and [ADR-065](065-group-moderation-log.md) (the local moderation log).

## Context

W12 asks for an event inside a private group: a title, a start time, an optional duration and place, and answers **Going**, **Maybe** and **Can't go**. Members can see one another's answers. The author can change the time or cancel the event. A member can set a local reminder for the event.

An event is a message in the group's history, as a poll is. It is not a calendar, not a separate screen, not a public invitation and not a scheduling service. Everything travels inside the group's existing encryption. Rule 18 has an explicit owner decision of 2026-12-08: there is no settings switch; an **Event** action stands next to **Poll** because events are part of ordinary group messaging.

## Risks

- A member may try to answer as someone else, change or cancel someone else's event, replay an older answer, or reuse a message id to confuse two events (ADR-062).
- Devices of one member can answer or change time concurrently, and devices of different members can receive updates in different orders.
- A dishonest clock can put an event absurdly far in the past or future. Sender time must not order updates.
- A local reminder must not outlive a deleted or expired event, must follow a time change, and must never become network traffic.
- Old clients cannot read the new bodies. New members have no old history.
- Members who can decrypt the group can see the title, time, place and all answers, and can keep copies. The relay still sees timing, size and queue metadata.

## Decision

### 1. Wire format

Append three variants to `proto::Body` immediately before the skipped `Unknown` sentinel, keeping all existing discriminants. `KNOWN_KINDS` becomes 53.

```rust
Event {
    id: u64,
    sent_at: u64,
    expires_in: Option<u32>,
    title: String,
    starts_at: u64,          // Unix seconds, UTC
    duration: Option<u32>,   // seconds
    place: Option<String>,
}
Rsvp {
    target: Ref,
    author: Ed25519Key,
    answer: u8,
    seq: u64,
}
EventChange {
    id: u64,
    seq: u64,
    change: EventUpdate,
}

enum EventUpdate {
    Time {
        starts_at: u64,
        duration: Option<u32>,
    },
    Cancel,
}
```

An event uses the same random message-id space as a text message or poll. Within a group it is named by the pair `(author's primary identity key, id)`. Replies, reactions, pins and the author's ordinary `Delete` use that id through the existing group paths. An `Edit` targeting an event is discarded, as for a poll. The title and place are fixed once the event is sent; only start time and duration can change. As with a poll, the apps do not offer forwarding an event as an event; copying its text by hand is outside the protocol.

`Rsvp` follows `Vote` rather than reusing it. `target` and `author` name the event; `author` is the event author's primary identity key. The same consistency rule as in ADR-057 applies: `target.theirs` must agree with whether the event author is the RSVP sender. Reusing `Vote` is rejected below.

`EventChange` has no author field. The authenticated Megolm sender must be the event author, so receivers look up `(sender, id)`. Being an admin or moderator gives no authority over another member's event. Any admitted device of the author can send a change.

`EventUpdate` is a closed sum rather than a `cancelled: bool` beside time fields. A boolean form either carries meaningless time fields in a cancel write or has invalid combinations to reject. The sum represents exactly the two possible writes.

### 2. Limits and malformed input

The following constants are proposals and can be adjusted before acceptance:

```rust
MAX_EVENT_TITLE_CHARS = 200
MAX_EVENT_PLACE_CHARS = 200
MAX_EVENT_DURATION_SECS = 30 * 24 * 60 * 60
EVENT_MAX_PAST_SECS = 24 * 60 * 60
EVENT_MAX_AHEAD_SECS = 365 * 24 * 60 * 60
```

- `title` must contain non-whitespace text and at most 200 Unicode scalar values. `place`, when present, must contain non-whitespace text and at most 200 Unicode scalar values.
- Both fields are single-line plain text. Control characters and bidi controls are malformed, using the same `is_unsafe_char` rule as file names. The apps display them through the same `clean` path as other received text. They are never Markdown, links, map queries, previews or executable content. A typed URL is only text.
- In the worst case the two text fields are about 1.6 KB of UTF-8, so the whole body fits the existing 16 KiB padding bucket with a wide margin.
- `duration` is seconds. Zero and values above `MAX_EVENT_DURATION_SECS` are malformed.
- `answer` is exactly: `0` withdraw, `1` Going, `2` Maybe, `3` Can't go. Any other value is malformed.
- Static violations return `Error::Malformed` during decoding and are also rejected when a body is built for sending. Trailing bytes and non-canonical postcard encodings remain malformed. Invalid input is dropped without a panic.
- `starts_at` needs a time-dependent check, so the engine checks it when the body is first accepted: a new start may be at most 24 hours in the past and at most 365 days ahead of the accepting device's clock. This applies to creation and to a `Time` change. A cancel carries no time and is not subject to this time-range check. A receiver with a badly wrong clock can reject honest events; that is preferable to trusting the sender's clock.

`sent_at` has the same meaning as in other messages and is not trusted for ordering. It is not the event time and is never used to order RSVPs or changes.

### 3. RSVPs

Count only messages from a device authenticated by the group's Megolm receive path and mapped to a current member by the roster and verified device lists. An RSVP is attributed to that member's primary identity.

Keep one latest answer per member per event. The sending device uses the highest `seq` it knows for that member and event plus one, starting at 1, with overflow refused locally. Higher `seq` wins. For concurrent answers with the same `seq` from different devices of one member, the lexicographically greater authenticated device key wins. A repeat of the same `(seq, device)` changes nothing. The winning sequence is kept even for a withdrawal, so an older answer cannot return after the member withdrew.

Answers with nonzero values are visible to every member who can decrypt the group history: the apps show who chose Going, Maybe or Can't go. There are no anonymous or hidden answers. A withdrawal is not shown as an answer, but the sequence remains as above.

An accepted answer stays in the event after its author leaves the group. Further answers from that identity require current membership, as in polls. An RSVP for an unknown event is discarded immediately. An RSVP read while the event is cancelled is ignored. If a later winning time change makes the event active again, ignored answers do not come back; the existing answers that were accepted before cancellation remain.

A new event gets the normal group unread and notification behavior, subject to mute. An effective nonzero RSVP from another member can notify only the event author, subject to mute and without adding an unread message. Withdrawals, repeats, own-device echoes and answers with no effect are quiet.

### 4. Time changes and cancellation

Only the event author can change time or cancel, from any of their admitted devices. Admins and moderators have no special power here; their moderation power is deletion, not editing.

Creation is sequence zero. The first change normally has `seq = 1`, but a receiver accepts any sequence greater than the one it has so a missed earlier change does not block the state forever. Higher `seq` wins. On equal `seq`, the lexicographically greater authenticated device key wins. Repeats are ignored. The winning `(seq, device)` is stored for cancellation writes too.

A winning `Time` write replaces the complete `(starts_at, duration)` state, clears **Cancelled** when present, and marks the event as **time changed**. No history of old times is kept. A winning `Cancel` write marks the event as **Cancelled**. Cancellation is a register state, not deletion: title, place, time and previously accepted answers stay in the history.

Because cancellation is part of the same sequence register, a later winning `Time` write can make the event active again. This is deliberate: the author's own sequence decides races between their devices, and a cancel write cannot secretly override a newer time write merely because it arrived later. The official apps offer **Change time** on a cancelled event; choosing a new time is also how an accidental cancellation is corrected. Responses ignored while it was cancelled do not return.

An `EventChange` for an unknown event is discarded immediately. An event whose author has left can no longer be changed or cancelled, because later writes from that identity are not writes from a current member. An effective time change or cancellation can notify the other members, subject to mute and without adding an unread message; own-device echoes, repeats and losing writes are quiet.

### 5. Time

`starts_at` is Unix time in UTC seconds. Creation forms take a local date and time on the device, convert them to UTC seconds, and show the stored value again in the device's local time zone. The wire carries no time-zone name, calendar object or recurrence rule.

No calendar crate or other dependency is added, and no `unsafe`. The engine keeps time as seconds. Local presentation is a UI concern:

- **Android** uses the platform's time-zone facilities.
- **Desktop and terminal** ask the system for the UTC offset in force **at the event's own moment**, so a daylight-saving change between now and the event is handled: `date -r <ts> +%z` on macOS, `date -d @<ts> +%z` on Linux, and PowerShell on Windows. The program runs as a separate process with the timestamp as a plain argument and no shell, as the notification sound player does (ADR-008 amendment). The result is cached per timestamp. Input of a local date and time uses the offset at that entered moment.
- If the system command is missing or its output does not parse as `±HHMM`, the app shows and takes the time in UTC and says **UTC** beside it; it never guesses an offset.

### 6. Local reminders

A reminder is purely local. It sends nothing, appears in no wire body, and other members cannot tell who set one. It uses the existing Q4 `Later` list and `remind_group` machinery, including Android's `ReminderAlarm` and the desktop/terminal reminder events.

The choices are exactly:

- **At start** — offset 0;
- **15 min before** — offset 900 seconds;
- **1 hour before** — offset 3600 seconds.

There are no automatic reminders. At most one active event reminder exists per event per device. Choosing another offset replaces the previous active reminder. The reminder is also visible in the existing Later list, where it can be dismissed.

The ordinary Q4 reminder entry names a message by id alone. That is not enough for events because of ADR-062. The local entry for an event therefore names `(author, id)` and stores its offset. The id uses the existing local `of` field; the author and offset are local Serde-default additions. Nothing about them is sent. Old state files open without them.

Event reminders are a deliberate narrow exception to the existing rule that a disappearing message is not kept for a reminder. The exception is safe only because the entry stores no copy of the event text and is removed with the event. A choice whose computed time is not in the future, or is not before the event's local expiry time, is refused. If the event expires before the reminder, the reminder goes away with it. Different devices can have different expiry times because a received disappearing message's timer starts at receipt.

When a winning `Time` change is accepted, an active un-rung reminder is recomputed from the same offset. If the recomputed time is no longer valid, the reminder is removed rather than ringing immediately without warning. When a winning `Cancel` write is accepted, the active un-rung reminder is removed. If a later time change reactivates the event, the removed reminder does not return by itself. When the event is deleted, removed by a moderator, or expires, the reminder is removed. A reminder that has already rung remains only as the existing rung Later entry until dismissed.

The event row shows whether a reminder is set, so an automatic move or removal is visible where the user caused it.

### 7. Deletion, expiry and moderation

The author deletes an event with the ordinary `Delete` for their own message id. This ADR amends ADR-042, amendment 5, section 3: the targets a moderator may remove are a text `Message`, a poll, **or an event**, because all three live in the author's `u64` message-id space and are named by `(author, id)`. `ModDelete` needs no wire change.

Deletion wipes the title, place, time state and all RSVP state exactly as poll deletion wipes poll data, and removes reactions and queued updates for the same target. A moderator deletion leaves the same **Message removed by <name>** row as for other removed content. As always, deletion is a request to other clients, not a promise about screenshots, backups or modified clients.

A disappearing event uses the group timer at creation, as a poll does. The sender's timer starts at creation and a receiver's at receipt. Expiry removes the event row together with its answers and queued updates. It does not leave the answers behind.

Creation, RSVPs and `EventChange` writes are member-authored group content for ADR-042 amendment 5's soft mute rule. They are hidden while the sender is muted. The author's ordinary `Delete` remains possible during a mute, as it does today; a muted author who needs to retract an event can delete it, which is the stronger existing removal path. This adds the three new kinds to amendment 5's content list without changing its rules.

Creating, answering, changing or cancelling an event is not moderation and produces no moderation-log row. A verified moderator removal of an event produces the existing `MessageRemoved` row, keyed by `(author, id)`, with no title, place or answer content in the log.

### 8. Compatibility and linked devices

`UNDERSTANDS` becomes 13 and `EVENTS_LEVEL = 13`. Clients advertise it through the existing `Body::Understands` path.

As with polls, the event creation action is available in a group without gating on other members' levels. A client below level 13 drops or counts as a gap the bodies it cannot decode; ordinary group chat continues. No fallback text is sent, because fallback lines would look like user messages and were rejected in ADR-025.

The group queue and `GroupDevices` fan-out carry events, RSVPs and changes, including echoes to other devices of the author's identity. A linked device receives live group traffic from admission onward. The three kinds are valid only as group traffic; in a direct chat they are dropped without effect. The contact-only `Copy` path is not a group synchronization path. The one-level decoder may parse these nonrecursive bodies inside a `Copy` for shape checking, as with polls, but the engine applies them only in authenticated group traffic. `Note` rejects them.

New event fields in encrypted local history use Serde defaults, so old state files open unchanged. A client below `EVENTS_LEVEL` does not break the group and receives no error beyond the existing unknown-kind handling.

### 9. Interface and rule 18

There is no calendar screen, tab, badge, banner or settings switch. The only persistent new entry in a group without events is **Event** beside **Poll**, as the owner decided on 2026-12-08. In direct chats, Notes and AI contacts nothing is added.

The event row is in the group history. It shows the title, local start time, optional duration and place, the counts and identities for Going, Maybe and Can't go, the viewer's own answer, and the state marks **time changed** or **Cancelled**. Buttons and menu items are plain words with no ellipsis: **Event**, **Going**, **Maybe**, **Can't go**, **Remind me**, **At start**, **15 min before**, **1 hour before**, **Change time**, **Cancel event**. A selected answer can be withdrawn through the same answer control; no free-text response exists.

The title and place are plain text. The apps do not turn place text into a map, a link, a preview or a location lookup. No structured geolocation, address field, attendee list outside the group, calendar export or `.ics` file is added.

### 10. What relay and outsiders see

Everything above is inside the existing Megolm group encryption. The relay sees ordinary padded ciphertexts, their timing, their bucket sizes and the group queue metadata it already sees. Event creation, answers and changes are small messages and are meant to be indistinguishable in kind from other short ciphertexts. Reminders produce no network traffic.

The relay cannot read the title, time, place or answers and cannot tell an RSVP from a short text. Honest limits remain: a relay can delay, withhold or reorder ciphertexts and can fork what different readers see; members who decrypt the group can see all answers and can copy them; a new member does not receive events created before joining and cannot reconstruct them from later RSVPs or changes.

No relay change is needed. If implementation appears to need one, work stops for a maintainer decision.

## Storage

The event is stored in the existing encrypted group history row, beside the message id, as polls are stored. The local state needs the current time register, cancellation flag, change sequence and device, and the per-member RSVP register. New fields use `#[serde(default)]` and are omitted while empty where that is the existing pattern, so old files open unchanged.

Local event reminder fields live in the same encrypted state as other Later entries. Backups already strip conversations and `later`; events and event reminders are stripped with them. WIPE and account deletion erase them with the rest of the state.

## No new cryptography and no new dependencies

This adds plaintext variants inside existing Megolm group sessions. vodozemac, Olm, Megolm, signatures, relay frames and queue behavior do not change. Random message ids are names, not secrets. No cryptographic primitive is combined in a new way. No dependency is added.

## Consequences and honest limits

- Devices that accept the same event updates converge to the same latest sequence. A relay that forks or withholds traffic can still leave devices with different accepted states; this ADR does not create a new consensus mechanism.
- A change or RSVP for an unknown event is discarded, so a member who joined after creation does not reconstruct the event. This follows the no-history rule of ADR-027.
- An event whose author leaves cannot be changed or cancelled any more. Members can still see it, and a moderator may be able to remove it under the role rules.
- Cancellation can be reversed by a later winning time change. This makes author-device races follow the author's sequence instead of arrival order, but it means clients must not promise that cancellation is irreversible.
- Responses are social facts visible to all members who can decrypt the group. They are not anonymous and not proof for a third party.
- Time validation depends on the receiver's clock. A wrong local clock can reject valid events or accept implausible ones within the bounds.
- A disappearing event can expire before it starts. In that case its reminder never rings and is removed with it.
- The threat model should gain one sentence: in a group event, every member who can decrypt the group can see the event's title, time, place and every member's answer; reminders are local only.

## Required implementation tests

1. Wire round trips, canonical decoding, negative tests for bad answers, bad durations, empty or overlong title/place, control characters, trailing bytes, nesting and each new body in `Note`; fuzz coverage through the existing body/inner target.
2. Creation and answers from three members, with correct counts and visible names for Going, Maybe and Can't go.
3. Repeated answers, stale `seq`, equal-sequence device tie-breaks, withdrawal resurrection attempts, answers from a non-member and answers to an unknown event have no effect.
4. Time change and cancellation are accepted only from the author; admin and moderator keys have no special authority.
5. Change ordering by `seq`, equal-sequence device tie-breaks, repeated writes, cancellation, reactivation by a later winning time write, and answers ignored while cancelled.
6. A reminder follows a valid time change, is removed on cancellation, deletion, moderation removal or expiry, and does not return by itself after reactivation.
7. Two authors with the same id do not confuse events, RSVPs, changes, deletion or reminders.
8. Author `Delete` and moderator `ModDelete` wipe the event and its answers and produce exactly the existing moderation-log row in the moderator case.
9. A disappearing event expires with its answers and queued updates.
10. An old state file opens unchanged; a client below `EVENTS_LEVEL` continues ordinary group operation.
11. Muted-member behavior follows ADR-042 amendment 5, including the fact that ordinary deletion remains possible.

## Rejected alternatives

- **Reusing `Vote` for RSVPs.** Its `choices` mean poll option indices and allow multiple choices. Whether a one-element vector is valid would depend on the type of the target, which the decoder does not know. Since polls and events share the author's id space, one wire kind would also make cross-type targeted writes harder to reason about. A separate `Rsvp` keeps validation local and explicit.
- **`cancelled: bool` beside time fields.** It either carries meaningless time in a cancel write or creates invalid combinations. `EventUpdate` represents exactly the valid writes.
- **`EventChange` without `seq`.** The required ordering by the author's sequence is impossible without carrying that sequence on the wire.
- **Ordering by sender clocks.** Sender clocks are not evidence. The author's sequence and device tie-break are the ordering rule.
- **A terminal cancellation independent of sequence.** It would let an older cancel erase the effect of a newer time write from another device of the author and would make the register depend on arrival order.
- **Automatic reminders.** A reminder exists only after an explicit local choice.
- **Calendar export, `.ics`, structured location, maps or link previews.** They are outside this task and conflict with rules 9 and 14; calendar export can be its own ADR later.
- **Sending current or past events to a new member.** That would create a new state-synchronization path and weaken the no-history boundary of ADR-027.
- **Anonymous RSVPs.** Hiding answers from other members while checking eligibility requires a separate cryptographic protocol, which rule 1 forbids building here.
- **Events in direct chats, Notes, public groups or channels.** W12 is for private groups, and public reach is outside rule 15.
