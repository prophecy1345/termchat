# ADR-081: a signed warrant canary for relay.termchat.app

Status: **accepted 2026-12-15** (owner: questions 1–3 as proposed; question 4 amended: no calendar, the reminder comes from a termchat daemon and the answer is given in the same chat, section 4). [Русская версия](081-warrant-canary.ru.md). PLAN I15.

## Context

The relay stores public keys, prekeys and a queue of ciphertext (rule 14), and it sees metadata: queue addresses, sizes, times, IP addresses unless Tor is used (`docs/threat-model.md`). An order could make the operator hand over what the relay has, or change the relay, and forbid saying so.

A warrant canary is a dated statement, renewed on a schedule, that no such order has come. The operator cannot be forced to keep renewing it truthfully, so a missed renewal says what the operator may not.

What it is not: a legal guarantee. Whether a gag order can also forbid stopping the canary depends on the country and is not settled. Rule 10: the site says this plainly.

## Decision

### 1. Text

`https://termchat.app/canary.txt`, renewed by the operator in the first week of each month:

```
relay.termchat.app warrant canary

Date: 2026-12-15
Next update: by 2027-01-07

As of the date above, the operator of relay.termchat.app has not received:
1. a warrant, subpoena or court order for data of relay.termchat.app or its users;
2. a gag order or national security letter about relay.termchat.app;
3. a request or order to change the relay's code, its builds or the apps' builds;
4. a request to hand over a signing key or a server key.

The relay runs termchat.app <version>, built from tag v<version>.
Latest release commit: <full commit hash of that tag>

If this file is older than its "Next update" date, or the signature does not
verify, assume one of the above has happened.
```

- Only the four statements. Each is something the operator knows and can keep true. No "no one has access to the server" (the hosting provider does) and no claims about other people.
- **Freshness:** the commit hash of the newest release ties the date to something that did not exist earlier, so a statement cannot be signed in advance for months. No third-party source (news headline, block hash): no network fetch, nothing to trust outside the project.
- A statement that becomes false is **removed, not changed**: the file keeps its form with the line gone. Readers compare line counts.

### 2. Signature

The file is signed with `termchat sign` (ADR-076): the clear-signed format, `termchat-sign-v1` domain, Ed25519 through vodozemac. Anyone checks it offline with `termchat verify canary.txt`, which prints the fingerprint.

The key is a **separate identity used only for the canary** ("relay operator"), on the operator's own computer (never the relay server), primary device, never linked anywhere. Its fingerprint is printed on the site, in `docs/self-host.md`, and in this ADR once created. A canary signed by another key is not a canary.

No new cryptography, no new format, no new dependency (rule 1).

### 3. Where it shows

- `site/public/canary.txt`, served as is.
- One line on the privacy page and in the FAQ: what the canary is, how to verify it, the fingerprint, and the limit (section "Context").
- **The apps do not fetch it** in this ADR: a client fetching from the site is a new network call to a party other than the relay. Revisit if the owner wants the date shown in the apps (question 3).

### 4. Renewal: a question in a chat

Only what the project already has: the canary identity runs `termchat daemon --allow-sign` on the operator's computer (macOS or Linux; Windows through WSL 2, since the daemon needs a Unix socket, ADR-029), and the system's scheduler (launchd, or a systemd user timer) starts `scripts/canary.sh` once a day.

- The script stops if this month's canary is signed or the operator said no this month.
- Otherwise it reads the relay's version from the relay (`x-termchat-version`, ADR-010), takes that tag's commit from a clone of the repository, builds the text and sends it to the operator with `termchat ask` (ADR-032). The apps show `yes`/`no` as two buttons.
- **Yes** from the operator's verified primary device: `termchat sign`, `site/public/canary.txt`, commit, push; GitHub Pages publishes it. **No:** nothing until next month; the canary goes stale on the 7th. **No answer in 23 hours:** asked again the next day.

The decision stays a person's act each month: the script only asks. An automated yes would keep the canary alive after the operator is gone or gagged, which defeats it. `--allow-sign` lets processes of that user sign; the password file next to the daemon already allows that, which is why this identity signs nothing else. Setup and use: [docs/canary.md](../canary.md).

## Threat model

- **Protects** readers against silent compliance only as long as the operator stops renewing when one of the four things happens.
- **Does not protect** against: a gag order that also compels renewal (legal question, unsettled); the operator lying; a hosting provider acting without the operator's knowledge; theft of the canary key (it lives on one computer of the operator).
- **Says nothing about** metadata the relay sees by design; that stays in `docs/threat-model.md`.

## After approval

1. `scripts/canary.sh`, `docs/canary.md`; the operator creates the canary identity and signs the first canary.
2. Privacy page and FAQ line (EN/RU), fingerprint in `docs/self-host.md`.
3. Blog post (draft `site/src/posts/warrant-canary.md`, `draft: true` until the first signed file is live).
