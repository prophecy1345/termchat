# ADR-068: your own status

Status: **Accepted** (maintainer, 2026-12-09: questions 1 and 3 to 5 as proposed; pages break through "do not disturb", by a per-contact mark, section 6). Русская версия: [068-status.ru.md](068-status.ru.md). PLAN.md W13. Builds on [ADR-014](014-incognito-contacts.md) (incognito profiles), [ADR-023](023-anonymous-queues.md) (queues, connection isolation), [ADR-025](025-replies-edits-reactions.md) (`Understands`, unknown kinds), [ADR-028](028-second-device.md) (devices), [ADR-041](041-delivery-and-read-receipts.md) (a setting that tells contacts something, gathered sends), [ADR-046](046-notes-to-self.md) (bodies between our own devices) and [ADR-067](067-group-nicknames.md) (the `(seq, device)` register).

## Context

Today a contact knows about us only our nickname, our fingerprint and our `Understands` level. Muting is local: nobody learns that we muted them. W13 asks for a status a person sets for themselves: "do not disturb" and, if they want, a short text ("on holiday until Monday"). Contacts see it next to the nickname. Everything stays inside end-to-end encryption.

What this is not: no "online", "last seen" or "typing". Those describe the device rather than the person's choice, and PLAN.md section W rejects them as metadata. A status changes only when the person changes it, or ends at a time they chose. Nothing is sent automatically when an app starts, locks or goes offline.

The pattern for a body sent to every contact is `Body::Understands`: `Engine::deliver` sends it once per contact over Olm, before anything that could use it, and the receiver stores `Contact.understands`. The pattern for a register written by several devices of one person is ADR-067.

## Risks

- A status sent to every contact in the same second is N writes into N queues at once. With per-contact connection isolation (ADR-023, section 7), especially under Tor, timing is the main thing left that could tie a person's queues together. A burst per status change hands the relay a fresh, clean correlation sample every time.
- The same text arriving at the same moment at an incognito contact (ADR-014) and at a main-identity contact lets two contacts who compare notes link the profile to the identity.
- Two devices of one person can change the status concurrently, and contacts can receive the writes in any order.
- A stranger with a pending request, a blocked contact, or a relay moving envelopes between queues must not be able to set a status that is shown.
- The text is peer-chosen input: terminal escapes, bidi controls, newlines, length.
- `until` is compared with the receiver's clock, not the sender's.
- Rule 18: someone who never enables the feature must see nothing new.

## Decision

### 1. Wire format

One variant is appended to `proto::Body` immediately before the skipped `Unknown` sentinel; all existing discriminants stay. `KNOWN_KINDS` becomes 55:

```rust
Status {
    seq: u64,
    device: Ed25519Key,
    dnd: bool,
    text: Option<String>,
    until: Option<u64>,
}
```

- `dnd`: "do not disturb".
- `text`: an optional short text.
- `until`: Unix seconds UTC after which the receiver stops showing the status by itself. The sender does not need to be online at that time and sends nothing then.
- `device`: the device whose write this is in the `(seq, device)` order (section 4). It is in the body, as in ADR-067, so that another of the person's devices can pass on the winning write unchanged (section 3). It never names whose status it is: that is always the authenticated sender. A dishonest sender who puts any key there affects only the tie-break of their own status.
- `dnd == false`, `text == None`, `until == None` is the reset: no status.

### 2. Limits and malformed input

A new `proto::check_status_text`, used when a body is built and when it is decoded:

- `text`, when present, is non-empty after trimming, at most `MAX_STATUS_CHARS = 80` Unicode scalar values and at most `MAX_STATUS_BYTES = 320` bytes, and contains no control character (`char::is_control`, which also excludes `\n` and `\r`: one line only). The byte limit keeps the wire bound simple; the character limit is what a person sees in the form.
- `until`, when present, is non-zero, and the body is not a reset: an `until` with neither `dnd` nor text means nothing and is malformed.
- `seq == 0` is malformed (it is the "never written" value of the register).
- Any violation is `Error::Malformed` while decoding (`Error::TooLarge` for a too-long text, as `check_nickname` does) and an error when building. Trailing bytes and non-canonical postcard stay malformed.

Display additionally passes the text through `clean`, the same as nicknames (bidi controls and escapes removed). It is plain text: never Markdown (ADR-048), never a link, never opened (rule 9). A text that is empty after `clean` is shown as absent.

The body is far below the 512-byte one-to-one padding bucket.

### 3. Who receives it

A status write goes to a contact `c` when all of these hold:

