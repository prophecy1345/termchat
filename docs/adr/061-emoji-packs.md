# ADR-061: emoji and packs

Status: **accepted** (owner, 2026-12-05). Date: 2026-12-05. Русская версия: [061-emoji-packs.ru.md](061-emoji-packs.ru.md). Builds on [ADR-017](017-documents.md), [ADR-025](025-replies-edits-reactions.md), [ADR-043](043-large-documents.md), [ADR-044](044-viewing-images.md) and [ADR-048](048-markdown.md). Encryption, the relay and the wire protocol do not change.

## Context

termchat.app has seven fixed reactions, drawn as its own pixel sprites (ADR-025), but no emoji in messages. System emoji are not an answer: they depend on the device's font, look different on every platform, are missing or monochrome in many terminals, and their widths are hard to keep stable in a terminal interface. PNG or other image emoji would add image decoders to every message, the attack surface ADR-044 accepts only for an explicit tap on a document.

The planned answer is a small pixel sprite in the same style as the reactions. It is text in the message source, not an image and not a new wire kind. People also need their own sets: a pack must be easy to write in a text editor, easy to check, and possible to hand to a friend as an ordinary end-to-end encrypted document. There must be no catalogue, no download by link and no automatic installation.

## Risks

| # | Risk | Severity | Mitigation |
|---|---|---|---|
| 1 | **Hostile pack file:** parser denial of service, huge allocation, broken state | Medium | One strict line parser in the engine, without IO or recursion, with byte and shape limits, negative tests and fuzzing |
| 2 | **Hostile message text:** thousands of sprite references make rendering expensive | Medium | The text is already capped at 16,000 bytes; at most 64 sprites are drawn in a message and at most 8 in one source line |
| 3 | **UI spoofing:** a custom sprite imitates a warning, a system event or another interface element | Medium | Sprites are small, inline in message text only, never used for system events; adding a pack is an explicit act toward a pack received from a contact |
| 4 | **Copyright:** copied proprietary emoji are redistributed | Not a software exploit | The built-in sprites are drawn for termchat.app. The documentation tells pack authors to draw their own or have permission; the client cannot enforce a licence |
| 5 | **Ambiguous pack names:** two different packs use the same name | Medium for correctness | References resolve deterministically; the interface shows author, version and a short hash. The remaining ambiguity is stated honestly in section 7 |
| 6 | **Author line misuse:** someone treats it as identity or personal data | Low | It is unverified attribution text, normally a pseudonym or project name. It is not an account and proves nothing |
| 7 | **State growth:** many packs make the encrypted state file large and every save slow | Medium | At most 16 installed packs and 256 KiB of canonical pack data in all |
| 8 | **Metadata:** the relay learns that a document moved | Same as documents today | A pack is an ordinary small document inside Olm or Megolm; the relay sees only ciphertext, timing and padded size |
| 9 | **Old clients** | Low | They see `:name:` as ordinary text and a pack as an ordinary document. Nothing becomes malformed |

Validation is format validation, not moderation. Neither the client nor the relay scans the meaning of a sprite, filters it or reports it anywhere (rule 15, ADR-006).

## Decision

### 1. A sprite is text, never an image file

An emoji sprite is a rectangular grid of at most 16×16 cells. Each row is a text string over this alphabet:

- `.` — transparent;
- `1` — theme colour slot 9, `text`;
- `2` — theme colour slot 0, `accent`;
- `3` — theme colour slot 13, `yellow`;
- `4` — theme colour slot 14, `red`.

The four roles are fixed so a pack means the same thing in every theme: `1` is the high-contrast neutral colour for outlines and details, `2` is the theme's main colour, `3` is the warm colour and `4` is the hot signal colour. Authors may use them for any pixels they like; the numbers are palette indexes, not semantics.

The desktop and Android applications paint the grid themselves, nearest neighbour, with the colours of the active theme from `crates/engine/src/themes.rs`. There is no PNG, no image decoder, no system emoji font and no smoothing. Transparent cells show the message background.

The terminal client shows the exact source reference (`:name:` or `:pack/name:`) as text. Inline multi-row pixel graphics would break the terminal's row model and message widths, and a fixed fallback glyph cannot represent arbitrary user packs. This also answers the monochrome-terminal case: nothing is lost because the terminal rendering is already the unambiguous text reference.

Sprites are not animated.

### 2. The built-in pack

The engine carries a built-in pack of 50 original sprites, shared by the desktop, Android and terminal clients. The sprites themselves are written in phase 2, in the grid format of section 1. They are drawn for termchat.app and are not copied from Twemoji, Noto, EmojiOne, system fonts or another proprietary set.

