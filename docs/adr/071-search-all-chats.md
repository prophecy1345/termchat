# ADR-071: search across all chats on this device

Status: **accepted on 2026-12-11**. Date: 2026-12-11. Русская версия: [071-search-all-chats.ru.md](071-search-all-chats.ru.md). PLAN.md K7. Builds on [ADR-006](006-abuse-and-reports.md) (no content scanning), [ADR-007](007-abuse-resistance.md) (contact requests), [ADR-017](017-documents.md) (documents as opaque bytes), [ADR-025](025-replies-edits-reactions.md) (message ids), [ADR-027](027-small-private-groups.md) (groups), [ADR-046](046-notes-to-self.md) (Notes), [ADR-048](048-markdown.md) (Markdown), and [ADR-059](059-ai-contact.md) (the AI contact boundary).

## Context

Today a search covers only the open conversation, and each client filters it with its own code. A person often remembers a word but not whether it was in a contact chat, a group or Notes. K7 asks for one search over the local history. The relay must not participate: it sees ciphertext only and must learn neither the query nor the results.

This is not a wire or cryptographic change. It still needs an ADR under rule 2 because the design decides whether a second copy of the history exists, what is shown, and where the query can go.

## Decision

### 1. No search index on disk

Search is a pass over messages already held in memory after unlock. There is no search database, inverted index, cache file or other second persistent copy of the history.

A persistent index is rejected. It would have to be encrypted, migrated, deleted with every message deletion, expired with every disappearing message, wiped with the state, and kept consistent after crashes. A wrong index is both a privacy leak and a correctness bug. The whole state file is already encrypted at rest; an index outside it would weaken deletion unless it reimplements the same properties.

#### Measurement

A temporary harness, not committed, used the real `termchat_engine::data::{Contact, Group, Msg}` types. It built 200 conversations (100 contacts and 100 groups) with 250 live, non-system messages each: 50,000 messages. Every row was searchable, so the scan did not get a smaller corpus through deletions, expiry or system rows. The mixed Unicode corpus was 3,556,600 bytes (2,732,415 Unicode scalar values, average 71.1 bytes per message); the ASCII comparison corpus was 3,494,390 bytes. The query was absent, forcing a full scan. The scan used the proposed simple text rule for visible history: lowercase the searchable text with `to_lowercase`, then `contains`. The generated corpus contained no hidden-request or own-device rows. Both binaries used the release profile (`lto = true`, `codegen-units = 1`, `strip = true`). Corpus construction is outside the timed interval. Unicode rows come from five processes and ASCII rows from three, with 51 warm scans in each.

| machine | corpus | process medians | first scan range | single warm scan range |
|---|---|---:|---:|---:|
| Apple M4, macOS 27.2.1, 16 GiB | mixed Unicode | 10.563–10.960 ms; median of medians 10.640 ms | 10.640–14.559 ms | 10.129–14.821 ms |
| `w11test` emulator, Android API 37, `sdk_gphone64_arm64`, 3.82 GiB | mixed Unicode | 12.098–17.474 ms; median of medians 13.097 ms | 12.523–42.616 ms | 11.533–39.912 ms |
| Apple M4, macOS 27.2.1, 16 GiB | ASCII only | 3.447–4.121 ms; median of medians 4.036 ms | 4.440–4.699 ms | 2.963–7.543 ms |
| `w11test` emulator, Android API 37, `sdk_gphone64_arm64`, 3.82 GiB | ASCII only | 5.751–6.858 ms; median of medians 6.446 ms | 6.401–11.424 ms | 5.210–31.785 ms |

The Android number is native Rust code run in the emulator shell. It measures the scan itself, not UniFFI, Kotlin, Compose, egui or rendering. The emulator uses the host CPU and says nothing about a low-end physical phone.

A preceding screening sweep of the same corpus ran immediately after the build and adb push. It was noisier: Android Unicode process medians were 15.976–25.247 ms, and one warm scan took 90.886 ms. Even that outlier stayed below the K7 limit. The table above uses the later controlled runs with 51 warm scans per process; the screening sweep is reported here so the outlier is not hidden.