- `c` is a person: not `own`, not `notes`, not `ai`;
- the contact is accepted (no pending request either way), not blocked and not `left`;
- `c.profile` is `None`: the contact knows the main identity, not an incognito profile (difference 2);
- `c.understands >= STATUS_LEVEL`.

It goes to all of the contact's devices, like any message to them, but it is **not** wrapped in `Copy` to our own devices: those get it once directly (section 4).

Not to groups (a later ADR, if wanted), not to Notes, not to AI contacts (they are local). A contact below the level gets nothing and nothing breaks for them. When such a contact later says `Understands` 15 or more, or a request is accepted, it becomes due and gets the current status, if it is not the reset, by the rules of section 5.

A contact who is due and to whom we have never sent anything gets nothing while our status is the reset: there is nothing to say.

### 4. The register and our own devices

The register is the one from ADR-067:

```rust
StatusWrite { seq: u64, device: Ed25519Key, dnd: bool, text: Option<String>, until: Option<u64> }
```

- Ordering is lexicographic `(seq, device)`. A write replaces the stored one only when its pair is strictly greater. A repeat or an older write changes nothing.
- A local write uses `seq = max(best known seq + 1, now in Unix seconds)`, the ADR-067 rule, so that a restored backup cannot leave a counter behind the one contacts already hold.
- On the receiver, a write is accepted only if it decrypted in that contact's session (the primary or one of its signed devices, the `via` mapping that already exists), and the contact passes section 3 from the receiver's side (a person, accepted, not blocked). From a stranger's request, from a blocked contact, inside a `Copy`, inside a group or from an incognito profile contact on our side it is dropped.
- Our own devices (ADR-028) keep the same register for our identity. The device where the person sets a status applies it at once and sends it directly to every own device that reads level 15, in the same way notes go between devices (ADR-046). A device accepts it only from an own device and only if `device` is in our signed device list. Our devices then show the same status and obey the same "do not disturb" (section 6).
- The authoring device sends to contacts. Another device does not resend writes it learned from a sibling. The exception is a contact that becomes due on that device (accepted there, or announcing level 15 there): it gets the current winning write byte for byte, with its original `seq` and `device`.
- A newly linked device receives the current write from the device that linked it, with the contacts it is handed.

### 5. When it goes: gathered, not a burst

The task offered (a) sending to everyone at once, and (b) sending with the next message to each contact and separately only to those who got nothing for a while. (a) is the simplest, but it is exactly the per-change burst of the first risk: it would undo, for every status change, the timing protection ADR-023 and ADR-038 keep for queues. The chosen rule is (b), built from parts that already exist for receipts (ADR-041, section 3):

- Each contact remembers the key `(seq, device)` it was last sent (`status_sent`), when (`status_sent_at`) and a pending moment (`status_due_at`).
- When the register changes, every eligible contact whose `status_sent` differs gets its own `status_due_at`, drawn uniformly from **1 to 10 minutes** later, independently per contact. If a moment is already pending it is kept: later changes do not push it back.
- If anything goes to that contact earlier (a message, a reaction, a receipt), the status goes right before it in the same flush, as gathered receipts do. Someone who writes to us during "do not disturb" therefore usually learns it with our delivered receipt within half a minute.
- Whatever goes, it is always the current winning write. **At most one status per contact per 60 seconds**: several changes inside a minute collapse into the last value; five changes in a minute make one send per contact.
- Own devices get it at once, at most once per 60 seconds too. That traffic already exists for notes and adds no new kind of signal.
- `status_due_at` is persisted. At unlock, a moment already in the past is drawn again from 1 to 10 minutes after unlock, so a laptop opened after a week does not send N statuses in its first second.
- The send itself sits in the outbox like any message: offline, it goes when the link is back.
- Expiry by `until` sends nothing. Each side drops the status by its own clock.

The price is honest: a contact sees a change up to about ten minutes late, and only while one of our apps runs. If the person sets a status and closes the laptop at once, contacts see it after the next start. Notifications on our side change at once (section 6).

### 6. "Do not disturb" on one's own devices

While our own status has `dnd` and has not passed `until`:

- the apps behave as if every chat and every group were muted: no sound, no system notification, no Android push notification, no toast. Unread counts and badges keep counting, and nothing is dropped;
- **@mentions in groups do not break through** (difference 6). A group mute lets mentions through because the person silenced one noisy group but still wants to hear when addressed; "do not disturb" is a request for quiet everywhere;
- **pages (ADR-040) break through** (maintainer's decision): missing an incident is worse than a sound during quiet time. A page is an ordinary text, and recognising it by its `ack` line would be scanning message content, which rule 15 and ADR-006 forbid. So the exception is local and per contact: a contact marked **Notify during do not disturb** notifies as if there were no status. The on-call person marks the contact that sends the pages (the server's termchat identity). The mark is stored only on our devices, never sent, shown only while the Status setting is on, and deleted with the contact. A group mute of that contact's groups is not affected: the mark covers direct messages only;
- the scriptable mode (`recv`, `watch`, webhooks, `page`, ADR-024 to ADR-040) is not changed: it is automation, not notifications.