The initial names are:

```text
smile grin laugh wink neutral surprised confused thinking sad cry
angry sleepy sick cool heart broken_heart thumbs_up thumbs_down wave clap
check cross question idea star fire sun moon cloud rain snow flower tree
coffee cake pizza apple cat dog bird fish robot ghost gift party music
book lock key rocket
```

The built-in pack has no author line, version or file form and cannot be deleted. A later release can add sprites to it; recipients on older versions simply see the text reference.

### 3. References inside messages

The wire stays plain text inside the existing `Body::Message`/`Body::Text`. A reference is ASCII and has one of two forms:

```text
:name:        built-in sprite `name`
:pack/name:   sprite `name` from installed pack `pack`
```

`name` and `pack` are each 1 to 32 characters of `[a-z0-9_]`. Anything else, anything incomplete and anything split by a line break or Markdown marker is ordinary text. Scanning is left to right and takes the first complete non-overlapping reference. There is no extra word-boundary rule; the exact ASCII pattern is enough and keeps the parser small.

Only the engine resolves these references. Clients paint what the engine returns and never run their own regular expressions or parser.

Resolution rules:

1. `:name:` resolves only against the built-in pack.
2. `:pack/name:` resolves against installed packs whose pack name is exactly `pack` and that contain sprite `name`.
3. If several installed packs match, the one with the lexicographically smallest full pack hash wins. This is deterministic on devices holding the same packs. Section 7 is honest about the remaining ambiguity.
4. An unknown or uninstalled reference remains the exact source text. Nothing is downloaded, requested or guessed automatically.

Interaction with ADR-048:

- References are recognised in ordinary inline text, including inside bold, italic and strikethrough spans and inside quote and list blocks. Emphasis never changes the sprite itself.
- They are not recognised in inline code, fenced code blocks, link labels or link addresses.
- A colon escaped under the Markdown rules (`\:`) can neither open nor close a reference. `\:smile:` is shown as the literal text `:smile:`.
- Markdown formatting, copying and forwarding continue to use the source text. The source remains the truth.

ADR-048 needs a small amendment when this is implemented: not a new Markdown element, but a pointer saying that the engine's display parser also resolves ADR-061 references outside code and link syntax. Without that pointer a reader of ADR-048 could reasonably assume that colons are always literal.

### 4. How many can be drawn

Across built-in and custom sprites together, the engine resolves at most:

- **64 sprite references in one message**;
- **8 sprite references in one source line**.

The count is left to right and includes only references that resolve to an installed or built-in sprite. References past the limit remain visible as their source text; they are not hidden. These are rendering limits, not changes to what may be sent.

### 5. Pack file format

A pack is a UTF-8 text file, without a byte-order mark. Bytes that are not valid UTF-8 are rejected. LF and CRLF line endings are accepted; the canonical form always uses LF. The conventional file name is `<pack>.emoji.txt`; the suffix is only a user-interface hint and is not part of validation.

Example:

```text
termchat-emoji-pack 1
name: garden
author: lin
version: 1

[berry]
..2..
.222.
23332
.222.
..2..
```

The header is exactly four lines, in this order:

```text
termchat-emoji-pack 1
name: NAME
author: AUTHOR
version: VERSION
```

Then sprite sections follow. A section is `[sprite_name]`, then its rows. One blank line separates the header from the first section and every section from the next. There are no comments, extra fields, blank rows inside a sprite or trailing blank lines. A final newline is required in the input and always present in canonical output; it terminates the last row and is not a blank line. This also keeps canonical output within the file-size limit.

Limits and shape rules:

| Item | Limit |
|---|---|
| Whole file | 65,536 bytes |
| Sprites in a pack | 1 to 100 |
| Pack and sprite names | 1 to 32 characters, only `a-z`, `0-9` and `_` |
| Author | 1 to 120 UTF-8 bytes, no control or bidi-control characters (`proto::is_unsafe_char`), no leading or trailing whitespace |
| Version | decimal integer 1 to 999999, no leading zeros |
| Grid | 1 to 16 rows, 1 to 16 columns, rectangular |
| Grid characters | only `.`, `1`, `2`, `3`, `4` |
| Lit pixels | at least one non-`.` cell in every sprite |
| Duplicate sprite names | rejected |

The header's colon is followed by exactly one space. Leading or trailing whitespace in a value is rejected; spaces inside the author text are allowed. Input may list sprites in any order.

