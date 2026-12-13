---
title: "Remind me, with no server in on it: termchat.app 0.40"
description: "termchat.app 0.40 brings a message back when you ask, from 10 minutes to a day later. The reminder stays on your device and keeps no copy of the text. Documents also arrive much faster."
date: 2026-11-28
lang: en
---

A message comes in at the wrong moment: a question you can answer only tomorrow, a plan to read before Friday. termchat.app 0.40 lets you ask for it again later, without starring it and forgetting the star.

## Remind me

Pick a message and choose **Remind me**: in 10 minutes, 1, 3 or 8 hours, or a day. When the time comes, the app points it out, even in a muted chat, and the message waits over the input as **Reminder** until you dismiss it.

- **Desktop:** right-click the message → **Remind me**.
- **Android:** long-press the message → **Remind me**.
- **Terminal:** pick the message (**Shift+Up**), press **m** and a number.

## Nothing leaves your device

- **Nobody is told.** Nothing is sent: not to the contact, not to the relay. The relay cannot tell that you set a reminder.
- **No copy of the text.** The reminder points at the message. If its author deletes it, or you clear the history, the reminder goes with it.
- **Disappearing messages take none.** A reminder would keep the message in mind longer than its timer allows, so the app does not offer one.
- **A notification says only "Reminder".** No name, no text, like "New message" today.

On Android the app is woken for each reminder, even when it is locked. Locked, it cannot know which chat it is for, so it says only "Reminder" and shows the message at the next unlock. To wake for them, the locked app keeps the times of waiting reminders in its plain settings; which chat and what are never there. Android may deliver the alarm up to about ten minutes late, and longer when the phone is in deep sleep.

## Documents arrive much faster

Some of you saw a document leave the sender in seconds and then take much longer to arrive, even with both phones on one Wi-Fi network. One network does not help: every byte goes through the relay. The slow side was the receiver. After every 64 KiB part it saved its whole state, every encrypted session and the whole history, before it told the relay the part had arrived. With a long history, on a phone above all, that save took longer than the time between parts.

Now the receiver saves once a second and only then tells the relay. If the app stops in between, the relay delivers the last second of parts again, and nothing is lost. Anything the app sends back is still saved first. The decision and its reasoning are in [ADR-047](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/047-faster-documents.md).

## Also in 0.40

- Turning on "no history" in a chat drops messages waiting to go later; before, they were saved.
- Messages waiting to go later are no longer lost if the app stops while several are due.
- `termchat recv --save-dir` that could not write a document offers it again next time.
- Long group histories cost less on every tick and every screen.

The guide is in [Messages](/docs/messages/). Update from the [download page](/#install), with Homebrew, or from the notice in the app.
