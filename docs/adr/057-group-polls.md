# ADR-057: polls in groups

Status **proposed**, pending maintainer approval. [Русская версия](057-group-polls.ru.md).

## Context

Q7 calls for polls in private groups. A poll is a message in the group's history, with fixed options, a tally and a way for the author to close voting. It builds on message references and disappearing messages ([ADR-025](025-replies-edits-reactions.md)), encrypted groups ([ADR-027](027-small-private-groups.md)) and linked devices ([ADR-028](028-second-device.md)).

## Risks

- A member could try to vote as someone else, close someone else's poll, replay an older vote or fill the pending queue with votes for nonexistent polls.
- Different devices can receive a poll, a vote and a close in different orders. Old clients cannot show the poll or take part in it.
- Everyone who receives and decrypts the group messages can read who voted and what they chose. A member can keep a copy. The relay handles ciphertext and still sees queue, timing, and padded size metadata.

## Decision

### 1. Plaintext and limits

Append three wire variants to `proto::Body` immediately before the skipped `Unknown` sentinel. Keep the existing discriminants and update `KNOWN_KINDS`.

```rust
Poll {
    id: u64,
    sent_at: u64,
    expires_in: Option<u32>,
    question: String,
    options: Vec<String>,
    multi: bool,
}
Vote {
    target: Ref,
    author: Ed25519Key,
    choices: Vec<u8>,
    seq: u64,
}
PollClose { id: u64 }
```

A poll uses the same random message ID space as text. Within the group, the poll is identified by its author's primary identity key and ID. Existing `Delete`, `reply_to` and `React` use the poll's message ID through the usual group paths. The question and options are fixed once the poll is sent. A `Vote` carries the author's key as well as `Ref` because `Ref.theirs` can distinguish the voter's own poll from others' polls but cannot distinguish two other authors with the same ID. Reject an inconsistent `theirs` bit. For `PollClose`, the authenticated sender supplies the author.

- The question must contain non-whitespace text and fit `MAX_TEXT_BYTES` (16,000 UTF-8 bytes). There are 2 to 10 options. Each must contain non-whitespace text and have at most 100 Unicode scalar values. The question and options together have a 16,000-byte budget so the body, headers and padding fit the existing 16 KiB bucket. Display the question and options as plain text.
- Choices are distinct zero-based indices. The decoder rejects more than ten choices, duplicates and any index of ten or higher. Once the target is known, validate that each index is below its option count and that a single-choice poll has at most one choice. An empty list withdraws the ballot.
- Bad poll fields return `Error::Malformed` during decoding. The same rules validate outgoing bodies. The engine applies the checks that need the referenced poll before it changes any state. Invalid input is discarded without panicking.

### 2. Votes and closing

Count only messages from a device authenticated by the group's Megolm receive path and mapped to a current member by the roster and its verified device lists. A vote is attributed to that member's primary identity. The author can vote and can close from any of their admitted devices. Being an admin gives no authority to close another member's poll.

Keep one latest ballot per member per poll. The sending device uses the highest `seq` it knows for that member and poll plus one, starting at 1. Refuse a local increment that would overflow. Higher `seq` wins. For concurrent ballots with the same `seq` from different devices of one member, the lexicographically greater authenticated device key wins. Ignore a repeat of the same `(seq, device)`. Keep the winning sequence even for a withdrawal so an older ballot cannot bring it back. Count distinct members with nonempty ballots as voters. For each option, show its count and its share of those voters, with zero share when nobody has voted. In a multiple-choice poll the shares can add to more than 100%.

An accepted ballot stays in the tally after its voter leaves. Further votes from that identity require current membership. Close freezes the local tally on receipt. Ignore ballots received after the close and keep the close idempotent.

To handle delivery out of order, keep at most 64 authenticated votes and closes for unknown polls in memory per group, for at most five minutes from receipt. Drop the oldest at capacity. When the poll arrives, apply its waiting updates in local arrival order after checking membership and poll-specific limits. Drop pending updates for a known poll when it is deleted or expires, and clear pending updates when the local group history is cleared or the group is left.

