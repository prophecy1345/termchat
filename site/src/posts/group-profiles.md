---
title: "Your name in each group, and the second Tom: termchat.app 0.66"
description: "termchat.app 0.66 lets every member pick a nickname and an icon for each private group. There is no server to say who is who, so the apps tell two people with the same name apart by themselves, and roles never come from names."
date: 2026-12-08T18:00:00Z
lang: en
---

Until now, in a termchat.app group you were whatever nickname the admin's roster copied when you joined. That works for a family chat. It gets odd when your contacts know you as "alex" and the climbing club knows you as "Sasha". 0.66 lets you choose.

## What you get

In the group menu there's now Your group profile. You type a nickname and pick one of fifteen small line icons, or keep the letter. It counts only in that group. Everyone in the group sees it next to your messages, in the members list, in polls and in events. Leave the field empty, and you're back to the roster nickname.

In the terminal it's Ctrl+P, then y: Tab cycles the icons, Enter saves. On the desktop and on Android it's the same item in the group menu.

Your one-to-one chats don't change. A group name is for the group.

## The second Tom

The feature itself is small. Most of the work went into one question: what happens when two people pick the same name?

As soon as people can name themselves, someone can call themselves "Tom" while Tom is already in the group. Or just "admin". Most messengers can ask the server who is who. termchat.app can't: the relay only passes ciphertext along and doesn't know any names. So each app has to sort it out by itself, and every app has to reach the same answer.

The rule is simple. If your name matches another member's name, ignoring case, both of you get the first five digits of your fingerprint after the name: Tom·20931 and Tom·55017. The same happens to a name that spells a role word like "admin" or "moderator", and to a name that mixes look-alike Latin and Cyrillic letters, where "Аna" with a Cyrillic А would pass for "Ana". The suffix is never stored. Each app works it out every time it shows the name, so it goes away as soon as the clash does.

And roles never come from names at all. Who is the admin or a moderator still comes only from the lists the admin signs. A member called "admin·81234" is just a member with a strange taste in names.

## Who wrote it, and in what order

A profile change goes to the group inside the group's encryption, like a message. Each app checks two things before it takes it: that it names this group, and that it came from the device that sent it. A member can only ever change their own name. A muted member can't change it at all until the mute runs out.

Two devices of one person can save different names at about the same time, and different people can receive those changes in a different order. Each change carries a number that only grows, and the device that wrote it breaks ties. So every app keeps the same winner, whatever order things arrive in.

## New members

Someone who joins next week never saw your change from today. There's also no server holding profiles to ask. So when a new member or a newly linked device joins, each member's app sends its own current name and icon straight to it. That copy is encrypted one to one, sent once, next to the group key, and only when you have chosen something. Until a copy arrives, the newcomer sees your roster nickname. Nothing breaks either way.

## What it doesn't do

Names aren't unique. The fingerprint digits are what tells people apart. If it matters who you're talking to, compare safety numbers, as always.

Everyone in the group sees your group name and icon. That's the point of the feature, but it's worth knowing. Someone who leaves keeps their last name next to what they wrote, so old messages stay readable, but the icon goes.

People on 0.65 or older can't read a profile change. Their app shows a harmless "1 message missing" line in the group when you change yours. It goes away when they update.

## Missing messages, with a reason

That last point bugged me, so 0.66 also changes how missing messages show up. Before, there was one line for everything: "N message(s) missing so far". Now a message that arrived whole but comes in a newer format gets its own line, "could not be read, probably a newer format", with a hint to update. And the missing line says why, when the app can tell: the relay lost the chat's queue, you were offline longer than the relay keeps messages (14 days), or the reason is unknown.

That's 0.66.
