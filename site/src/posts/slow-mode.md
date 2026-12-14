---
title: "Slow mode and speakers: termchat.app 0.80"
description: "The main admin can make members wait between posts in any channel and let chosen members post where only admins post. Plus eight fixes from a security audit."
date: 2026-12-14T21:00:00Z
lang: en
---

A busy `#general` has a familiar problem: three people type fast and everyone else stops reading. 0.80 gives the main admin two rules per channel to deal with that.

## Slow mode

The main admin can make members wait between posts in any channel, `#general` included: 10 s, 30 s, 1 min, 5 min, 15 min or 1 h. Messages, thread replies, files, polls and events all count. Admins and moderators are not slowed, so they can still answer.

Members see "Slow mode: one message every 30 s" above the message box, and after they post, a countdown to the next one.

Your own app holds slow mode when you post. A modified client can post faster, and the other apps still show its posts. Slow mode is a way to keep a channel calm, not a lock.

## Speakers

Announcement channels, where only admins post, came in 0.79. Sometimes you want someone else up there for a while: a guest giving a talk, a teammate presenting a release. The main admin can now tick **Speakers** for that channel. A speaker posts there like an admin, and everyone else still replies in threads. A speaker who leaves the group or becomes an admin drops off the list.

Unlike slow mode, each app that receives a post checks that its author is a speaker. A post from anyone else is not shown.

## Where to find it

**Channels → Rules** in the desktop app and on Android. In the terminal, highlight a channel in the Channels list and press `r`. Like everything about channels, the rules travel inside the group's encryption, and the relay never sees them.

Apps older than 0.80 ignore slow mode and do not show speakers' posts. The rules form tells you how many members may still run one, so you know who to ask to update first. [Channels](/docs/messages/)

## AI stays out of sight

AI menus now stay hidden until you turn on **AI contacts** in the settings. If you never want them, you never see them.

## Security audit

A new audit of the code found eight issues. All of them are fixed in 0.80:

- The command line checks that the daemon's socket belongs to you before it sends anything through it.
- A huge `--wait` value is refused with an error instead of crashing the command.
- A wipe on Android, the duress one included, also clears notifications, alarms and settings held in memory.
- An incognito identity made for an introduction that nobody used goes away after a week, and at most five wait at a time.
- The relay refuses group messages over 20 KiB. No app sends one that large, and before, one such write could make the relay copy it to every member's queue.
- The AI bot example refuses redirects and plain `http` to anything but your own machine, and refuses a key file owned by someone else.
- Fuzzing covers one more parser and runs with the input sizes the apps really accept.
- Passwords and secrets passed to the Android and desktop core are wiped from memory after use.

The report is in [docs/security](https://github.com/prophecy1345/termchat.app/blob/main/docs/security/review-2026-12-14.md), and the full list of changes is in the [changelog](/changelog/).
