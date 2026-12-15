---
title: "Three looks, and a terminal for screen readers"
description: "termchat.app 0.82 lets you pick how the desktop and Android apps look: synth, plain or 2000s. The terminal gets termchat --plain for screen readers."
date: 2026-12-14T14:11:00Z
lang: en
---

The desktop app has always looked like the site: a violet glow from the top, a neon grid at the bottom, faint scanlines. Some people like that. For a window that stays open all day, it can also be a bit much.

0.82 lets you pick.

## Three looks

On the desktop open **Settings → Appearance → Look**, on Android **Settings → Look**:

- **synth** is the look you know. It stays the default, so nothing changes until you pick another one.
- **plain** drops the glow, the grid and the scanlines. Corners get softer, and on Android the text uses a regular font instead of a monospace one. Your colour theme stays.
- **2000s** is for those who remember buddy lists: grey window chrome, white fields, square corners and buttons that look raised and press in when you click them. It brings its own colours, so the theme setting steps aside while it is on.

A look changes colours, fonts, corners and effects, never the layout. Every button, menu and key stays where it was. Code blocks stay monospace in every look.

## A terminal for screen readers

The terminal interface redraws the whole screen: borders, a chat list, a history pane. A screen reader hears that as noise.

`termchat --plain` is a different way to use the same account. Nothing is redrawn. Each new message appears on its own line at the bottom, with who wrote it and when, and the text last:

```
Monday, 14 December 2026
Message 1 from alice at 09:01: Hi, are you around?
Message 2 from you at 09:02: Yes
```

`/chats` lists your chats and `/chat 2` opens one. `/older` reads back, `/reply 1 text` answers, `/channels` switches channels in a group, and `/help` lists the rest. `/open 5` shows a secret sent once on a temporary screen that closes on Enter, so the secret does not stay in the scrollback. Ordinary messages do stay there, like any terminal output.

It is written for VoiceOver on macOS and Orca on Linux. If you use a screen reader and something reads badly, tell us: real use will find what we missed.

[Look in the settings guide](/docs/settings/#themes) · [The terminal guide](/docs/terminal/)