### 3. Compatibility and linked devices

Set `UNDERSTANDS = 10` and add `POLLS_LEVEL = 10`. The existing group checks use a known contact's `understands` for devices and admins. A roster also contains people who are only known as group members. Reuse `Body::Understands` inside the encrypted group so every admitted device can report its own level, including a primary with no contact entry. Record the level under the authenticated device key for that group and discard it when that reader is removed. Announce on opening the group connection and on a change to its reader set. Reply once to the first announcement from a newly seen device so it can learn earlier readers' levels. Receiving an announcement creates no history item or notification.

Hide the poll creation action until all other current group readers have advertised level 10 or higher. Check the same condition in the engine at creation and before first sending a queued poll. Existing polls remain usable on supporting devices if a new reader joins or a device downgrades. A level below 10 drops the three new group bodies, so the old device sees no poll, vote, or close. Normal group chat continues. The old group parser can count an unfamiliar body as a gap if a later message arrives. A device can downgrade while its previous announcement is still cached.

A text fallback would let old clients read the question and options. It would leave them without voting, withdrawal, and closing, and the shared group queue would give updated clients another message to reconcile. Gate creation instead so the readers known at send time can participate.

Use the existing group queue and `GroupDevices` fan-out for polls, ballots, and closes, including when the sender belongs to our own identity. Own-device receipt applies them without a second notification. A linked device receives live group traffic from the time its reader is admitted. The contact-only `Copy { contact, body }` from ADR-030 cannot name a group and its receive handler files into a contact chat. The group queue already delivers the original to other devices, so an extra Olm copy would duplicate delivery and need a new group address. The `one_level` decoder can read each new nonrecursive body inside a `Copy` and still checks shape and nesting. The engine applies poll bodies only in authenticated group traffic, including rejecting them on the contact-copy route. `Note` rejects them.

### 4. History and notifications

Store the poll and its ballots in the existing encrypted chat history. New stored fields have Serde defaults so old state opens. Use the group timer at creation for `expires_in`. The sender's timer starts at creation, and a receiving device starts it when it receives the poll, as for group messages. Delete and expiry remove the question, options and ballots together and drop queued ballot or close updates for that poll. A reply looks up the original locally and carries no copy of the question or choices.

A new poll gets the normal group unread and notification behavior, subject to mute. A poll never uses the text-mention exception to mute. An effective nonempty vote from another member can notify only the author, also subject to mute, without adding an unread message. Withdrawals, repeats, close, and own-device echoes are quiet. As with any group ciphertext, the relay can still wake the app to fetch and decrypt before the app decides whether to notify.

In the terminal, desktop and Android clients, the creation form has a question, options and a multiple-choice toggle. Show the counts, shares and own selection. The user votes by selecting options and sees voter identities by opening the voter list. Only the author has a close action.

## Consequences and limits

- Poll content and votes remain inside the existing Megolm protection and local encrypted history. New arrivals get live traffic from their admission onward. They cannot reconstruct an earlier poll from newer votes.
- The greatest ballot sequence converges when devices see the same valid updates while the poll is open. A close has no shared cutoff or final snapshot. If a vote crosses a close or a roster change in flight, devices can freeze different totals. Pending entries can be lost on restart, by eviction or by timeout. A member's departure can also leave a non-expiring poll without its author to close it.
- Implementation needs wire round trips, malformed-input and fuzz coverage, and engine tests for membership, target validation, vote replacement and withdrawal, stale sequences, closure, delete, expiry and own-device delivery. This ADR precedes code and awaits the maintainer's approval.

## Rejected

- **Anonymous ballots.** Hiding a choice from other members while checking eligibility and tallying needs a separate cryptographic protocol. Rule 1 rules out building it here.
- **Polls in direct chats or Notes to self.** Q7 is for private groups.
- **Public polls, broadcasts and directories.** They fall outside the contact and private-group model of rule 15.
