---
title: "Group events, and a time zone without a time zone library: termchat.app 0.64"
description: "termchat.app 0.64 lets a group plan something: an event with a time, an optional place, and Going, Maybe or Can't go answers. Everything travels inside the group's encryption, the reminder stays on your device, and the local time comes from your own system."
date: 2026-12-08
lang: en
---

Every group chat I'm in has the same thread at least once a month. "Saturday at seven?" Then twelve messages of "works for me", "maybe", "which Saturday", and nobody can tell who is actually coming. 0.64 puts that into one message.

## What an event is

In a group, next to New poll, there's now New event. You give it a title, a start time, and if you like a duration and a place. It shows up in the chat like any message, with three buttons under it: Going, Maybe, Can't go. Tap one, and the counts and names update for everyone. Tap the same one again to take your answer back.

The author can change the time or cancel the event. Nobody else can, not even the group's admin. An admin or moderator can still remove the whole event the usual way, like any message. When the time moves, the line says "time changed". When the event is cancelled, it says so and stops taking answers.

Remind me works as it does for any message, with three choices: at the start, 15 minutes before, or 1 hour before. The reminder lives only on your device and sends nothing. If the author moves the event, your reminder moves with it. If the event is cancelled or removed, the reminder goes away.

## What it doesn't do

Answers aren't secret. The group sees who is going, the same way it sees who voted for what in a poll and who wrote what. The reason is the same too: hiding who answered would need a cryptographic protocol of its own, and we don't write those.

The place is plain text. No maps, no location sharing, no link that opens by itself. termchat.app doesn't collect personal data, and a location pin is exactly that.

There's no calendar export yet. An .ics file is a decision of its own, and it isn't part of this release.

The relay sees what it sees for any group message: ciphertext, its size and when it went through. Title, place, time and answers are all inside the group's encryption.

## The time zone problem

This was the part that took the most thinking. The time travels as plain seconds in UTC, so every device agrees on the moment. Each person should see it in their own local time. On Android that's easy, because the platform knows your time zone.

On the desktop and in the terminal it wasn't. The first version showed everything in UTC. That's correct, but useless if you live in Belgrade and the picnic is at "16:30".

The usual fix is a time zone library with the whole time zone database built in. That's a few megabytes of rules that change every year, and one more dependency in a project that counts its dependencies. So the app asks your own system instead. For the moment of the event, it runs the `date` command (PowerShell on Windows) as a separate process, without a shell. It reads the offset back, something like `+0100`, and remembers it for that moment. Daylight saving works out by itself, because the system answers for that exact date. If the command fails, the app says so: the time shows in UTC with "UTC" next to it, and you type times in UTC too. No guessing.

## What the review caught

The code got one more review before the release, and a few things changed.

A received edit could rename an event. Our own app never sends one, but a modified app could, so the title is now locked like a poll's question. Change time opened with an empty start field on the desktop and in the terminal. It now starts with the current time, so moving an event by half an hour is a two-key change. In the terminal the event window showed its buttons without their keys. Now it says "1 Going", "5 at start", "t change time", and a cancelled event no longer offers answers it would refuse.

Old versions of the app don't show events at all, and the rest of the group keeps working for them. Update to see them.

That's 0.64.
