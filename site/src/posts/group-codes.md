---
title: "Into a group with a code, and your laptop comes along"
description: "termchat.app 0.84 and 0.85: a one-time code lets someone into a group without becoming anyone's contact, their linked devices follow, and members can block or report each other."
date: 2026-12-17T18:00:00Z
lang: en
---

Until 0.84, getting someone into a termchat.app group took two steps. First they became your contact: an invitation, a request, an accept. Then you invited them into the group. For a friend that is fine. For the neighbour who only needs the building's chat, or a volunteer who comes to one event, it is a lot, and it leaves both of you with a contact neither wanted.

## A code for one person

The group's main admin opens the members list and asks for a code: **g** in the terminal, **Group code** on the desktop and on Android. The other person pastes it where they would paste a contact invitation. They see the admin's fingerprint, pick a nickname for the group and are in. Nobody becomes anybody's contact, on either side.

A code lets one person in, once. It lives for a day at most, there is one live code per group, and it dies as soon as the group moves to a new queue or the admin hands the role over. Only the admin and the newcomer know a code was used; everyone else sees a new member like any other.

Anyone who gets hold of the code first can use it under their own name, so send it privately and compare fingerprints some other way. That is in the [threat model](/threat-model/) too.

## Your other devices follow (0.85)

In 0.84 only the device that pasted the code came in. 0.85 brings the rest. Your main device sends the group's main admin your device list, the one you signed when you linked the devices. The admin's app checks that signature and each device in it, and hands every device its way in through your main device. Your laptop gets the group a moment later and reads and writes like your phone. There is still no contact between you and the admin, on any of your devices.

A device you link later follows the same way. A device you remove leaves the group when it next moves to a new queue, as it would for any member. A group still holds 32 devices in all, and the admin is told when one does not fit.

The main admin needs 0.85 as well. Until their app updates, only your main device is in. It asks again once a day, so the rest come in after the update without you doing anything.

## Block and report

A group with people you do not know needs a way to say no to someone. Beside each member there are now two actions. **Block** hides their new posts in all your groups and turns down their contact requests; the group keeps working, and they are not told. **Report** sends the text you type, and nothing else, to whoever runs the relay that hosts the group: no history, no keys, no names. It blocks them as well, even if the report cannot be sent.

[Groups in the terminal guide](/docs/terminal/) · [Threat model](/threat-model/)
