---
title: "Do not disturb, without telling the relay: statuses in termchat.app 0.67"
description: "termchat.app 0.67 lets you set a short status and a do-not-disturb mark for your contacts. It is off by default, end-to-end encrypted, one-to-one only, and sent so that the relay does not get a clean timing signal from it. No online, no last seen, no typing."
date: 2026-12-09T22:00:00Z
lang: en
---

Most messengers know when you are online, when you were last seen and when you are typing. That is not something you chose to say. It is something your device gives away, and the server sees it for every contact at once. termchat.app has never had any of it, and still does not.

What people did ask for is smaller: a way to say "on holiday until Monday" or "please don't expect an answer tonight", and to get some quiet themselves. 0.67 adds exactly that, under [ADR-068](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/068-status.md).

## What it is

A status is one line of text, up to 80 characters, and, if you want, a **do not disturb** mark. Your contacts see it next to your name in the list and in the chat header. It goes after the security marks, never instead of them, so "on holiday" cannot hide "NOT VERIFIED". A moon sprite next to the name means do not disturb.

You pick an end: 1 hour, 8 hours, 1 day, 1 week, or none. When the time passes, the status disappears on both sides by itself. Nothing is sent at that moment: each side reads its own clock. An automatic message at a known time would just tell the relay that your device is on.

It is off until you turn on **Status** in Settings. Until then there is no menu item, no form, no icon, and statuses that arrive from contacts are dropped. It is also mutual, like read receipts: if you do not show yours, you do not see theirs.

## Who sees it

Only people who know your main identity, one-to-one, inside the end-to-end encryption:

- not groups;
- not incognito contacts: the same text at the same moment at your incognito profile and your real one would let two contacts link them;
- not Notes and not AI contacts;
- not strangers with a pending request, and not blocked contacts.

Your own linked devices get the status right away and show the same thing.

## Why it is not sent to everyone at once

The simple way to send a status is to put one small message into every contact's queue at the same second. For the relay that is the clearest signal there is: N queues woke up together, so they probably belong to one person. termchat.app keeps each contact's queue on its own connection precisely so the relay cannot do that. A status sent all at once would undo that work every time you changed it.

So a status waits. For each contact it goes just before the next thing you send them anyway: a message, a reaction, a delivered receipt. If nothing goes, it leaves at its own random moment, 1 to 10 minutes later, picked separately for each contact. If you change your status five times in a minute, each contact gets one message with the last value.

The price: a contact may see your new status up to about ten minutes late, and only while one of your apps runs. If you set it and close the laptop at once, they see it after the next start. Your own notifications go quiet right away.

This is weaker than sending nothing at all. Over many changes, an operator who watches every queue could still guess that some queues share a sender. The [threat model](/threat-model/) says so.

## Do not disturb, for you

While your status has do not disturb, the apps act as if every chat and every group were muted: no sound, no system notification, no toast. Unread counts still grow and nothing is lost. Mentions in groups stay quiet too, unlike a group mute: do not disturb means quiet everywhere.

There is one exception you set yourself. If you use [termchat page](/docs/scripts/) for on-call alerts, missing an incident is worse than a sound at night. termchat.app does not read your messages to spot a page: that would be scanning content, which it never does. Instead, a contact can be marked **Notify during do not disturb** in its menu. That contact still reaches you. The mark stays on your device and is never sent.

A new contact request still alerts, as it does in a muted chat. Scripts (`recv`, `watch`, hooks, `page`) work as before: they are automation, not notifications.

## Where to find it

- **Terminal:** Ctrl+P, then h. Type the text, Ctrl+D switches do not disturb, Tab picks the end, Enter saves, Ctrl+X clears.
- **Desktop:** the status bar at the bottom shows yours, or "set status". Click it.
- **Android:** ⋮ → Set status in the chat list.

The [guide](/docs/messages/#your-status) has the details. Contacts on an older version get nothing and lose nothing; they start seeing your status once they update.

Update with your package manager, from the [download page](/#install), from F-Droid, or on Google Play as the update rolls out.