For contacts the status is only shown. Their sending is not blocked or delayed, and their app does not change their own notifications because of our status.

### 7. Rule 18: the setting

**Status** is a new setting in `Settings` next to the receipt settings, **off by default**, per device, like the receipt settings.

- Off: no "Set status" menu item, no form, no icon, nothing is sent; statuses that arrive from contacts are dropped and not stored, and those already stored are deleted; own writes from our other devices are dropped as well. The update changes nothing on the screen of someone who does not turn it on.
- Mutual, as read receipts: those who do not show their status do not see others'.
- Turning it off while our status is set clears it first: a reset write goes to the contacts who were sent the status, by section 5, and to our own devices. Otherwise contacts would keep seeing a status the person can no longer see or change.
- On: a **Set status** item appears in the menu where the profile actions are (TUI command menu, desktop menu, Android overflow menu), without an ellipsis (rule 16).

The form: a **Do not disturb** switch, one line of text with a counter to 80, and a duration: **No end**, **1 hour**, **8 hours**, **1 day**, **1 week** (difference 9). Buttons **Save** and **Clear status**. The durations are computed locally to `until`; there is no free date picker in this ADR.

### 8. Where it is seen

- **Contact list** (desktop, Android): the do-not-disturb mark, our own pixel sprite from the engine drawn like the existing `muted` icon, goes next to the name; the text goes after the existing state line, `ENCRYPTED · on holiday until Monday`, shortened with an ellipsis when it does not fit. The security state (`NOT VERIFIED`, `BLOCKED`, `CONTACT REQUEST`) is never replaced by a status (difference 7).
- **Chat header** (desktop, Android): the same mark and the text under the name, after the encryption state.
- **TUI**: the chat header gets one more flag in the same row as `! not verified`: `do not disturb · on holiday until Monday`, or only the text. In the list, a one-column mark beside the muted `~` (a terminal has no sprites). No new panel.
- **Our own status**: the person sees it in the Set status form, and the do-not-disturb mark next to their own name where the apps show it (TUI status bar, desktop and Android top bar). Without it the silence would look like a fault.
- **Notifications** carry no names or texts today (ADR-008), so they get no status.
- No emoji, no system glyph fonts, no pictures.

### 9. Storage and backup

- Our register is `Data.status: Option<StatusWrite>` in the encrypted state, and in the backup like the rest of `Data`: dropping it would roll back `seq` (ADR-067, same reason).
- A contact's status is `Contact.status: Option<StatusWrite>`, only the winning value. With it, `status_sent`, `status_sent_at`, `status_due_at`. All are `#[serde(default)]` and skipped while empty, so older files open unchanged.
- Once `until` has passed, the content is deleted (`dnd = false`, `text = None`, `until = None`) on the next tick or load, but `seq` and `device` are kept, so a late older write cannot bring the old status back.
- The text is not a secret but is personal: it never appears in logs, errors, push payloads or notifications.

### 10. Older clients

`STATUS_LEVEL = 15`, `UNDERSTANDS = STATUS_LEVEL`. Below 15 nothing is sent, so an older client has nothing to drop; if it ever gets one, ADR-025 section 7 skips the unknown kind. The audit S1 order holds: proto without announcing, engine, tests, apps, and only then raising `UNDERSTANDS`.

### 11. Rule 14

Only `dnd`, the text and `until`. No emoji avatar, place, activity templates, mood, "back at" separate from `until`, or any other field. What a person writes into the text is their choice; the guides say that contacts can copy it.

## What contacts and the relay see

- **A contact** who receives it sees the status, the end time if any, and roughly when it was set (arrival time, blurred by section 5). A status arriving shows that one of our devices ran within the last ten minutes or so, no more than any message does. Contacts can copy and keep the text; `until` reveals a chosen time, for example the end of a holiday.
- **The relay** sees one more small Olm message per eligible contact per change, in the smallest bucket, which it cannot tell from "ok". It does not see the text, the flag or that it is a status. The messages go either next to other traffic to that contact or at independent random moments over about ten minutes. That is weaker than no message: over many changes a relay that watches all queues may still notice that roughly the same set of queues receives one small message within ten minutes, and so estimate the number of contacts and group the queues. With a shared connection, or without Tor, the relay can already group them (ADR-023) and pacing adds little. Not sending statuses (the default) removes this.
- **Incognito contacts and groups** get nothing.