The author line is attribution text chosen by the pack author: normally a pseudonym, project name or short note. It is **not** a verified identity, account, real-name field or proof of authorship, and applications must not present it as one (rule 14). The format cannot technically prevent a person from typing personal data into a free string; termchat.app neither asks for nor requires that.

The canonical file is rebuilt from the checked in-memory pack:

- the exact header form above;
- LF line endings;
- sprite sections sorted lexicographically by sprite name;
- one blank line after the header and one between sections;
- one final newline;
- no original ordering or formatting details.

The parsed `Pack` stores sprites in this canonical order. Canonical output is stable: `check_pack(canonical(pack))` returns the same `Pack`. The pack hash is SHA-512 over these canonical bytes. SHA-512 is already used in `termchat-core` for fingerprints; implementation exposes a small digest helper there rather than adding a dependency. The hash is for deduplication, local identity and deterministic tie-breaking, not a new cryptographic protocol.

### 6. One checker, everywhere

The engine gets one pure function, without IO:

```rust
pub fn check_pack(bytes: &[u8]) -> Result<Pack, PackError>
```

`PackError` is a `thiserror` type. It reports the first error with its line number and bounded numbers (for example the row width or the limit exceeded), without echoing untrusted file contents into logs or terminal control sequences.

The parser is linear in the input size, has no recursion and allocates only inside the limits of section 5. The same check runs:

- when a pack is added from a file;
- when a received document is added with **Add pack**;
- before an installed pack is forwarded or saved;
- when the encrypted state file is loaded. Data on disk is not trusted merely because it was checked when written.

A stored pack that fails validation is kept as it is, not drawn and not forwarded or saved; a local notice names it and offers **Delete**. It still counts toward the limits of section 7. It is never removed without the person's action, so a later, stricter version of the checker cannot silently delete packs. The encrypted state file is authenticated, so this case means a software bug or corruption rather than ordinary peer input.

`termchat pack check <file>` reads the file and runs the same function. It prints whether the file passes, the first reason it does not, and for a valid file the pack name, version, sprite count, canonical size and short hash. It writes nothing to disk.

### 7. Storage, duplicates and deletion

Installed packs live in the encrypted application data (`crates/engine/src/data.rs`) as parsed sprites, not as the original file bytes. The field uses `#[serde(default)]`, so state files written before this feature open unchanged.

At most **16 packs** and at most **256 KiB** of canonical pack data are installed at once. The built-in pack does not count. These limits protect the state file, which is still rewritten as one encrypted JSON document.

The full SHA-512 hash of the canonical bytes is the local identity of a pack:

- adding the same hash again changes nothing;
- the same pack name with a different hash is installed beside the existing one, never over it;
- when two packs share a name, the interface shows author, version and the first eight hexadecimal digits of the hash;
- when references are ambiguous, section 3's deterministic hash order is used.

This still has an honest limit: a text reference does not carry the hash. If two same-name packs both define the same sprite, only one can win on a device, and two devices with different installed sets can resolve it differently. Pack authors should choose uncommon names. The composer marks shadowed duplicates instead of pretending that the reference is exact.

References are resolved when a message is displayed, so installing a pack later also resolves older messages that already contain its references. Deleting a pack removes only that local installation. Messages are not edited or removed; their references show as `:pack/name:` text from then on.

Packs are part of the encrypted application data, so an encrypted backup written under ADR-003 carries them and a restored replacement device receives them with the rest of that backup. They are not secrets, but they remain inside the same encrypted state as the rest of the application data.

### 8. Sending, receiving, forwarding and saving

A pack travels as an ordinary document under ADR-017. Its canonical size is below 1 MiB, so neither the large-document negotiation of ADR-043 nor any relay change is needed. It can be sent in a direct chat or a private group like any other small document.

The document's bytes stay opaque until the person acts. Because the application must not inspect every document's contents, the **Add pack** action is offered only for a whole held document whose file name ends in `.emoji.txt`. The suffix is only a hint; pressing the action is what runs `check_pack`. A document without the hint can still be saved and then added from the pack settings. In settings, **Add pack** chooses a file from disk; the caller reads it and the engine checks the bytes.

Nothing is installed automatically. If validation fails, nothing is stored and the reason is shown locally. If validation passes, the parsed canonical pack is stored under section 7. The received document itself remains an ordinary document until it is saved, discarded or expires.

