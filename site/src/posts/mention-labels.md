---
title: "@backend, the CI is down: mention labels in termchat.app 0.73"
description: "In termchat.app 0.73 the main admin of a group can give members labels such as backend or design. Anyone in the group writes @backend to reach just those people, even if they muted the group. Labels travel inside the group's encryption."
date: 2026-12-12T18:00:00Z
lang: en
---

A work group mutes fast. Thirty people, three teams, a stream of messages that are mostly not for you. Then the CI breaks at night, and the two people who can fix it have the group muted like everyone else.

[0.72](https://github.com/prophecy1345/termchat.app/releases/tag/v0.72.0) added `@all`: the admins can reach everyone, even in a muted group. That is too loud for "the backend is down". 0.73 adds the narrower call: **mention labels**.

## How it works

The main admin opens **Members**, picks a person and chooses **Mention labels** (press **b** in the terminal). They type names separated by commas, `backend, oncall`, and save. The labels show next to the person in Members for everyone in the group.

From then on, anyone in the group can write `@backend`. The people labeled `backend` get an alert even if they muted the group. Everyone else sees an ordinary message. Do not disturb still wins: if you turned it on, `@backend` waits like everything else.

A label is just a name for a few people. It gives no admin or moderation rights. Only the main admin sets labels; every change goes into the group's moderation log, so members can see who was added to `@oncall` and when.

## What stays private

Labels live inside the group's encryption, the same way as the admin list, nicknames and the group's emoji pack. The main admin's app sends the whole list to the group, and each member's app checks it: a list from anyone else is dropped. A new member gets the current list once, directly from the main admin, over the encrypted one-to-one channel.

The relay sees one more piece of ciphertext of the usual padded size. It does not learn the labels, who has them, or that a message mentioned one. Mentions stay plain text in the message; the receiving app decides whether to alert.

Labels never leave the group. There is no search by label and no list of labels across groups.

## Limits

- Up to 16 labels and 64 assignments per group. A name is up to 24 characters: letters, digits, `_` and `-`, starting with a letter or a digit. `all` and `here` are taken, and a label cannot match a member's nickname.
- Only the main admin edits labels. A new member may have to wait until the main admin's app is online to get the list.
- A member on 0.72 or older sees `@backend` as text and gets no alert from it until they update.
- The terminal shows and edits labels but has no group alerts, as before; alerts come on the desktop app and Android.

The design is in [ADR-072](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/072-group-mentions.md). The release is on [GitHub](https://github.com/prophecy1345/termchat.app/releases/tag/v0.73.0) and on Google Play.
