# ADR-064: a pinned message in a chat or a group

Status: **accepted** 2026-12-06 with the owner's decisions below. Русская версия: [064-pinned-message.ru.md](064-pinned-message.ru.md). PLAN.md W6. Builds on [ADR-025](025-replies-edits-reactions.md) (message ids and `Ref`), [ADR-027](027-small-private-groups.md) (groups), [ADR-042](042-group-admins.md) (admins), [ADR-057](057-group-polls.md) (a new `Body` kind with a level) and [ADR-062](062-group-quote-author.md) (an id alone does not name a group message).

## Context

A chat or a group has things everyone should find again: an address, the rules, a meeting time. W6 asks for one pinned message per conversation, shown to every participant as a bar above the messages; a tap scrolls to it.

A pin is shared state, so it travels as a message inside the existing encryption. That is a wire change (rule 2).

## Risks

- A group member without the right pins or unpins, or pins something nobody wrote by reusing another member's message id (ADR-062).
- Two pins cross on the way and devices end up showing different messages; an old pin comes back after an unpin.
- A pin outlives its message and shows text that was deleted or has expired.
- A sender with a wrong or dishonest clock makes their pin impossible to replace.
- Old clients cannot read the new kind.

## Decision

### 1. One pin per conversation

Each chat and each group has at most one pinned message. A new pin replaces the old one.

Compared with "up to N" (Telegram, Discord):

| | One | Up to N |
|---|---|---|
| State | one last-writer-wins register | a set with a per-target add/remove history, a cap, and a rule for which pin falls out at the cap that every device applies alike |
| Wire | one kind | the same kind, but unpin must name its target and a tombstone is kept per target |
| UI | one bar | a bar that cycles or a separate list screen, in three apps |

One is enough for the stated use and keeps the convergence rule trivial. If N is wanted later it is a new kind and level; nothing here blocks it.

### 2. Who pins

- **Chat:** either of the two. Not while the contact is still a request, not in a chat that is blocked, left or read-only.
- **Group:** the main admin alone, the first in `admins` of the admin list in force (ADR-042), as with the group's name and timer. Helpers and other members cannot.
- **Notes to self (ADR-046): no.** Notes already have stars for the same purpose, and a `Pin` inside `Note` would need its own gate for older linked devices.
- **AI contacts (ADR-059): no.** There is nobody to show it to, and the body would have no receiver.

The admin signs nothing extra. A pin is a group message: the Megolm receive path already authenticates the sending device and maps it to a member (ADR-042 amendment 4, ADR-028), exactly as for `PollClose`. Each receiver then checks, itself, that this member **is the main admin** of the admin list **it has accepted** at the moment the pin is read. This is the same trust chain as other admin actions (the list is signed and chained), without putting the pin into the roster: the roster's signed bytes would change for every old client.

Compared with "any member": in a group of up to 32 a single bar that anyone can overwrite becomes a place to fight over; ADR-042 already gives the group someone who decides. Compared with "any admin": a pin is visible and reversible, but it sits over every member's screen, so it goes with the name and the timer, which the main admin alone sets. A helper who should pin is made main by handover, as ADR-042 already provides.

**Room for W5 (moderator).** The wire carries no role. The right to pin is one predicate on the receiver, "sender is the main admin". W5 widens the predicate to its new role; the format does not change. W5 must ship that under its own level, because a client of this ADR would drop a moderator's pin.

### 3. Wire format

One new kind, appended to `proto::Body` right before `Unknown`; `KNOWN_KINDS` becomes 47.

```rust
/// ADR-064: pin `target`, or unpin with `None`.
Pin {
    target: Option<Ref>,
    author: Option<Ed25519Key>,
    at: u64,
}
```

