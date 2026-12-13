---
title: "#general, #dev, #ops: channels in termchat.app 0.74"
description: "In termchat.app 0.74 a group can have up to 16 channels. Every member reads every channel; a channel sorts the conversation and can be muted on its own. The channel travels inside the group's encryption, in the same message as the post."
date: 2026-12-12T21:00:00Z
lang: en
---

A group of thirty people that talks about everything ends up talking about nothing you can find. The release thread, the CI alerts and the lunch plans all land in one stream, and the only fix used to be a second group with the same people.

0.74 adds **channels**. A group starts with one, `#general`, and looks exactly as before. The main admin can add `#dev`, `#ops` or `#random`, and the group sorts itself.

## How it works

The main admin opens **Channels** in the group menu (in the terminal, **Ctrl+R**, then **c**) and chooses **Create channel**. Once a group has a second channel, its header shows the open channel and how many unread messages wait in the others. Tap or click it to switch.

- Each channel keeps its own draft.
- You can mute one channel and keep the rest of the group loud. A personal mention, `@all` from an admin and mention labels still reach you, as in a muted group.
- The main admin renames, reorders and deletes channels. A deleted channel's messages stay on each device under **Former channels**, read-only.
- A reply lands in the channel of the message it answers.
- Up to 16 channels per group, names by the same rules as mention labels.

A channel sorts the conversation; it does not limit who reads it. Every member reads every channel. If some people should not see `#ops`, that is a separate group.

## What the relay sees

Nothing new. The channel list travels inside the group's encryption, like the admin list and the mention labels, and each member's app checks that the main admin wrote it. A post carries its channel inside the same encrypted message as the text. The relay gets one padded ciphertext per post, the same as before, and cannot tell `#dev` from `#general`, or whether a group has channels at all.

## The bug we found first

The first version sent a post to `#dev` as two messages: a short tag saying "the next one is for #dev", then the post itself. It looked tidy on paper and let old apps still read the post.

Then the internal review sent 51 posts to `#dev` in a burst through a local relay. Some of them ended up in `#general`.

The cause was in the relay, and it was older than channels. A group message passes the group's own rate limit, then the relay copies it to every reader's queue, and each copy passed that reader's rate limit again. The second check repeated the first, but with its own counter, which could be empty when the group's was not. Then the relay skipped one copy for one reader and still told the sender "accepted". Lose a tag, and the post fell into `#general` on that one phone. Lose a post, and it was gone for that reader with no trace.

Two fixes went in together. The relay now limits a group message once, for the group, and stores it for every reader within that reader's quota. And a channel post is one message: the channel and the post travel together, so they cannot be separated. With both in place, the same burst arrives in `#dev` for every reader, and the relay sees one write per post instead of two.

The relay fix helps every group, channels or not: a fast burst of group messages no longer silently skips one person.

## Limits

- Everyone in the group needs 0.74. Apps on 0.73 or older show only `#general` and none of the posts in other channels.
- Only the main admin creates, renames and deletes channels.
- A member who stays offline until their queue is full (1,000 messages or 10 MiB) can still miss group messages, as before. A missing post is missing whole; it never turns up in another channel.

The design is in [ADR-074](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/074-group-channels.md) and [ADR-075](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/075-group-fan-out-pace.md). The release is on [GitHub](https://github.com/prophecy1345/termchat.app/releases/tag/v0.74.0) and on Google Play.
