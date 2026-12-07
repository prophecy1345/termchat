# ADR-042: several group admins, handing over and removing the role

Status: **accepted** (owner, 2026-11-23). Русская версия: [042-group-admins.ru.md](042-group-admins.ru.md). Changes [ADR-027](027-small-private-groups.md), section 4 ("handing the admin role over is postponed"), and builds on [ADR-028](028-second-device.md) (devices in groups) and [ADR-030](030-keys-by-someones-word.md) (keys on someone's word).

## Context

A group has exactly one admin: its creator. Only they add and remove members, set the disappearing timer, hold the admin token of the group's queue on the relay and sign the roster with their identity key. If they leave or lose their device, the group stays readable but can no longer change.

PLAN.md P10 asked for handing the role over. The owner widened it (2026-11-23):

1. **Add an admin** to an existing one, from among the group's members.
2. After that **the first admin can stay or be removed**, but only they can remove themselves. Handing over is a special case: name a new one and leave the role.

The feature is risky: it changes whose signature members trust and gives the queue token to more people. Hence the separate audit section below.

## Decision

### 1. The main admin and helpers

- The roster gets an **ordered** list **`admins`**: 1 to **4** identity keys, each from the member list. **The first one is the main admin** (at first, the creator). The rest are **helpers**, in the order they were made. The `admin` field stays and means "who signed this roster". The signer must be in `admins`.
- **Chain of trust.** A member accepts roster N+1 only if it is signed by an admin from the **last roster they accepted**, N, and the signer had the right to every change between N and N+1 (table below). The first roster comes in the invite, as now: the inviter signs it and must be in `admins`.
- A group **always has a main admin**. A roster with an empty `admins` is invalid.

**Who can do what.** Each member checks this themselves by comparing N and N+1; they do not trust the signer:

| Change between N and N+1 | Main | Helper |
|---|---|---|
| Invite one's own contact | yes | yes |
| Remove an ordinary member (one who left included) | yes | no |
| Remove an admin from the group | a helper, yes | no |
| Make a helper | yes | no |
| Remove a helper's role | yes | only their own |
| Remove the main admin's role or membership | only their own | no (except section 4) |
| Group name, disappearing timer | yes | no |
| Order of `admins` | only when handing over (section 4) | no |

Until a group actually has several admins, everything stays as in ADR-027: one main admin, who is the creator.

### 2. Who can be made admin

- **Only the main admin** makes helpers, and only from **members of the group** whose devices all report `Understands` level 6 or higher (section 7).
- A helper can only **invite their own contacts**, like the creator (ADR-027, section 4). They cannot remove anyone except themselves from `admins`. The main admin takes a member who left (`GroupLeave`) off the roster.
- Members who are not the helper's contacts trust them in what they trusted the creator with: who is in the group. The ADR-030 checks (a member we know as a contact must have the contact's key; a device list is signed by the member themselves) apply to a roster from any admin.

### 3. Rights over the relay queues

The relay protocol **does not change**. The main admin passes the admin token of the group's queue (`AddReader`, `RemoveReader`) to a helper over Olm, one to one, in a new kind of message **`GroupAdminKeys { group, roster_no, queue, token }`** inside encryption. Only the helper's **primary device** receives it (ADR-028, section 7). The receiver accepts it only if:

- they have already accepted roster `roster_no` or newer with themselves in `admins`;
- it came over Olm from a device on the device list (ADR-028) of an admin of that roster;
- `queue` is the group's current queue.

Otherwise it is dropped silently. The token is stored like the creator's token now: only encrypted at rest, `Zeroize`, no `Debug` showing the value, never in logs or errors (rule 6).

### 4. The main admin leaves: hand over or exit

Nobody but the main admin can remove the main admin. There are two ways:

- **Hand over** ("Hand over admin"): the main admin signs a roster with the chosen member first in `admins`, and themselves either dropped from `admins` (staying a member) or removed (leaving the group). If the successor was not a helper, this also makes them admin. The main admin then moves the group (section 5) and passes the new queue's token to all remaining admins.
- **Exit without naming a successor** (the main admin leaves the group with `GroupLeave`): **the next one in `admins`**, the helper made earliest, becomes main. With no helpers, the group, as now, stays without an admin and cannot change.

In the second case the roster is signed not by the main admin but by their successor. So that a helper cannot announce the main admin's exit on their own, the main admin's exit carries a **signed statement**: `GroupResign { group, roster_no }`, signed by the main admin's identity key with its own signing context (like the roster signature). The successor puts it into their roster N+1. A member accepts a roster without the main admin only if:

- the main admin of N signed it, **or**
- it carries the main admin's `GroupResign` from N with `roster_no == N` and a valid signature, and the next one in `admins` signed it.

