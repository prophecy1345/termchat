---
title: "Send once: a password that does not stay in the chat"
description: "termchat.app 0.81 passes a password or a door code that your contact opens one time. Your side keeps only the line \"Secret sent\"."
date: 2026-12-14T10:14:00Z
lang: en
---

Somebody asks for the Wi-Fi password, you paste it into the chat, and there it lives: in your history and theirs, on every device either of you linked, in backups and in search. A disappearing message helps a little, but the text still shows at once and can be copied, forwarded and quoted until the timer runs out.

0.81 adds **Send once**.

## Sending

In a contact's chat:

- **Android:** chat menu → **Send once**.
- **Desktop:** right-click **Send** → **Send once**.
- **Terminal:** type `/once` in the message box.

The field is masked, and a secret is up to 1024 bytes. As soon as the relay has it, your chat keeps only the line **Secret sent**. Your other devices get nothing for it, not even that line.

## Opening

Your contact sees **Secret** with a **Show** button; in the terminal they pick the line with Shift+Up and press Enter. The secret opens in its own window. When the window closes, or the app leaves the screen, the line becomes **Secret opened**, and it cannot be opened again.

On Android, **Copy** marks the clipboard as sensitive, so keyboards and clipboard previews keep it out of sight, and clears it after 30 seconds. On the desktop the text can be selected.

A secret nobody opens goes after 7 days, or sooner with the chat's disappearing timer.

## What it never does

A secret cannot be answered, edited, forwarded, pinned or reacted to. Search does not find it, and it is not in exports or backups. It goes only to a contact, never to a group or to Notes.

It only goes to an app that knows what it is. If their app is older than 0.81, nothing falls back to plain text: you see "Their app is too old for secrets. Ask them to update." and nothing is sent.

## What it is not

Show once is a courtesy, not a lock. Whoever opens it can read it aloud, photograph the screen or run a modified app that keeps it. Android blocks screenshots in release builds; the desktop and the terminal cannot. Until it is opened, the secret sits in the contact's state file, encrypted with their password, like every message. Each of their devices can open its own copy once.

To the relay it is an ordinary message: ciphertext, a time and a size bucket.

The design is in [ADR-077](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/077-show-once.md), the steps in [Messages](/docs/messages/#send-once).

## Also in 0.81

- Pasting code into the terminal's message box keeps its tabs.
- On Android the slow-mode line also shows above the answer box in a thread.
