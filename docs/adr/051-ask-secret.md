# ADR-051: `termchat ask-secret`, a secret from a person straight into a script

Status: **accepted** (owner, 2026-11-29). Русская версия: [051-ask-secret.ru.md](051-ask-secret.ru.md). Builds on [ADR-032](032-ask.md) (`ask`) and [ADR-029](029-daemon.md) (daemon). PLAN, D2 item 6.

## Context

A script or CI job sometimes needs a secret that should not live on the machine: a staging database password, a one-time token, a key a colleague holds. Today people paste such things into chat apps, where they stay in history on both sides, in backups and in notifications.

`termchat ask` already asks a verified contact a question and takes an answer bound to a one-time code. `ask-secret` does the same, but the answer carries a value, which goes to the script's stdout and is kept nowhere it does not have to be.

## Decision

### 1. Command

```sh
DB_PASSWORD=$(termchat ask-secret alice "staging DB password for the 02:00 migration" --timeout 10m)
```

- Through the running daemon, as `ask`; Linux and macOS. Same contact rules: accepted, fingerprint-verified, the primary device pinned (ADR-032).
- On a valid answer the value goes to **stdout, exactly as sent, with no newline added**, and the exit status is `0`. Every other outcome has the exit status of `ask` (`1` declined, `4` no answer, `5` and `6` errors) and an empty stdout. stderr never carries the question, the code or the value.
- Only contacts. Not Notes (ADR-046): a note lands on every device of the owner and stays in their history. Not through `termchat mcp` (see Rejected).

### 2. The question and the answer

The question is an ordinary end-to-end encrypted message, made by the engine as for `ask` (amendment 1), ending with:

```
To answer, send: secret 4f0c19a2be7d3e81 YOUR-VALUE
To decline, send: no 4f0c19a2be7d3e81
```

- The question itself disappears after the timeout on both sides (`expires_in` of the message).
- The answer is `secret CODE VALUE`: the word, one space, the current code, one space, then the value, 1 to 1024 bytes, any characters but a newline. Matching is as strict as `ask`: an original direct text from the pinned primary device, over its queue, with the current code. Edits, copies, linked devices, groups and old codes never count.

### 3. Where the value does not stay

- **The daemon** wipes the answer from the chat history as soon as it has matched it, and saves the state again before handing the value to the command. The value lives in memory only while it is passed on, in a buffer that is zeroed afterwards. In the history stays a line "secret received", without the value.
- **The apps** (Android, desktop, terminal) show, under such a question, a **Send secret** action next to No: a masked field, and the answer goes as a disappearing message (60 seconds) that the app also deletes from its own history once the relay has taken it. Typing `secret CODE VALUE` by hand works too, but then the value stays in the sender's history as long as their chat keeps messages; the question text says so.
- **The relay** sees an ordinary message: ciphertext, time, size bucket.

### 4. Limits

One `ask` or `ask-secret` waits at a time per contact (ADR-032). The value is at most 1024 bytes. Nothing else changes in the rate limits.

## Threat model

- **Who can answer**: whoever can send from the contact's verified primary device, as for `ask`. A stolen unlocked phone can feed a script a value of the thief's choice. A script must treat the value as untrusted input: never evaluate it, quote it.
- **Where the value can still leak**, and the guide says so: the script itself (an `echo`, `set -x`, a CI log; GitHub Actions should mask it with `::add-mask::`), the process list if it is passed as an argument, the sender's history if they typed it by hand, and the state file on disk between the save that received it and the save that wiped it (the file is encrypted at rest, and the old copy is overwritten, not shredded by the filesystem).
- **Notifications**: the answer is a message to the daemon's identity, which has no notifications. On the sender's phone their own sent message makes no notification.
- **Not a vault**: termchat does not store or rotate secrets. It carries one value once, from a person to a script.

## Rejected

- **A tool for coding agents** (`termchat mcp`): the value would enter the agent's context and the model provider's logs. ADR-049's "reads nothing" stays.
- **A new message type**: ordinary text lets old apps answer by typing, as for `ask`. The **Send secret** action only fills in that text.
- **Values over 1024 bytes or files**: certificates and key files go as documents, which have their own lifetime rules.

## Acceptance

- Against a local relay: a value with spaces and non-ASCII reaches stdout byte for byte; `no`, timeout, wrong code, another contact, a linked device, an edit and a copy never give `0`; after a match the daemon's history holds no value and the saved state file does not contain it; stderr never does.
- Android, desktop, terminal: **Send secret** sends a disappearing answer and deletes it from the sender's history after the relay took it.
- Guide: a section with the CI masking advice and the warnings above.

## Implementation notes (2026-11-29)

- **The engine does the forgetting**, for any message of the form `secret CODE VALUE`, typed or not: it goes to the contact's primary device only, never as a copy to our own devices, and once the relay has it our side keeps the line "secret sent" instead. A masked field adds nothing to that on the desktop and in the terminal, where the code can be selected and the line typed.
- **Send secret** with a masked field is on Android only, where typing the code is the hard part; the answer goes with a 60-second timer.
- The question's hint line says "termchat.app 0.44 or later keeps no copy of the value once sent": older apps do keep it.
