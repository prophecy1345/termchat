---
title: "Forty-four times a second: a password field on Wayland"
description: "termchat.app 0.85.1: while testing on Omarchy we found typing on the desktop unlock screen was unreliable. The field asked for focus on every frame, and Wayland's input method was switched off and on each time."
date: 2026-12-14T22:37:00Z
lang: en
---

We are getting termchat.app ready for [Omarchy](https://omarchy.org), the Arch and Hyprland setup a lot of keyboard people run. Install, launch from the menu, unlock. On the unlock screen typing felt wrong: keys came late, sometimes the field seemed to miss one. On macOS and on X11 the same build was fine.

## What the compositor saw

Hyprland is a Wayland compositor, so we asked Wayland what was going on. `WAYLAND_DEBUG=client` prints every message between the app and the compositor. With the unlock screen open and nobody touching anything, 12 seconds of log held about 530 pairs of the same two requests on the text input: disable, enable, disable, enable. That is roughly 44 a second, one pair per frame.

The text input protocol (`zwp_text_input_v3`) is how an app tells the compositor "a text field is focused, send keyboard input and the input method here". Every disable and enable resets that state on the compositor's side. Doing it on every frame while someone types means keys can land in the middle of a reset.

## One line, asked every frame

The desktop app draws its window with egui, which rebuilds the interface every frame. The unlock screen wanted the password field to have the cursor as soon as it opened, so it called `request_focus()` on the field. It called it on every frame, including frames where the field already had focus. egui treated each call as focus moving to the field again, and winit passed that on to Wayland as the input method switching off and on.

On macOS that costs nothing visible. On Wayland it is 44 resets a second.

The fix asks only when the field does not have focus:

```rust
if !field.has_focus() {
    field.request_focus();
}
```

With it, the same 12-second log has one enable and no disable. The other places in the desktop app that move focus to a field already did it once, behind `has_focus()` or a one-time flag; the unlock screen was the only one asking every frame.

## What it changes for you

If you run the desktop app on Wayland (Hyprland, Sway, GNOME, KDE), typing the password is steady again after 0.85.1. Nothing changes on macOS, Windows, X11, Android or in the terminal. No protocol or data changes; update when convenient.

Omarchy testing goes on: themes, notifications, launcher and uninstall are next.

[Install](/docs/install/) · [Changelog](/changelog/)
