---
title: "A moderation log that nobody can rewrite for you: termchat.app 0.62"
description: "termchat.app 0.62 gives every group a Moderation log: who added, removed or promoted whom, and who pinned a message. Your device builds it from actions it already verified. Nothing new is sent, and the relay sees nothing."
date: 2026-12-07
lang: en
---

In a small group, sooner or later somebody asks: "wait, who removed Max?" In most chat apps the answer is a grey line somewhere in the scroll, written by the server, and you take its word for it.

termchat.app 0.62 adds a Moderation log to every group. It answers the boring questions: who added whom, who was removed from the member list, who left, who made someone an admin or took it away, who handed over the main admin role, and who pinned or unpinned a message.

## Built from what your device already checked

The interesting part is where the log comes from. A group here has no server that knows its members. Every change to the member list and to the admin list is signed by an admin, and every member's device checks the signature against the admin list in force before it accepts the change. Pins work the same way: only the main admin can write one, and every device checks that.

So the log isn't a new feature on the wire. Your device writes a row at the moment it accepts a change it has already verified. Nothing new is sent, nothing is synced, and the relay sees exactly what it saw before: encrypted messages of the same sizes. A change that fails the check, from someone who isn't an admin or with a bad signature, never makes it into the log.

## Honest about what it knows

A few things follow from that, and the log says them out loud.

It starts when your device joins the group. Nobody sends you old history, so there's nothing before that to show.

"Left" and "Removed" are separate rows. If someone says goodbye and an admin then cleans up the member list, you see both. If you only see "Removed", that's a strong hint of a kick, but the log doesn't guess: a delayed goodbye shouldn't be able to make someone look like they were thrown out.

If your device was offline and missed a few member lists, it can still verify the final one, but not who made each change in between. Those rows are marked as not verified instead of being pinned on someone.

Times are when your device learned about the action, not when the sender's clock said it happened.

## Where it lives

The log keeps the last 500 actions per group. It isn't part of a backup, it goes away with Clear history and when you leave the group, and it starts fresh if you're invited back. It contains no message text.

It's also out of the way. There's no tab, badge or counter for it: on the desktop and Android it's Moderation log in the group's menu, in the terminal Ctrl+R and then l. Every member can open it, not only admins, because the facts in it were already sent to every member.

Details are in the guide for the [desktop app](/docs/desktop/#groups), the [terminal](/docs/terminal/#groups) and [Android](/docs/android/), and the design is in ADR-065.