**Forward** and **Save** for an installed pack first validate the stored pack again and then use the canonical bytes rebuilt by the engine. They never reuse the original file bytes, so forwarding cannot propagate a malformed or non-canonical file even if local data was corrupted. The produced file is named `<pack>.emoji.txt`; the name is a hint, not the pack's identity, so two same-named packs can produce the same file name.

The buttons are **Add pack**, **Forward**, **Save**, **Delete** and **Ask for pack**, without ellipses (rule 16).

### 9. Ask for pack

When a syntactically valid `:pack/name:` reference does not resolve, the message menu can offer **Ask for pack**. The action sends the author of that message an ordinary text message:

```text
Please send the emoji pack "pack" for :pack/name:.
```

No new `Body` variant is needed. The request is meant for a human, not for automation; it can be spoofed as easily as any other text, and the recipient decides whether to forward the pack. This is a feature, not a flaw: nothing happens without the recipient's explicit action.

In a direct chat the request goes in that chat. In a group it can go only when the author is also an accepted contact; otherwise the action is unavailable and says why. Private-group membership alone does not create a direct-contact path.

Because ordinary text is enough, `UNDERSTANDS` stays at 10 and there is no `EMOJI_LEVEL`.

### 10. Applications

The composer on the desktop, Android and terminal clients offers the built-in sprites and the sprites of installed packs. Choosing one inserts the source reference; it never inserts a system emoji character.

On the desktop and Android, messages render resolved sprites inline in theme colours. The terminal renders references as text, including in the composer preview. Everywhere, unknown references are text and can still be copied exactly.

Pack settings list the installed packs with name, author text, version, sprite count and short hash, and the actions of section 8. Duplicate names are shown next to each other rather than merged.

## Consequences and honest limits

- The relay sees nothing new. Emoji references are ordinary text inside Olm or Megolm. A transferred pack is an ordinary small document: the relay still sees ciphertext, timing, queue and padded-size metadata.
- Old clients see references as text. This is readable but less expressive; there is no fallback image and no attempt to hide the difference.
- The text references are longer than system emoji. An emoji-heavy message can reach the 16,000-byte text limit sooner.
- The renderer still trusts pixel shapes chosen by contacts after the user explicitly added their pack. A pack can be ugly, misleading or offensive; validation bounds only its format, never its meaning. There is no reporting or filtering because this is not moderation (rule 15).
- Duplicate-name resolution is deterministic but not a global namespace. The hash is not put into message references because that would make them long, expose local pack identity in every message copy and complicate the format for a rare collision.
- The terminal does not show the pictures. This is a deliberate loss compared with the desktop and Android, accepted to keep terminal layout and widths exact.
- Packs in a backup are protected by the backup password. A saved `.emoji.txt` file outside the application is ordinary unencrypted text, as with every exported document.
- A linked-device feature that copies packs automatically would need a separate design. This ADR does not add a wire kind or automatic installation for that; the encrypted backup is the transfer path approved here. On additional linked devices, a pack can meanwhile be copied manually with **Save** on one device and **Add pack** on the other.

## Rejected

- **PNG, JPEG, WebP, SVG or other image files as emoji.** They add decoders and attack surface to every message; ADR-044 allows image decoding only after an explicit tap on a document.
- **A catalogue or directory of packs.** It creates reach and discovery outside contacts (rule 15) and a server that learns what people seek.
- **Downloading packs by URL.** It bypasses the contact model, reveals network activity outside the relay path and contradicts rule 9.
- **Automatic installation of a received pack.** A contact must not be able to change what another device renders without an explicit local action.
- **System-font Unicode emoji as the icons.** They look different by platform, are often absent or monochrome in terminals and are outside termchat.app's own visual style.
- **Nearest-glyph terminal fallbacks.** A fixed glyph cannot represent arbitrary custom sprites and would sometimes show the wrong meaning; the exact reference is honest and unambiguous.
- **Animated sprites.** More renderer state and visual noise for little gain.
- **Arbitrary RGB colours in packs.** They fight the user's theme and can reduce contrast; four fixed theme roles keep every pack consistent.
- **Embedding the full pack hash in every reference.** It removes the duplicate ambiguity but makes ordinary text noisy and leaks a pack identifier into copied text. Section 7 states the chosen limit honestly.
- **A new `Body` variant for “ask for pack”.** It would force `UNDERSTANDS = 11` and automated handling for something a human can answer with an ordinary forwarded document.
- **Scanning or moderating sprite content.** Not possible end-to-end without inspecting user content, and forbidden by rule 15 and ADR-006.

## Dependencies

None new. SHA-512 is already in `termchat-core`; no image crate or parser dependency is added.
