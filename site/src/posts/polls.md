---
title: "Polls in groups, and why your vote isn't secret: termchat.app 0.51–0.53"
description: "Groups can run polls now. Votes travel inside the group's end-to-end encryption, and the group sees who voted for what: secret voting would need crypto we don't write ourselves. Plus a tray icon with no new libraries, and backups that check their password before they replace anything."
date: 2026-12-01
lang: en
---

Four releases went out today, 0.51 to 0.53. The big one is polls in groups, and the most interesting part of it is a feature we chose not to build.

## The vote you can see

A poll in termchat.app looks like you'd expect. Someone in the group asks "Friday dinner?", adds two to ten options, and decides whether people can pick one or several. You tap an option, the line under it grows, and Voters shows the names behind each count. The author can close the poll when the decision is made.

My first idea was anonymous voting. This is a privacy app, so a secret ballot sounded obvious. Then I wrote down what it would need. Every member must be able to check that each vote came from someone in the group, that nobody voted twice, and that the count is right, all without learning whose vote is whose. That isn't a setting. It's a cryptographic protocol of its own.

The first rule of this project is that we don't invent cryptography. Everything goes through vodozemac, the library behind Matrix encryption, and we don't glue primitives into new protocols. A home-made anonymous voting scheme is exactly the kind of thing that looks fine for a year and then turns out to leak.

So a vote is an ordinary group message. It travels inside the same end-to-end encryption as everything you write. The relay passes it on as ciphertext: it never sees the question, the options or the tally, only the timing and size it sees for any message. The group sees who voted for what, just as it sees who wrote what. The decision record says this in plain words, and so does this post.

A few smaller choices came from the same habit of keeping things simple. A vote is the member's latest choice, and a counter decides which choice is newer when messages arrive out of order. An app that is too old to know polls just doesn't show them, and the rest of the chat keeps working. Votes for a poll your device never got are dropped, not kept in a waiting room.

## The poll without a question

Then I opened the desktop app and made the first real poll. The options were there, the tally worked, and the question was missing.

With formatting turned on, the desktop app draws messages through its Markdown renderer, and a poll's question never reaches that path. So it drew nothing. Tests passed, because they check the engine, not what the window paints. 0.52.1 fixed it an hour later. The options got a better look at the same time: each option is now one clickable row with a small square, the count on the right, and a thin line for its share.

## A tray icon with no new libraries

The other change in 0.52 is for the desktop: a tray icon on macOS, Windows and Linux, with a dot when something is unread. Click it to open the window. If you turn on "Keep running in the tray when the window is closed", closing the window hides it and messages keep coming.

The usual Rust crate for this pulls in GTK on Linux, and we build the Linux app without linking any system libraries. So the tray talks to the panel over D-Bus with a library the app already had, and uses the macOS and Windows APIs through crates already in the build. The dependency tree didn't grow by a single package. One honest gap: on native Wayland the window can't be hidden yet, so there closing still quits the app.

## A backup that checks its password first

0.53 is about backups, and it started with an old note from an audit. Restoring a backup used to copy the file in and ask for its password afterwards, on the unlock screen. If you mistyped the password when you made the backup, or simply forgot it, you found out only after your previous state on that device had already been replaced.

Now the password comes first. The restore form asks for it, the app opens the backup in memory, and only a password that really opens it lets anything touch the disk. The right password opens the backup straight away, without a second unlock. A wrong one changes nothing.

The duress password, the one you type under pressure to erase everything, needed more thought. While working on this, the reviewer noticed something awkward: backups never had a duress password at all. The app wrote every backup under a fresh key with that slot left random, so typing a duress password while restoring could never do anything. Now a backup can have its own. It's optional, it must differ from the backup's password, and you type it twice, because there's no way to test it later without erasing the backup. Typed during a restore, it wipes the device and the backup file you picked. After a normal restore, the backup's passwords become the device's, duress one included, until you change them in settings.

The desktop app also tidied its chat header. A group's actions used to be a row of buttons that ran over the group's name. Now a group has one menu, like a chat, and both menus are split into sections, with the ones that lose something (clear history, block, delete, leave) at the bottom in red.

That's today.
