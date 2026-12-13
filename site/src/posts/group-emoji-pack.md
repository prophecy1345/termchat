---
title: "One emoji pack for the whole group: termchat.app 0.68"
description: "In termchat.app 0.68 the main admin of a private group can attach one emoji pack, and everyone in that group sees its sprites without installing anything. It travels end-to-end encrypted inside the group, is checked by the engine on every device, and goes away when you leave."
date: 2026-12-10T20:00:00Z
lang: en
---

Emoji packs arrived in 0.57: little pixel sprites in the style of the reactions, drawn in your theme's colours. A friend could send you a pack as an ordinary encrypted document, and it went in only when you pressed **Add pack**.

That works between two people. In a group it did not: you wrote `:garden/berry:`, and everyone who had not installed *garden* saw the text. 0.68 fixes that, under [ADR-069](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/069-group-emoji-pack.md).

## What it is

The main admin opens the group menu, picks **Group emoji pack**, and attaches one of their packs. From then on, everyone in that group sees its sprites in that group's messages, and the group's emoji picker gets a tab for it. Nobody has to install anything.

It stays in that group. It does not enter your own packs and does not count against their limit. **Add to my packs** copies it into your list if you want it elsewhere; nothing is added by itself. Leave the group and the pack is erased; old messages go back to `:garden/berry:` as text.

A group without a pack looks exactly as before: no empty tab, no button. Only the main admin sees the menu item.

## How it travels

The pack goes inside one group message, end-to-end encrypted with the rest of the group's traffic. The relay sees one message of up to 16 KB and nothing of its content. That limit is why a group pack is at most 16,000 bytes: about 50 sprites of 16×16 or 100 of 8×8.

Every device runs the same strict checker on it, the one personal packs go through, when it arrives and again before each draw. A pack that fails is dropped whole, and the group keeps the one it had. Only the main admin's write counts; anything from another member is ignored. Someone who joins later gets the current pack once, from the main admin, next to the group's keys.

## Honest limits

- The main admin decides what `:garden/berry:` looks like inside that group, without anyone tapping anything. It is a pixel grid of at most 16×16, drawn inline, and it never leaves that group.
- Members on an app older than 0.68 see the reference as text. The main admin is told how many members are known to be older.
- Changing the pack is one larger message, so the relay can see that something bigger than a chat line went to the group at that moment.

Packs, their format and how to make your own: [Emoji and packs](https://github.com/prophecy1345/termchat.app/blob/main/docs/emoji-packs.md).
