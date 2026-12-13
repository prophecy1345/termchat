---
title: "Fifty pixel emoji, and packs your friends make: termchat.app 0.57"
description: "termchat.app 0.57 adds its own pixel emoji in the style of the reactions, written as :smile:, and emoji packs: a small text file a friend sends you as an ordinary encrypted document. No catalogue, no downloads, no image decoder."
date: 2026-12-05
lang: en
---

termchat.app has had seven pixel reactions for a while. A sprite there is a grid of characters, drawn in the colours of your theme. What was missing was emoji in the text itself, so that's 0.57.

## Why not just use Unicode emoji

Your keyboard's emoji still work, of course. But they look different on every device, and they don't follow the theme. The reactions do, so I wanted the new emoji to come from the same place.

An emoji in termchat.app is a small grid, at most 16 by 16, made of five characters: a dot is empty, and 1 to 4 are the theme's text, accent, yellow and red. In a message it's just text, `:smile:` or `:heart:`. The desktop and Android apps turn that into pixels. The terminal shows the text as it is, which is honestly fine.

This also means there is no image anywhere. Image decoders are where the nastiest phone bugs live, the kind where a picture you never opened takes over the device. A grid of dots and digits needs no decoder at all.

## Fifty, drawn twice

There are fifty built-in sprites: faces, a heart, thumbs up, coffee, cake, a cat, a ghost, a rocket and so on. Press Ctrl+J, or the little smile at the end of the formatting bar, and pick one.

The first set was drawn by code: shapes from circles and lines. It worked, and it looked wrong. Everything came out as solid blobs, nothing like the reactions next to them. So all fifty were redrawn by hand, pixel by pixel, the way the reactions are: thin one-pixel outlines on an 11 by 11 grid, open inside, one colour and at most one accent.

## Packs, and why there's no pack store

The fun part is packs. A pack is a plain text file ending in `.emoji.txt`: a four-line header with a name, an author and a version, then the sprites, one grid after another. You can write one in any text editor, and `termchat pack check` tells you exactly what's wrong with it before you send it.

You share a pack the way you share any file: send it in a chat. It travels as an ordinary end-to-end encrypted document. The other person sees an Add pack button under it, and nothing gets installed until they press it. If a friend uses a sprite from a pack you don't have, you see `:garden/berry:` as text, and Ask for pack in the message menu writes them a polite request.

There's no catalogue, no public pack server and no download by link, and that's on purpose. termchat.app has no search, no public channels, nothing that lets strangers reach you. A pack store would be exactly that kind of door. Packs move from person to person, like everything else here.

## Two things the review caught

The first version would have worked fine for one pack and one emoji. Then I looked at what happens when a message has 64 of them. For every reference, on every frame, the window re-read every installed pack and computed its hash again. A message full of emoji from a friend could make the app chew on the same files thousands of times a second. Now the packs are checked once, when they're installed or loaded, and drawing only looks them up.

The other one was in groups. Ask for pack first sent the request to the whole group. That's noise for everyone else, and it tells the group which packs you don't have. Now the request goes only to the person who wrote the message, in your direct chat, and only if they're already your contact.

## The fine print

You can keep up to 16 packs, 100 sprites each. One message draws at most 64 sprites. Packs go into your encrypted backup. They don't copy themselves to your other linked devices yet: Save on one and Add pack on the other. Delete a pack and old messages show the text again. And please don't copy someone else's emoji set or game sprites into a pack: draw your own, it's half the fun.

The format is written up in [Emoji and packs](https://github.com/prophecy1345/termchat.app/blob/main/docs/emoji-packs.md), with an example you can copy.
