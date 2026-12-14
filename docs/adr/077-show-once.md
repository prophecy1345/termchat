# ADR-077: Show once, a secret a person opens one time

Status: **accepted** (owner, 2026-12-15). Русская версия: [077-show-once.ru.md](077-show-once.ru.md). PLAN, item I14. Builds on [ADR-025](025-replies-edits-reactions.md) (messages), [ADR-030](030-keys-by-someones-word.md) (copies to own devices) and [ADR-051](051-ask-secret.md) (`ask-secret`, a secret for a script).

## Context

People pass a Wi-Fi password, a door code or a one-time login in chat. There it stays: in both histories, on every linked device, in backups, in search and in exports. A disappearing message (`expires_in`) helps, but it shows the text right away, the text sits in history until the timer runs out, and it is just as easy to copy, forward and quote.

`ask-secret` (ADR-051) carries a secret from a person to a script. Nothing yet carries one from a person to a person.

## Decision

### 1. What the user sees

- **Sending.** In a direct chat, next to Send: **Send once** (Android and desktop: a long-press menu entry and a button in the format bar; terminal: `/once TEXT`). The field is masked as it is typed. The sender's history keeps the line "Secret sent", without the text.
- **Receiving.** The chat shows a line "Secret · tap to show" (terminal: `Enter` on the line). The notification says only "New message", as for every message when previews are off.
- **Opening.** The text opens in its own window with **Copy** and **Close**. On Close, or when the window leaves the screen (app goes to background, lock, idle lock), the text is wiped and the line becomes "Secret opened". It cannot be opened again.
- **Copy** puts the text on the clipboard marked sensitive (Android `EXTRA_IS_SENSITIVE`, as for keys now) and clears it after 30 seconds if it still holds the same text (desktop too). The terminal has no Copy: the text is on screen and can be selected.
- **Unopened** secrets go from the receiver's chat after 7 days, row and all; a shorter chat timer of the sender wins. The sender cannot tell opened from unopened, so its line stays "Secret sent".

### 2. Wire

A new `Body::Once { id: u64, sent_at: u64, text: String }`, inside Olm, as `Message`. `ONCE_LEVEL = 21` in `UNDERSTANDS`. Text up to 1024 bytes (as ADR-051); longer secrets go as a document.

- **Only direct chats with a contact.** Not groups (a group cannot tell who opened it), not Notes (ADR-046, a note is our own history).
- **Old apps never get one.** If the contact's known level is below 21, the app refuses to send: "Their app is too old for secrets. Ask them to update." Nothing falls back to plain text.
- **No actions on it**: no edit, reply, quote, forward, react, pin or search. Read receipts (ADR-041) work as for any message, if both turned them on; there is no separate "opened" receipt.

### 3. Where the text does not stay

- **The sender** keeps no text: not in the history, not in the copies to its own devices (ADR-030). Its other devices get nothing for it.
- **The receiver** keeps the text only until it is opened or expires (see Q1). It is left out of search, export, the chat's text copy, Save block and backups. The engine holds it in `Zeroizing` and wipes it on open.
- **The relay** sees an ordinary message: ciphertext, time, size bucket. It cannot tell a secret from a message.

### 4. Linked devices of the receiver

Each of the receiver's devices gets its own copy, as for any message (Olm is per device). See Q2.

## Threat model

- **Show once is a courtesy, not DRM.** The person who opens it can read it aloud, photograph the screen, or run a modified app that keeps it. Android blocks screenshots in release builds already (ADR-011); the desktop and the terminal cannot.
- **A stolen unlocked device** with an unopened secret opens it. The state file is encrypted with the account password; see Q1.
- **The sender's typing** passes through the keyboard: an Android keyboard with learning is already turned off in the app's fields (`NoLearning`).
- **Metadata** is that of any message. The 1024-byte cap keeps a secret in the buckets an ordinary message of the same length uses, so the size does not tell a secret apart.
- The guide says all of this, and that a secret someone must keep belongs in a password manager.

## Questions for the owner

Answered 2026-12-15: Q1 A (encrypted state until opened), Q2 A (each device once), Q3 "Send once" / "Secret".


- **Q1. Until it is opened, may the unopened text be in the state file?**
  - **A (recommended):** yes, in the encrypted state, as any message is, until it is opened or expires; after opening the state is saved again without it. A secret survives an app restart, which on Android happens often in the background.
  - **B:** memory only, as in PLAN I14 ("на диск не пишется"). If the app restarts before it is opened, the receiver sees "Secret lost: the app restarted before it was opened", and the sender must send it again. On Android that will happen to many secrets that arrive while the phone sleeps.
- **Q2. Opening on one of the receiver's devices:**
  - **A (recommended):** each device opens its own copy once. Simple, and the guide says so.
  - **B:** opening on one device tells the receiver's other devices to wipe theirs (a new message to one's own devices). More code; a device that is offline still shows it until it next connects.
- **Q3. The name in the apps:** "Send once" / "Secret" (recommended), or "View once".

## Rejected

- **A flag on `Message`**: old apps would show the text as an ordinary message and keep it. A new body is skipped by old apps, and the sender does not send it to them anyway.
- **Groups**: every member would get it, and "once" would mean once each.
- **A timer after opening** (shown for 10 seconds): a person reading a long code needs time; closing is in their hands.

## Acceptance

- Engine tests: the sender's state and its own-device copies never hold the text; the receiver's state holds it until opening (per Q1) and not after; search, export, backup and Save block never return it; a contact below level 21 gets a refusal, not a message; expiry after 7 days on both sides.
- Proto: `Once` round-trips, and a text over 1024 bytes is refused on decode; fuzz corpus gets one sample.
- Android, desktop, terminal: send, show once, the line after Close, Copy clears the clipboard after 30 seconds (Android, desktop).
- Guide (en, ru) and the threat model: section 1 and the threat model above.

## Implementation notes (2026-12-15)

- **Send once** sits in the chat menu on Android, in the right-click menu of **Send** on the desktop, and is `/once` in the terminal, which opens a masked field.
- **The desktop has no Copy**: egui cannot read the clipboard, so it could not clear it only when it still holds the secret. The text is selectable instead. Android has Copy as decided.
- **The terminal** shows the line "Secret · pick it, Enter to open once" until it is opened; the secret's text passes through `clean_text` before it reaches the screen.