In the final recorded runs, even the slowest mixed-Unicode scan was below 50 ms, far below the ~100 ms limit in K7. Therefore the first implementation does not need a disk index, a background index builder or cancellation machinery. `limit` is still part of the API to bound the returned list and its transient snippets. If a physical-device measurement later crosses ~100 ms, the permitted mitigation is a bounded result set and cancellation or dropping of stale work; it is still not a persistent index.

### 2. What is searched

Searched, in ordinary conversations shown to the user:

- message text;
- document names, never document bytes;
- poll questions (the question is the message text);
- event titles (the title is the message text);
- Notes, including notes hidden by the currently selected Notes filter;
- group thread answers, because they are ordinary rows in the group's message history;
- archived, left and read-only conversations, because their visible history remains on the device;
- `no_history` conversations while their messages are already in memory; the search writes nothing to disk;
- the local AI contact's visible history. Searching it does not call the AI provider.

Not searched:

- deleted messages;
- disappearing messages whose `expires_at` is in the past at the time of the search;
- system rows (`Status::System`);
- `Contact::hidden` messages from contact requests that were not accepted;
- conversations of blocked contacts;
- internal own-device contacts from device linking;
- drafts, scheduled messages and reminders that are not yet messages;
- poll options and votes, event places, reactions, contact names, group names and status texts;
- document contents or images. Nothing is decoded or opened.

An empty query, or one containing only whitespace, returns no hits rather than the whole history.

Matching is case-insensitive through Unicode lowercase conversion, as in the current clients. There is no morphology, typo tolerance, relevance ranking or stemming. Diacritics and Unicode normalization forms are significant: `é` does not match `e`, and precomposed and decomposed spellings are not folded together. Rust's standard library does not provide normalization or diacritic folding, and this feature does not justify a new dependency or a hand-written Unicode table.

### 3. One search function in the engine

The engine owns the rule above and returns the data needed for identical result rows:

```rust
pub enum HitChat {
    Contact(Ed25519Key), // NOTES_KEY means Notes.
    Group(GroupId),
}

pub struct Hit {
    pub chat: HitChat,
    /// Display-ready conversation name.
    pub chat_name: String,
    pub key: MsgKey,
    /// Row when the search ran: a positional hint, not a stable identity.
    pub row: usize,
    pub at: u64,
    pub snippet: String,
    /// Display-ready author name in a group; `None` in a one-to-one chat or Notes.
    pub author: Option<String>,
}

impl Engine {
    pub fn search_all(&self, query: &str, limit: usize) -> Vec<Hit>;
}
```

`limit == 0` or an empty query returns an empty vector. Results are newest first; equal timestamps have one deterministic order chosen by the engine, so all clients show the same list. Keys and group ids are the stable conversation identifiers because lists can move while results are shown. `row` is only a hint: the client must compare the `MsgKey` there before using it and otherwise look the key up again. This matters for old messages without an id, where key fields can collide. If the message is gone when a result is chosen, the client shows the existing “message is gone” style of error and does not substitute another message.

The snippet is built once, in the engine:

- one line, at most 80 Unicode scalar values including any truncation marker;
- around the first match when it fits, otherwise the match itself is truncated at character boundaries;
- passed through `clean`, so control characters and bidi overrides cannot affect the list; line breaks and tabs become spaces;
- the match position in the lowercased text is never used as a byte index into the original text. Lowercasing can change byte length, so implementation tests must cover at least Cyrillic, emoji, CJK, `ß` and Turkish `İ`;
- Markdown remains source text. The snippet is cleaned text, not rendered markup, and links in it are not activatable.

`search_all` performs no IO, network access, logging, persistence or mutation. It only reads the unlocked in-memory state. It does not send anything to an AI contact or provider.

