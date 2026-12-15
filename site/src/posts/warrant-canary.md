---
title: "A canary for the relay, signed with termchat sign"
description: "Once a month the operator of relay.termchat.app signs a short statement: no warrant, no gag order, no request to change the code or hand over keys. If it stops, that is the message."
date: 2026-12-15T11:48:00Z
lang: en
---

Messages in termchat.app are end-to-end encrypted, so the relay cannot read them. It still sees things: which queue gets how much ciphertext and when, and an IP address unless you use Tor. That is all in the [threat model](/threat-model/). The question people ask next is a fair one: what if someone with a court order shows up at the operator's door and says "hand it over, and don't tell anyone"?

## A statement that has to keep coming

A warrant canary is the old librarians' trick. You cannot be made to lie, so once a month you say that nothing has happened. On the day something does, you stop saying it.

From today [termchat.app/canary.txt](/canary.txt) says four things about relay.termchat.app: the operator has had no warrant or court order for its data, no gag order, no request to change the relay or the apps, and no request to hand over a key. It also names the version the relay runs and that release's commit hash. The hash did not exist before the release, so nobody can sign a year of canaries in advance and go quiet.

The file says when the next one is due. If that date passes, or the signature fails, read it as if one of the four lines came true.

## Signed with the messenger itself

We did not add a new tool for this. Since 0.78 termchat.app signs text with an identity key: `termchat sign`. The canary is signed by a separate identity that does nothing else, and its fingerprint is on the [privacy page](/privacy/). Checking takes one command and no network:

```
curl -sO https://termchat.app/canary.txt
termchat verify canary.txt
```

`verify` prints the fingerprint. Compare it with the one on the site and in `docs/self-host.md`.

## A reminder that arrives in a chat

We did not want a calendar app, a cron mail or a separate signing tool either. The canary has its own termchat identity on the operator's Mac, running as a daemon. Once a day a small script checks whether this month's canary is signed. If not, the canary identity sends the operator the full text in an ordinary chat, with `termchat ask`, and the app shows two buttons under it: yes and no.

Yes means all four lines are still true: the script signs the text, commits it and pushes, and the site picks it up a few minutes later. No means nothing is signed this month, and nothing more is asked until the next one. On the 7th the canary goes stale, and that is the message. The person still decides every month; the script only asks. A script that answered by itself would keep the canary alive after the person behind it can no longer speak.

The whole setup is written up in [docs/canary.md](https://github.com/prophecy1345/termchat.app/blob/main/docs/canary.md), so anyone running a relay can do the same.

## What it does not do

A canary works only while the operator is willing to stop it. Whether a gag order can also forbid stopping is a legal question that courts have not settled, and it differs by country. It cannot catch a hosting provider acting behind the operator's back, and it says nothing new about metadata: the relay sees what it saw yesterday.

What it does give you is a date that has to keep moving.

The decision is written up in [ADR-081](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/081-warrant-canary.md).