The statement is bound to the group and the roster number, so it cannot be reused or applied to another group. It is checked from the roster itself, without the queue: a member who was offline checks it the same way.

**If the main admin lost their device** without handing over, nobody can remove them. Helpers can only invite new members. Nobody can be removed, those who left stay on the roster, and the name, the timer and the admin list stay as they are. That is the price of protecting the main admin, and the app says so.

### 5. Removing a helper, and the move

A removed helper stays a member but **knows the token**. So after any admin's role or membership is removed, the group **moves to a new queue**, as after removing a member (ADR-027, section 4). The signer of the new roster does the move. The new queue is created on their home relay with a new token, which goes only to the remaining admins in `GroupAdminKeys`. The old queue is deleted: the signer removes all its readers (`RemoveReader`). Megolm sessions change only if the removed admin left the group. If they stay a member, they keep reading.

If the removed admin called `AddReader` or `RemoveReader` before the move, it only affects the old queue. They do not know the new one.

### 6. Two admins change the group at once

Rosters travel through the group's queue (`Body::GroupRoster` inside Megolm). One queue has one order for all readers. The roster N+1 **written to the queue first** wins. Everyone rejects the second one with the same number by the existing `roster.no <= current` rule. The loser sees the other N+1 before their own, learns their change was not taken and offers to repeat it on top: "change not applied: X was changing the group at the same time; repeat?". A reader they added on the relay but did not get into an accepted roster they remove (`RemoveReader`).

### 7. Old clients

- `Understands` goes to **level 6**: several admins.
- While `admins` holds one key and it is the creator, the roster goes in the old format. Single-admin groups do not change for old clients.
- A roster with `admins` is a **new kind of message**. An old client would not understand it and would stop seeing changes to the group. So making a helper or handing over is possible only when **all devices of all members** report level 6. Otherwise the app names who must update. A group that already has several admins, or whose main admin is not the creator, accepts invitations only to contacts at level 6.
- **No format rollback.** Once a client accepts one roster of the new kind for a group, it never again accepts an old-kind roster for it.

### 8. In the apps

The main admin sees **Make admin** in a member's menu and **Remove admin** in a helper's. A helper sees **Step down** for themselves. The main admin sees **Hand over admin**: pick a member, then "stay in the group or leave". The member list marks the main admin and the helpers differently. Everyone sees system lines in the chat: "X made Y an admin", "X removed Y as admin", "Y stepped down as admin", "X handed the group over to Y", "X left; Y is now the main admin". Every change of rights is visible to all: an admin cannot be made or removed in secret.

## What the relay sees, honestly