The threat model gets this paragraph in phase 2.

## Not a new cryptographic protocol (rule 1)

A new plaintext variant inside the existing Olm sessions. vodozemac, Olm, Megolm, signatures, padding, the relay and its frames do not change. No new dependency.

## Required implementation tests

1. proto: round trip; text at 80 characters and at 320 bytes accepted, 81 characters or 321 bytes rejected; empty, whitespace-only, newline and control characters rejected; `until == 0`, `until` on a reset, `seq == 0` rejected; trailing bytes; the `Body` fuzz target covers the new variant.
2. A status is set and a contact sees it; the reset removes it; an `until` in the past is not shown, and its content is deleted while `(seq, device)` stays.
3. A repeat and an older `seq` change nothing; equal `seq` is decided by `device`; a status from a non-contact, a pending request, a blocked contact, inside a `Copy` or to an incognito contact is dropped.
4. Two own devices: concurrent writes converge by `(seq, device)`; a write from a key not in our device list is dropped; a contact accepted on the second device gets the winning write byte for byte.
5. A contact below level 15 gets nothing; after announcing 15 it gets the current status; a new contact gets it after the request is accepted; the reset is not sent to someone who never got a status.
6. Setting off: nothing goes out, nothing is stored or shown, stored statuses are deleted; turning it off with a status set sends the reset.
7. Pacing: five changes within a minute make one send per contact with the last value; the send waits 1 to 10 minutes or goes right before the next message; overdue moments are drawn again at unlock.
8. "Do not disturb" silences own notifications in chats and groups, mentions included, and expires at `until`; unread counts still grow. A direct message from a contact marked **Notify during do not disturb** still notifies; the mark is never sent and disappears with the setting off.
9. An older data file and an older backup open unchanged; a restored older backup still writes a winning `seq`.
10. FFI exposes the contact's status and our own; the menu item and buttons have no ellipsis; with the setting off no new item appears in any app.

## Differences from the task's proposals

1. **`device` in the body.** The task's body had only `seq`. Without it a second device could not pass on the winning write unchanged, and `(seq, device)` would converge differently on different contacts (the ADR-067 reason).
2. **Not to incognito contacts.** The task said "all accepted contacts". The same text at the same time at both would link the profile to the identity, which ADR-014 exists to prevent. A per-profile status can be a later ADR.
3. **Path (b), not (a).** The task asked for the simpler one with an honest record. (a) is simpler, but it would give the relay a clean timing sample on every change, undoing per-contact isolation; (b) reuses the receipt mechanics already in the engine, so the extra cost is small.
4. **The rate limit is per contact, 60 seconds, and silent.** The person can change the status as often as they like; what goes out collapses to the last value. A refusal in the form would be friction with no gain.
5. **Byte limit next to the 80 characters**, and a reset defined strictly (`until` without content is malformed), so a body has one meaning.
6. **Mentions do not break through "do not disturb"**, unlike a group mute. Up to the maintainer (question 1).
7. **The status does not replace the security state line**; it is added after it. Otherwise `NOT VERIFIED` would disappear behind "on holiday".
8. **Expiry keeps the register key** and deletes only the content, so an older write cannot come back.
9. **Durations instead of "Until tomorrow"**, which is ambiguous (midnight or morning, whose time zone).
10. **Turning the setting off clears the status**, and the person sees their own do-not-disturb mark.

## Rejected alternatives

- **"Online", "last seen", "typing".** Device metadata, rejected by PLAN.md section W.
- **Sending to everyone at once** (path (a)): section 5.
- **Status in the contact request or in `Understands`.** It would go to strangers, and mix capability with presentation.
- **Status from the relay or on the relay.** The relay keeps nothing but keys, prekeys and the ciphertext queue (rule 14).
- **Contacts' apps holding back messages to someone in "do not disturb".** It would delay messages for a flag the sender may never see, and give the recipient no say once the status ends.
- **Sending the expiry as a reset at `until`.** An automatic message at a known time is a beacon that the device is on; receivers can expire it themselves.
- **Groups.** One status per group member would be up to 31 copies in a 16 KiB bucket per change; a later ADR if wanted.

## Questions for the maintainer

1. Do @mentions break through "do not disturb"? Proposed: no.
2. Are pages (ADR-040) silenced too? Proposed: yes. **Decided: no, pages break through, by the per-contact mark in section 6.**
3. Pacing window 1 to 10 minutes and 60 seconds per contact: acceptable, or another window?
4. Durations: No end, 1 hour, 8 hours, 1 day, 1 week?
5. Setting name **Status** and menu item **Set status**?