- `target` is the same `Ref { id, theirs }` as in replies and reactions. `None` unpins. One kind instead of `Pin` and `Unpin`: both are the same register write and go through the same checks.
- `author` is the primary identity key of the target's author. **In a group it is required with a target**: `theirs` cannot tell two other members apart (the lesson of ADR-062, solved as in `Vote`). The receiver looks the target up by `id` **and** `author`; a message another member sent with the same `id` never matches, now or later. `theirs == false` must mean `author == sender`; an inconsistent pair is dropped. Because the author is on the wire, the local binding of ADR-062 is not needed here, and a pin whose target arrives later still resolves to the right message.
- **In a chat** `author` must be `None`: `theirs` already names the side.
- `at` is the sender's clock, Unix seconds, and orders pins (section 4).
- `proto` rejects (`Error::Malformed`): `author` without `target`; trailing bytes; `Pin` inside `Note`. `Pin` is allowed inside `Copy` (one level), so our linked devices see what we pinned in a chat (ADR-030). The engine applies the checks that need context (group or chat, the admin list, the clock). Everything in an incoming `Pin` is outside input: no `unwrap()` or `expect()`, a bad one is dropped without a panic and without changing state.
- The pin carries **no text**. Like a reply, it never carries a disappearing message past its timer.

**Level.** `UNDERSTANDS = 11`, `PINS_LEVEL = 11`.

- Chat: `Pin` is sent only to a contact who reported level 11 or higher. Below that the menu has no "Pin", so an old contact never receives it. A `Copy` of a pin goes only to own devices at level 11.
- Group: as with polls (ADR-057, section 3), groups keep no per-member level. "Pin" is always offered to the main admin; a client below 11 skips the unknown kind quietly (ADR-025, section 7) and shows nothing. No fallback text for old clients (rejected in ADR-025: lines that look like messages).
- A client of this ADR shows a local system line when the pin changes: "Alice pinned a message", "Alice unpinned the message". No unread count, no notification.

### 4. Order and races

Each conversation keeps one register: `(at, by, target)`, where `by` is the sender's primary identity key and `target` is `None` after an unpin. The register is kept after an unpin too.

- **Sending.** `at = max(now, register.at + 1)`, with an overflow check. So whoever has seen the current pin always beats it, whatever the clocks say.
- **Receiving.** After the checks of sections 2 and 3, an incoming pin replaces the register only if it is **greater**: larger `at`; on equal `at`, the larger `by` (byte order); on equal `by` (two devices of one identity), a pin beats an unpin and the larger target `id` wins. Anything else is ignored, repeats included.
- **A clock far ahead.** A pin with `at` more than 24 hours ahead of the receiver's clock is dropped. Delivery delay only makes `at` look older, so honest pins pass.

Consequences:

- Two devices of the main admin pin at almost the same time, delivered in either order: everyone keeps the greater one. The same holds when a pin crosses a handover (ADR-042, section 4): the successor has the group's history and the register, their `at` is at least the old one plus one, so their pin wins; a late pin of the previous main admin loses to it — and receivers who accepted the handover roster would drop it anyway.
- An unpin is a register write like any other. A pin older than the unpin loses to it whenever it arrives, so an unpinned message does not come back.
- Chat: the two directions are separate queues with no common order; the rule above is what makes both sides agree. A `Copy` from our own device counts as ours.
- Group, our own pin: applied locally when queued. If an admin list that takes our role away is accepted while our `Pin` is still unsent (ADR-042: read first, then write), it leaves the outbox and the register goes back to what it was.

### 5. Edge cases

The register stores a name, not a message. The bar is drawn only if the target resolves **now** to a message that exists and is not deleted.

| Case | Result |
|---|---|
| Target deleted by its author (ADR-025) | The bar goes away. The register stays, so nothing older returns. |
| Target expired by the timer | The bar goes away. A pin does not extend a message's life. |
| "Clear history" (local) | The bar goes away on this device only; other devices keep theirs. |
| Target not here yet | The register is stored; the bar appears if the message arrives. |
| Target never known (a member who joined later, a new linked device) | No bar. A new member does not learn the current pin until the next one: they have no history either (ADR-027). |
| Document | Cannot be pinned for now: documents have no message id to point at (ADR-025, decision 3). |
| Poll (ADR-057) | Can be pinned; the bar shows the question. |
| Message in a thread (W2) | Can be pinned; the tap opens the thread at that message. |
| System line | Cannot be pinned. |
| Pinner stopped being the main admin (handover, removal from the group) | The pin stays: it was valid when read. The main admin in force replaces or removes it. |
| Group left, or with nobody able to write | The bar stays as it was, read-only. |
| Blocked contact | Nothing is sent to them and nothing from them is taken, as with any message. The bar from before the block stays; "Unpin" is not offered (the chat is not writable). |
| Contact request not accepted yet | An incoming `Pin` is dropped, like `Edit` and `React`. |
| `Pin` over a chat with a group-style `author`, or in a group without one | Dropped. |