The three existing per-chat searches should move to the same engine matcher in a separate commit after the global search lands. That removes three divergent filters. One deliberate semantic change is needed: the searchable document text is the document name, not the desktop label with size and transfer state. If that regression is not acceptable, the owner should say so before phase 2; the alternative is to keep the desktop filter different, which defeats part of the consolidation.

### 4. Interface without a new permanent element

Search across chats is part of ordinary messaging, so rule 18 does not require an opt-in switch. It also must not add a new permanent button or icon to the main screen.

- **Android:** add “Search all chats” to the existing ⋮ menu of the chat list. No new icon in the header.
- **Desktop:** Ctrl+F / Cmd+F keeps its current meaning inside an open chat or group. When no conversation is open it opens the all-chat search. Because the desktop normally keeps a conversation open, the existing chat/group menu also gets “Search all chats” below “Search”; this is a menu item, not a new main-screen control.
- **TUI:** the owner's sketch was Ctrl+S in the chat list, with Ctrl+S in a chat unchanged. The present TUI has no explicit list-focus state: ordinary typing always goes to the composer and Up/Down only choose a row. Implementing invisible focus would make the key ambiguous. The proposed first step is therefore an item “Search all chats” in the existing Ctrl+P menu, while Ctrl+S keeps its current per-chat meaning. If the owner instead wants the Ctrl+S/list-focus design, that needs an explicit visible focus model and should be approved as part of this ADR.

The result view is a list, newest first. Clients use an initial `limit` of 50; when that many rows are shown, the view says that only the first 50 newest hits are shown. A row shows the conversation name, time, group author where relevant and the engine-built snippet. Choosing a row opens that conversation at the message and highlights it, using the same visual treatment as following a reply or a pinned-message jump. A hit inside a group thread opens the thread at that answer. The list is a snapshot: it is not re-run when a message arrives, is edited or expires while the list is open; changing the query or opening the search again makes a fresh snapshot. Closing the result list discards the query and results; they are not remembered as a draft.

### 5. What does not leak

- The query never goes to the relay, a contact, a group, an AI provider, UnifiedPush or a notification.
- The query and result snippets are not written to the state file, settings, shell history, input history, logs or error messages.
- Search results live only in memory while their result view is open. The plaintext messages themselves are already in memory while the account is unlocked; search must not create a persistent second copy.
- Nothing is scanned for moderation or classification. This is a user-initiated lookup in that user's own visible history, within the boundary of ADR-006.
- Relay traffic and metadata do not change: searching is local and sends no frames.

### 6. Size estimate

No new dependency is expected. Rough implementation size, excluding documentation:

| part | estimate |
|---|---:|
| engine API, scan, snippets and Rust tests | 220–320 lines |
| UniFFI/FFI records and conversion for Android | 60–100 lines |
| desktop egui result view, entry points and jump | 130–200 lines |
| TUI result popup, entry point and jump | 120–200 lines |
| Android Kotlin result screen/list, entry point and jump | 180–280 lines |

The large share is interface work in three clients, not the scan itself.

## Consequences

- Search works only for history already present on the device. It cannot find messages missing because the device was offline too long, a linked device is new, or history was cleared.
- It does not search document contents, contact names or people. It is not a directory and gives no reach beyond existing conversations.
- Diacritic-insensitive and typo-tolerant search remain unavailable unless a future owner decision accepts the extra Unicode machinery or dependency.
- The performance evidence is a release-build microbenchmark on one Apple M4 host and one host-accelerated Android emulator. A physical low-end Android measurement remains useful before or during phase 2, but the measured margin is large enough to reject a persistent index for the first implementation.

## Owner decision

1. TUI uses “Search all chats” in the existing Ctrl+P menu. Ctrl+S remains the search in the open chat; no visible list-focus model is added.
2. Documents are matched only by name, both in all-chat search and in per-chat search after consolidation. Loss of desktop matches against the generated size/transfer label is accepted.
3. Matching is case-insensitive and diacritic-sensitive. No new dependency is added.
4. The rest is unchanged: initial `limit` 50 with a notice when truncated, a non-live snapshot, jump to the message with highlighting, and no persistence of the query.
