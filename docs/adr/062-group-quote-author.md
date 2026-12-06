# ADR-062: A group quote keeps its author

Status: **accepted** (owner, 2026-12-06). Русская версия: [062-group-quote-author.ru.md](062-group-quote-author.ru.md). Answers finding 1 of the security review of 2026-12-06 (`docs/security/review-2026-12-06c.md`). Builds on [ADR-025](025-replies-edits-reactions.md) and [ADR-027](027-small-private-groups.md).

## Context

A quote names its target by `Ref { id, theirs }` (ADR-025). In a direct chat `theirs` says whose message it is, and the chat has two people. In a group `theirs` cannot say which member wrote it, so a group quote is found by `id` alone, first match wins. Edit and delete do check the author (the edit comes from the author), and threads (W2) treat two messages with one id as ambiguous.

`id` is random and names a message among its sender's own. A malicious member can send a message that reuses another member's `id`. While both exist, quotes still find the original (first row). Once the original expires or is deleted, every old quote and every answer in its thread points to the copy: the copy appears as what people answered. Severity: low to medium. It needs a member of the group, it changes how old answers read, it reveals nothing.

## Options

1. **Author on the wire.** `Ref` gets the author's key in groups. `Ref` is postcard-encoded inside `Message`, so a new field breaks every older client's decoder; it needs a new message kind and a capability level, as receipts did (ADR-041). Correct, but heavy for a low finding.
2. **Ambiguous means gone.** A group quote whose `id` matches two messages shows "message no longer here", as threads do. Fixes nothing after the original is gone, which is the case the finding describes.
3. **Bind locally on arrival.** When a group message with a quote arrives (or we send one), its target is looked up once, and the target's author is stored with the message, locally, never sent. Later lookups need both `id` and that author. A copy sent afterwards has another author and never matches.

## Decision

Option 3, with option 2 at the moment of binding. No wire change.

- `Msg` gets `reply_author: Option<QuoteAuthor>` (`Mine`, or `Member(key)`), kept in the encrypted state file, default `None` (`serde(default)`). `Mine` instead of our own key: our messages carry no author field.
- On arrival of a group message with `reply_to`, and on our own send: find the messages of this group with that `id`, deleted ones included (a deleted message keeps its thread, ADR-025). Exactly one: store its author (ourselves for our own). None or several: store nothing; the quote reads "message no longer here" and starts no thread.
- Quote lookup in groups (FFI views, desktop, terminal) and the thread index's `parent` use `id` plus `reply_author`. A message with `reply_to` but no `reply_author` resolves to nothing.
- Old messages from before this change have no `reply_author`. On the first load after the update, the binding runs once over each group's history under the same rule (exactly one candidate), so quotes that are unambiguous today stay; a copy already in the history makes them read as gone.
- Direct chats do not change: `theirs` already binds the author.

## Consequences

- A copied `id` can no longer take over old quotes or threads. A quote that arrives while two messages share its `id` reads as gone, the same as threads today.
- A quote that arrives before its target (out of order) binds to nothing and reads as gone; today it would find the target once it arrives. Group messages come through one queue per member, so this needs the quoted member's message to be late; accepted.
- The state file grows by 32 bytes per group answer.
- Tests: the copy-after-expiry case from the review (quote and thread stay with the original, read as gone after it expires); two candidates on arrival; the one-time binding of old history.