- The relay does not see a helper being made: the token travels inside encryption and the relay is spoken to with the same token.
- It sees removing an admin or handing over as a **group move** to a new queue, the same as after removing a member. It cannot tell them apart.
- If the new queue is on another relay (the signer's home relay), the old relay's operator sees the group leave. The new one sees it arrive, and its size.

## Not a new crypto protocol (rule 1)

The roster and `GroupResign` signatures are Ed25519 with identity keys through vodozemac, like the roster signature now, each with its own signing context. Only **whose** signature to trust changes: the rules of the table in section 1 instead of the creator's single key. The token travels over Olm, like Megolm keys and invites. Megolm and Olm are used as in ADR-027.

## Security audit

The attacker in each item is one we expect to meet: a malicious helper, a removed admin, a member, the relay. For each: what they can do, what stops them, and what remains.

### A1. A helper tries to take the group over

- **Remove the main admin's role or membership.** Section 1 table: a member rejects a roster where the main admin is gone or not first, unless the main admin signed it or it carries their `GroupResign`. Every client checks this, not the signer.
- **Fake the main admin's exit.** `GroupResign` is signed by the main admin's identity key and bound to the group and the roster number. A helper cannot create one, and an old one cannot be reused.
- **Make an accomplice admin, or reorder `admins`** to become next. Only the main admin makes admins and changes the order.
- **Change the name or the timer** (for example, turn disappearing off). Main admin only.
- **Remove the other members.** Not possible: only the main admin removes. A helper can only invite their own contacts, everyone sees it as a line in the chat, and the main admin can remove both those invited and the helper.

**What remains: cutting someone off at the relay.** A helper knows the queue token and can call `RemoveReader` on the main admin's reader, or any member's, without touching the roster. That person stops getting the group's messages, and the others do not see it. Cryptography cannot prevent this: the relay does not know whose reader is whose (ADR-023) and cannot check the roster. Defences:

1. Every client **notices losing its own reader**: the relay answers the subscription with "no such queue". The app says "you were cut off from the group on the relay" and suggests asking the main admin. This exists for lost queues (`queue_lost`); groups only need a clear line.
2. A main admin cut off this way is still main for every member. They create a new queue and move the group there: the signer of the new roster does the move, and only they can sign it.
3. Abuse shows in its effects, and the main admin should make helpers only of people they trust. The hint on **Make admin** says so.

The rejected alternative, separate relay tokens with rights only for the main admin, would show the relay the group's structure (see "Rejected").

### A2. A helper moves the group into their own queue without the main admin

A move is a message from an admin telling members the new queue's address. If a helper moves the group without the main admin, the main admin keeps writing to the old queue that nobody reads.

Defence: a member accepts a move only together with a **new roster signed by the same admin** in which every member, the main admin included, has a new reader (`RosterMember.reader`). If the main admin is missing from that roster, it is rejected by A1. If the main admin is in it but no reader was created for them on the relay, that is A1's "cutting off at the relay", and the main admin sees their own reader lost.

### A3. A removed admin

- **The old token** works only for the old queue. The group moved (section 5) and the old queue is deleted.
- **Rosters in their name.** They are no longer in `admins` of the last accepted roster, so their rosters are rejected.
- **Invites with an old roster.** They can send a contact an invite with an old roster, where they are still admin, and the old queue's address. The invitee joins a dead group where nobody writes. The other members are not harmed. Limit: the invitee cannot know the roster is stale. This remains; the app will show "no messages in the group for a long time".
- **Race: removed, but sign something quickly.** Anything they signed after the accepted roster that removed them is rejected by number.

### A4. Passing the token

- **A forged `GroupAdminKeys`** from a non-admin, or from an admin before a roster made the receiver admin: dropped (section 3).
- **The token goes to the wrong device.** Only to the primary device on the helper's own signed device list (ADR-028). Linked devices neither get nor ask for it.
- **A leaked device of any admin** gives the current queue's token. It was one device; it becomes up to four. The limit of 4 and the main admin's power to remove a helper (with a move) bound this.
- **The token in logs, errors, debug output.** The token type has no `Debug` showing the value and is `ZeroizeOnDrop`. A negative test checks that `format!("{:?}")` does not reveal it.

### A5. Rollback and forks of the roster

- **An old roster replayed** (with the previous `admins`): rejected by number.
- **An old-format roster** after the new one: rejected (section 7, "no format rollback"). This closes going around the table through the old `sender == admin` check.
- **Two N+1 branches:** one queue order for all (section 6), and everyone takes the same one. A new member gets the roster from the invite, signed by the inviter. If the inviter is on the losing branch, the invitee moves to the shared branch with the next roster signed by an admin from their roster, or stays in a dead branch as in A3.
- **A member offline longer than 14 days** who missed rosters cannot rebuild the chain. They wait for a roster resend (ADR-028, decision 4). The resend must carry **the whole chain of `admins` changes since N**, or they will reject a roster signed by a helper they do not know. The shortcut "accept the latest if signed by the main admin of N" is safe only if the main admin did not change. Otherwise the chain is needed.

### A6. Substituting members' keys (ADR-030)

A helper, like the creator, vouches for members' keys. A malicious helper could put a key into the roster as someone we know. The ADR-030 checks apply to a roster from any admin: a member who is our contact must have the contact's key, and members we have not verified are marked "added by admin X; you have not verified them". The only new thing: the mark names the specific admin, not "the admin".

### A7. The relay

The relay can reorder, delay and drop entries in a queue, but cannot forge them. It can reorder two N+1 rosters only the same way for all readers of one queue: one queue has one shared order. It could give readers different orders if the queue stores entries per reader. Then different members would accept different N+1 branches. Defence: the next roster N+2 from any admin carries the chain (A5); a member on the other branch sees the mismatch and shows "the group's roster disagrees, ask the main admin". This does not fully protect against a malicious relay, as today: it can also simply not deliver.

### What tests must cover before release

Negative tests for every "no" in the section 1 table. A forged, foreign and reused `GroupResign`. `GroupAdminKeys` from a non-admin, before the roster, to a linked device, for another queue. An old-format roster after a new one. A race of two N+1 rosters. The chain after a gap. Fuzzing the parsing of the new roster, `GroupResign` and `GroupAdminKeys` (rule 4). A check that the token does not show in `Debug`. Before release, a separate review of this code.

## Rejected

- **All admins equal** (the first draft of this ADR): anyone could remove the creator. The owner chose to protect the main admin.
- **Several admin tokens on the relay** (one each, `RemoveReader` for the main admin only): the relay would learn how many admins a group has, the relay protocol would grow, and the move on removal is still needed because the removed one knows `send_id`.
- **Admins voting** on changes: much code and state for groups of at most 32.
- **Handing over without a move:** the removed one would keep the token and could keep adding readers on the relay.
- **Helpers removing a main admin who stays silent for long:** any time threshold is a way to take the group while the main admin is on holiday.

## Clarified during implementation (2026-11-23, approved by the owner)

The roster format (`Roster`) **does not change**. The admin list is a separate signed object, **`AdminList { group, no, signer, admins, resign, signature }`**: `no` is the roster it came with, `signer` an admin of the list before, `resign` the main admin's `GroupResign` when their successor signs. New kinds of message:

- **`GroupAdmins { group, chain }`**: a chain of lists, oldest first, at most 8. It goes right before the roster in the same channel: in the group, in an invite, in a move. A member who fell behind checks the chain from their last list (A5) without getting whole old rosters: a roster of 32 members is about 5 KB, a chain of 8 lists about 3 KB.
- **`GroupResign { group, resign }`**: the main admin's statement, in the group, before their `GroupLeave`.
- **`GroupAdminKeys { group, roster_no, grant }`**: the token, over Olm only. Proto refuses it inside the group and inside a `Copy` to one's own devices.

A list takes effect only when the roster with the same `no` from the same `signer` is accepted. A list whose roster lost the race (section 6) is dropped with it. The roster's `admin` field is its signer, who must be in the list in force.

This changes section 7: instead of "a new kind of roster", `GroupAdmins` next to the old roster. An old client rejects a roster not signed by the creator, so the "all devices at level 6" rule stays. "No format rollback" is no longer needed: there is one format. Instead: while a group has an accepted `AdminList`, a roster without a matching list from the same signer is checked against the last accepted list, not against the old roster's `admin` field.

## Amendment 2 (2026-11-23, approved by the owner): the reader channel and who moves the group

Found during implementation. One to one, an admin talks to a member over their chat (`GroupMove`, `GroupLeave` on removal, `GroupInvite`), so only to contacts. The reader channel (Olm with a one-time key claimed from the reader, ADR-027, section 3) carries only `GroupKey` now. With one admin that was enough: they invited everyone, everyone is their contact. With helpers it is not: members a helper invited are not the main admin's contacts, so on a move the main admin could not send them `GroupMove` and they would drop out of the group.

1. **The reader channel also carries `GroupMove`, `GroupLeave` (removal) and `GroupAdminKeys`.** The receiver accepts them only if the Olm sender is a device of an admin in the list in force, and for `GroupMove` and `GroupLeave` of the **main** admin. Anything else on this channel is dropped, as now. The sender's Olm key comes from the roster an admin signed (as for `GroupKey` now), so nothing new is trusted: a member already trusts the roster for others' keys.
2. **Only the main admin in force moves the group.** Less code, and it closes A2 almost entirely: a helper cannot take the group away, because nobody accepts their `GroupMove`. Hence:
   - **A helper steps down:** they sign the list without themselves and a roster. The main admin, accepting it, moves the group. Until then the former helper still knows the old queue's token. They left on their own, and the window lasts until the main admin's next connection.
   - **Handing over:** the main admin signs a list and a roster with the successor first. If the successor was not a helper, the main admin first sends them `GroupAdminKeys`. The **successor** then moves the group: they sign the next roster, the former main admin no longer can.
   - **The main admin leaves with `GroupResign`:** the successor moves the group, as in section 4.
3. **Only the main admin sends `GroupAdminKeys`**, only to those in their new list, over their chat or the reader.

What the relay sees: nothing new. Olm envelopes already appear in a reader's queue (key transfer), and a `GroupMove` looks like them in size and timing.

Read sections 3 to 5 and A2 with this amendment: where they say the signer moves the group, the main admin does.

## Amendment 3 (2026-11-23, the owner chose option A): the old queue on a move

Found during implementation. Until now the main admin deleted the old queue right after a move (`DeleteGroup`), and that protected members: one who had not yet heard of the move could not write where the removed one would read it. With helpers this cannot stay: members a helper invited hear from the main admin through their reader (amendment 2), the reader lives in the old queue, and `DeleteGroup` would wipe the `GroupMove` before it is read.

1. **Relay: a new frame `RemoveReaderAt { group_id, token, send_id }`.** The same as `RemoveReader`, but the reader is named by its `send_id`: the main admin knows it from the roster for every reader, those a helper made included, while the `recv_id` only for their own. The relay looks for the reader only in this group and only with the admin token. It learns nothing new: it knows the reader's `send_id` already.
2. **A move:** the main admin removes the removed ones' readers at once (`RemoveReaderAt`), sends `GroupMove` (to contacts over the chat, to others through their reader in the old queue) and deletes the old queue once every remaining member has shown up in the new one (sent a key or a message), but **no later than 24 hours**.
3. **Read first, then write:** after connecting to a group, a client sends what it has queued there only once it has read everything waiting in its reader. A member who fell behind a move gets the `GroupMove` first and writes to the new queue.
4. **What remains:** a removed **admin** knows the old queue's token and, while it lives (up to 24 hours), can add a reader for themselves. They would read only what stragglers write there with the old Megolm session, and point 3 makes that nearly impossible. A removed ordinary member has no token and after `RemoveReaderAt` reads nothing.
5. **An old relay** does not know `RemoveReaderAt` and answers with an error. The main admin then deletes the old queue at once, as before, and members a helper invited who are not the main admin's contacts drop out of the group. The main admin's app warns about this. The termchat.app relay is updated with the release (ADR-010).

## Implementation notes (2026-11-23)

1. **The new queue of a move is on the group's relay**, not the signer's home relay: members are connected to it already, and a move does not change the address. Read section 5 and "What the relay sees" with this.
2. **A token that comes before its roster** waits in one slot and is taken only once an accepted roster names us an admin. Only the main admin, or whoever just handed the group over, can put it there; anyone else's is dropped and does not push out the real one.
3. **Lists wait for their roster** per sender (at most 8 from one): a member who sends junk lists pushes out only their own.
4. **A chain over missed rosters** is taken only with the main admin's roster (review of step 2): a helper cannot slip a list that lost a race to a member who fell behind.
5. **"Read first"**: a group counts as read once the relay, after the backlog, sends `KeyCount` for our reader. A goodbye (`GroupLeave`) does not wait: we read no more.
6. **Limit:** if a helper's roster lands in the queue between the main admin's `GroupResign` and `GroupLeave`, the resign goes stale and nobody takes over. The window is narrow (the main admin sends both back to back); the code marks it `shortcut`.

## Amendment 4 (2026-11-23, approved by the owner): after review 2026-11d

Review [2026-11d](../security/review-2026-11d.md) found three holes in this ADR's rules and one in how Megolm sessions are kept (ADR-027). Findings 1, 2 and 4 were confirmed with tests.

1. **The token (finding 1).** `GroupAdminKeys` is taken only if:
   - the sender is the main admin of the list in force and we are a helper; **or**
   - the last list made **us** the main admin, the previous main admin signed it, the sender is them, and we hold no token taken for that roster or later.

   A token is kept with the number of the roster it was given for. A new one replaces it only if given for a later roster. A main admin who holds a token takes no other. Whoever signed themselves out (a helper's step-down is signed by that helper) gives no more tokens.
2. **Roster numbers and doubles (finding 2).** A roster and an admin list are taken only if their number is at most the current one plus **1024**: a member who fell behind still catches up after a long gap, and nobody can take the "last number" (`u64::MAX`). Where we sign, the number grows with an overflow check. `proto` refuses a roster that names one key twice, as it already refuses such admin and device lists.
3. **A member's devices (finding 3).** `GroupDevices` about member M is taken only from the main admin or from the admin whose roster first named M (who invited them). Each member notes who invited whom as rosters come. For members taken before this version, only from the main admin. A helper can no longer drop others' devices and force a move.
4. **Megolm sessions (finding 4, ADR-027).** A session is kept under (member, session id), not under the id alone. A message is decrypted with the session of that id whose member is the sender its plaintext names. A key brought by another member is filed under them and does not hide the real one. No new cryptography: the same vodozemac sessions, another lookup key.
5. **A leave stops writing (note 6).** After any `GroupLeave` the others do not write until the main admin moves the group. If the main admin's device is lost, the first leave stops the group for good. This adds to section 4 ("the group can no longer change"): it then stops writing as well. Written into the threat model; the code does not change.

What the relay sees: nothing new.

## Owner's decisions (2026-11-23)

1. The creator (main admin) cannot be removed: they only leave themselves.
2. At most 4 admins.
3. Only the main admin changes the name and the timer, and after they leave, whoever became main after them.
4. Special attention to the security audit: the feature is risky.
5. Only the main admin makes helpers.
6. A helper can only invite; only the main admin removes.

## Implementation note (2026-11-29): section 6 in the code

From review [2026-11-29c](../security/review-2026-11-29c.md), finding F1. Section 6 was not implemented: each admin kept their own N+1 and the group split for good. Now:

- An admin's own roster is unconfirmed until it comes back from the queue. A rival N+1 read first is judged against the roster ours replaced and taken; ours and its admin list are dropped, the app says "X changed the group at the same time; making your change again", and the change is made again on top (added members, timer, admin list; a resign is not repeated).
- A roster from an invite is unconfirmed until read from the queue. With no roster before it, only the main admin's can replace it.
- An admin signs no new roster while their last is on its way, at most a minute: two in a row could both lose, and the second would still be taken. Joins wait in line; the timer and admin changes answer "try again in a moment".

Nothing changes on the wire.

## Amendment 5 (Accepted 2026-12-07): moderators

Status: **Accepted (2026-12-07)**. PLAN.md W5. This is an amendment to this ADR, not a separate role mechanism beside it. It builds on [ADR-025](025-replies-edits-reactions.md) (`Delete` is a request), [ADR-062](062-group-quote-author.md) (an id alone does not name a group message), [ADR-064](064-pinned-message.md) (a role action accepted against the admin list in force) and [ADR-065](065-group-moderation-log.md) (the local moderation log).

### 1. The role

A **moderator** stands between an admin and an ordinary member. A moderator may:

- remove another ordinary member's message for the members who accept the removal;
- mute an ordinary member for a bounded time, and unmute them.

An admin may do both to ordinary members and to moderators. Nobody may use these actions on an admin's message or membership: a problem with an admin is solved by the admin rules of this ADR, not by moderator actions. A moderator may not act on another moderator either; equal roles do not moderate each other. This avoids fights between equal roles and keeps one escalation path: ask an admin.

A moderator may **not** invite or remove members, make or remove admins or moderators, change the name or timer, move the group, or pin. Nothing here widens the ADR-064 pin predicate.

Only the **main admin** makes and removes moderators. Helpers do not. One writer keeps the role state small and avoids a second race between helpers; the role carries no relay token, so removing it does not by itself require a group move. A moderator must be a current member and must not be an admin. Making a moderator an admin removes the moderator role. Removing a moderator from the group removes the role; re-adding the same key later does not restore it unless the main admin appoints them again.

### 2. Where the role lives, and why not inside `AdminList` itself

The first draft of this amendment put `moderators` inside the existing signed `AdminList`. That cannot be done compatibly:

- postcard encodes a Rust struct as positional fields with no field names and no length around the struct. An old decoder does not ignore a new trailing field, and a new decoder does not treat a missing field as a default; either direction fails or misreads the following bytes;
- `proto` also requires canonical re-encoding (`decode_exact`), so trailing bytes are not accepted;
- `AdminList::signed_bytes` covers the same positional fields, so even a parseable extension would change what old signatures mean.

The wire format of `AdminList` therefore **does not change**. Instead a small companion object is signed with the same identity-key mechanism and is bound to one exact `AdminList`:

```rust
pub struct ModeratorList {
    pub group: GroupId,
    pub no: u64,                    // roster number of the paired AdminList
    pub signer: Ed25519Key,         // the same signer
    pub admin_signature: Signature, // the exact AdminList it extends
    pub moderators: Vec<Ed25519Key>,// the complete set, not a delta
    pub signature: Signature,       // MODERATORS_CONTEXT over the fields above
}
```

A new plaintext kind carries it:

```rust
Body::GroupModerators {
    group: GroupId,
    list: ModeratorList,
}
```

The companion goes immediately after `GroupAdmins` and before the roster it belongs to, wherever that chain is sent: in the group, in an invite, in a move, or in a catch-up resend. `moderators` has no duplicates and at most `MAX_GROUP_MEMBERS` entries; the engine also requires every entry to be a current non-admin member.

A change of the moderator set is one logical ADR-042 change:

1. the main admin signs a roster N+1 (often a roster whose members, name and timer are unchanged) and an `AdminList` for it;
2. they sign a `ModeratorList` with the same `no` and `signer`, naming that admin list by `admin_signature`;
3. the roster, admin list and moderator list win or lose the existing section-6 race together. A companion whose roster or admin list loses is dropped with them.

The set is complete. Until the first accepted companion, a group has no moderators. An admin list without a companion does not change the moderator set. If a receiver cannot match `admin_signature` to a verified admin list in its chain, it fails closed: no moderator powers until the main admin reissues the same set on a fresh list.

Only the main admin **of the admin state before the change** may sign a companion whose set differs from the previous set. Because the binding names one exact admin list, the main admin also reissues the unchanged set as a companion whenever they sign a fresh admin list; a byte-for-byte repeat for the same admin list adds no information and is not sent. Since the first appointment always creates an `AdminList`, even in a group that had only the creator before, every later moderation action has a `list_no` to name.

A helper cannot sign or reissue a moderator companion. A sequence of helper-signed admin lists therefore cannot carry the role forward: once the companion's exact admin list has left the bounded chain, receivers fail closed until the main admin signs a later list and reissues the set. This is a known limit of keeping one writer for the role. The helper's admin changes remain valid, but moderation is never extended on an unverifiable companion.

When a roster removal or promotion makes a listed key ineligible, that roster must carry a companion without the key; if the admins otherwise do not change, the main admin signs a no-op `AdminList` for that roster as above. Receivers treat removal from the member list as ending the role even if a stale or pre-W5 client omits the companion. This can make an old admin client disable moderation accidentally; it cannot let that client extend a role.

### 3. Removing somebody else's message

A new kind is needed. Extending `Body::Delete` has the same postcard compatibility problem as extending `AdminList`, and `Delete { id }` still has the ADR-062 ambiguity:

```rust
Body::ModDelete {
    target: Ref,
    author: Ed25519Key,
    list_no: u64,
}
```

`author` is the primary identity key of the target message's author, as in `Pin` and `Vote`; the pair `(author, target.id)` names the message. `target.theirs` must agree with `author != sender`. A moderator deletion of the sender's own message is invalid: the author uses ordinary `Delete` for that.

The receiver applies a `ModDelete` only when all of these hold:

1. it came inside the named group from a device that Megolm and the roster map to the sender identity;
2. `list_no` is the number of the receiver's current accepted admin list;
3. the sender was an admin in that list, or a moderator in the moderator set effective at that list;
4. the target author is below the sender in this order: ordinary member < moderator < admin. In particular, a moderator cannot remove a moderator's or an admin's message, and nobody can remove an admin's message through this kind.

A future `list_no` means the action arrived before the role state it names. The engine may hold at most 16 such actions per group, oldest first, and drops the oldest when full; a stale `list_no` after a newer admin list is accepted is dropped. Once a newer admin list is accepted, a delayed action signed under the old one does **not** apply. This chooses revocation over late application. Redelivery of the same valid action changes nothing twice.

The target may be a text `Message` or a poll: both live in the author's `u64` message-id space. Documents are outside this amendment because they do not have such an id. Making a document removable needs an ADR-017/ADR-025 amendment of its own; this amendment does not add one silently.

An effective removal wipes the target exactly as the author's `Delete` does: text, poll data and reactions go away locally. The row left behind says **“Message removed by <moderator>”**, with the name cleaned by the same engine path as every other nickname. It does not show the removed text. This remains a request, as ADR-025 says for `Delete`: a modified client, a screenshot, a backup or an old client can keep what it already kept.

If the target has not arrived yet, the receiver keeps a tombstone `(author, id)` and applies the removal if that message arrives. Tombstones are bounded: at most 128 per group and at most 14 days, the group queue's retention period; older or excess tombstones are evicted. If the target is already deleted, expired or unknown after that, the action has no further effect.

### 4. Muting a member for a bounded time

The honest part comes first: in end-to-end encryption a relay cannot be told whom a ciphertext is from, and a modified client of the muted member can keep writing. This is a **soft, cooperative timeout**, not a security boundary and not a ban. It is enforced by the muted member's client refusing to send and by the other clients hiding what arrives during the timeout. Documentation and UI must say “mute” or “timeout”, never that the member cannot possibly write.

One kind covers mute and unmute, because both are writes to one per-member register:

```rust
Body::ModMute {
    member: Ed25519Key,
    list_no: u64,
    at: u64,             // sender clock; orders the register
    until: Option<u64>,  // Some = muted until then; None = unmute
}
```

For a mute, `until - at` must be exactly one hour, one day or seven days. There is deliberately no “forever”; removal from the group is the existing permanent measure. Overflow, subtraction underflow, or any other duration is malformed. `at` more than 24 hours ahead of the receiver's clock is dropped, using the same clock bound as `Pin`.

The sender uses `at = max(now, current.at + 1)` for that member when they know the current register. An incoming write replaces it only if it is greater: larger `at`; on equal `at`, the larger sender key byte-wise; on the same key, a mute beats an unmute and the later `until` wins. Repeats are ignored. The role and freshness checks are the same as for `ModDelete`, including `list_no`.

A target may be muted only under the same role order as in section 3: a moderator acts on ordinary members; an admin acts on ordinary members and moderators; admins are not muted. Any moderator or admin who could have muted that target may unmute them, whoever wrote the mute.

The receiver uses **its own time of first reading the group envelope**, never the muted member's clock:

- a message first read while the member's mute is active locally is not shown, does not notify and does not become unread. Once hidden this way it does not reappear after expiry or unmute;
- a message first read after the mute has expired or been lifted is shown, even if the muted member claims to have written it during the timeout;
- a message already accepted and shown before the mute write arrives is not retroactively hidden. If it should go away, that is what `ModDelete` is for;
- when several devices are offline and catch up at different times, their boundaries can differ. This is inherent to a soft measure and is accepted.

“Message” here means member-authored group content: `Message`, `Poll`, `Vote`, `PollClose`, `Edit`, `React`, `File`, and moderator actions. `GroupLeave` is always accepted. The author's own `Delete` is also accepted, because it removes content rather than adding it. Cryptographic key shares and relay frames are not user content and are outside this filter.

The muted member's own client hides the input for that group and does not queue new content while its local mute state is active. Content already in the outbox is not transmitted during the mute; it is not secretly deleted. The client can still leave the group and delete its own earlier messages.

### 5. Moderation log rows (ADR-065)

ADR-065 gains these local rows, with keys rather than names in storage:

1. `ModeratorMade { by, member, roster }` — the main admin appointed a moderator; `roster` is the paired roster/admin-list number.
2. `ModeratorRemoved { by, member, roster }` — the role was removed, including removal caused by promotion to admin or removal from the group.
3. `MessageRemoved { by, author, target, list_no }` — a verified `ModDelete` became effective or was recorded as a tombstone. `target` is `(id, author)`; no message text, file name or poll content is stored.
4. `MemberMuted { by, member, seconds, list_no }` — a mute write became the current register. `seconds` is one of the three permitted durations. The row is still written if the device learns it only after that duration has passed: it is a verified moderation fact, while hiding is governed by section 4.
5. `MemberUnmuted { by, member, list_no }` — an unmute write became the current register.

The ADR-065 rules do not change: rows are written only after verification and application, duplicate delivery does not duplicate them, rejected actions never produce rows, the 500-row cap applies, names are only display labels, and the log is local, never sent. A second removal of an already removed message or a repeated mute write produces no second row.

### 6. Interface and rule 18

A group with no moderators shows nothing new to ordinary members, and nothing on the chat list or main screen. The main admin alone sees **Make moderator** in the existing member menu for an eligible member; once someone is a moderator, the main admin sees **Remove moderator** there. A moderator or admin sees **Delete for everyone** only on a message they may remove, and **Mute** only for a member they may mute. The mute choice is a plain list: **1 hour**, **1 day**, **7 days**. No item ends in an ellipsis.

A removed message occupies one line: “Message removed by <name>”. Names go through the same `clean` path as all nicknames. There are no new badges, tabs, banners or pixel icons. The muted member sees only the group's existing input area replaced by the fact that they are muted and, while known, when the timeout ends locally. Role marks, if any, stay inside the existing member list and moderation log, not on the main screen.

### 7. Older clients

`UNDERSTANDS` becomes 12 (`MODERATION_LEVEL = 12`) because new plaintext kinds exist. The feature is still additive:

- `AdminList` and `Roster` bytes are unchanged;
- a client before level 12 does not understand `GroupModerators`, `ModDelete` or `ModMute`, so it does not apply the role, the removal or the timeout. As with polls, an old group parser can count such a body as a gap;
- no fallback text is sent, because fallback lines would look like user messages and were rejected in ADR-025;
- the moderator actions are valid only in group traffic, never in direct chats, Notes or `Copy`. `GroupModerators` may travel over the same direct or reader channels as `GroupAdmins`, because invites and moves need it.

This is acceptable because both moderation actions are best-effort rather than hard guarantees. It also means the apps must never claim that every member's copy was changed.

### 8. What relay and outsiders see

Relay and outsiders see ciphertext only. `GroupModerators`, `ModDelete` and `ModMute` travel inside the existing Megolm group encryption, or inside Olm where admin lists already travel for invites and moves. They are small padded messages; the relay sees that something was sent and when, but not whether it was a text, a role list, a removal or a mute. The relay does not change and cannot enforce a mute.

No new dependency is needed. This is not a new cryptographic protocol: the companion signature is the same vodozemac Ed25519 identity-key signature pattern as the roster and admin list, with its own signing context; the messages themselves use the existing Megolm authentication.

### 9. Rejected inside this amendment

- **A field added to `AdminList` or to `Body::Delete`.** Not wire-compatible in postcard and not canonical under `decode_exact`.
- **A separate unanchored moderator list.** It would need a second consensus/ordering mechanism. The companion is bound to the exact signed admin list and shares its roster number and race.
- **Relay-enforced mute.** Impossible without showing the relay which ciphertext belongs to whom, and contrary to the encryption model.
- **A “forever” mute.** That is removal from the group, which already exists.
- **Moderator powers over admins or fellow moderators.** Equal or higher roles are not a target; escalation goes to the admin rules.
- **Retroactive hiding based on the muted member's clock.** The muted member's clock is not evidence. The receiver's first-read time is the only honest local boundary; the moderator's `at` only orders the mute register.