The bar shows the first line of the message through the engine's Markdown parser (ADR-048), cut with "…". The menu items are "Pin" and "Unpin" (rule 16). The pin sign is the engine's own pixel icon (`Icon::Pin` already exists).

### 6. What the relay and outsiders see

Ciphertext only, as for any message. Honestly:

- one more message in the queue, in the smallest padding bucket, the same size as "ok" or a reaction. The relay sees that something was sent and when; it cannot tell a pin from a short text;
- in a chat with linked devices, the usual copies to own devices;
- inside the conversation everyone who can decrypt sees who pinned what and the sender's clock (`at`), as they already see `sent_at`;
- a member can keep a copy of the pinned text: a pin protects nothing.

The relay does not change.

### 7. Storage

`Contact` and `Group` in `crates/engine/src/data.rs` get

```rust
#[serde(default, skip_serializing_if = "Option::is_none")]
pub pin: Option<Pin>,   // { at, by, target: Option<(id, author)> }
```

where `author` is `Mine` or `Member(key)`, as `QuoteAuthor` of ADR-062 (in a chat: mine or theirs). No migration: an old file has no field and loads as "nothing pinned"; a file with no pins is written exactly as before. The name does not clash with `Contact.pinned` (a chat pinned in the chat list), but the code and UI text must keep the two apart.

The register lives in the encrypted state file with the rest of the conversation, so it is in the backup (ADR-003) and is gone with WIPE and the duress password like the chat itself.

### 8. No new dependencies, no new cryptography

A new plaintext kind inside the existing Olm and Megolm sessions. vodozemac, the sessions and the relay are untouched (rule 1).

## Consequences and honest limits

- Devices that receive the same accepted pins show the same pinned message. A device that cleared history, joined later or lost the target shows none; that is local and not repaired.
- Acceptance in a group depends on the admin list at the moment of reading. The group queue is read in one order by everyone, so a pin that crosses a change of the main admin is normally judged alike; a device that had to hold a message for a missing key may judge it differently and then disagrees until the next pin.
- A dishonest main admin can date a pin up to 24 hours ahead. Everyone who has seen it still replaces it (`at + 1`); a member who joined after it cannot until then. A receiver whose own clock is more than a day behind drops honest pins.
- A member on an old client sees no bar and no line, and the main admin is not told.
- The threat model gains one sentence in the groups section: the group's main admin chooses what is shown above the group's messages.
- Tests: `proto` round trip, negative cases (cut short, trailing bytes, `author` without `target`, inside `Note`, nested), the `inner` fuzz target; engine: who may pin, both delivery orders of two pins and of pin and unpin, the clock bound, target unknown, deleted, expired, cleared, the same id from two authors, an old state file, the level gate in a chat.

## Rejected

- **The pin inside the roster.** It would be signed like the name and the timer, but it changes the roster's signed bytes for every old client and makes each pin a roster number.
- **A counter instead of a clock** (as poll ballots). A member who joined after pin number 6 starts from zero; made admin, their first pin loses to everyone else's register. The clock needs no shared history.
- **Local binding of the author (ADR-062) instead of `author` on the wire.** It was chosen there to avoid a wire change; here the kind is new anyway, and the wire field also covers a target that arrives after its pin.
- **Fallback text for old clients.** As in ADR-025.
- **Sending the current pin to a new member.** They do not have the message; it would need the text on the wire, past its timer.
- **Pins in Notes, for AI contacts, of documents.** See sections 2 and 5.

## Owner's decisions (2026-12-06)

1. **Only the main admin pins in a group**, as with the name and the timer. Helpers cannot. The receiver's predicate is "sender is the main admin in the accepted roster"; W5 widens it under its own level. Where the text above says "any admin" or "helpers included", the main admin is meant.
2. The local system line "Alice pinned a message" / "Alice unpinned the message" stays.
3. A message inside a thread can be pinned; the tap opens the thread at that message.
4. `termchat recv --json` prints nothing for pins in this step.
