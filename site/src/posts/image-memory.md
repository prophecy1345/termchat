---
title: "A 40-megapixel photo should not crash a cheap phone: termchat.app 0.66.1"
description: "termchat.app decodes received images itself, in Rust, with limits. An audit showed that the limits were safe but still too generous for a phone with 2 GB of memory. 0.66.1 picks the limit from the phone's memory and drops two pixel copies."
date: 2026-12-09T20:00:00Z
lang: en
---

Since [0.30](/blog/view-images/) termchat.app shows a received image only when you tap View, and decodes it with its own Rust code instead of Android's system decoder. That choice is about security: system image decoders are where the zero-click attacks went. The decoder has hard limits, so a picture built to eat memory is refused rather than decoded.

The last security review found a problem with those limits that has nothing to do with hacking. The image can be up to 40 megapixels. To shrink a picture to screen size, the decoder first unpacks all of it. At 40 megapixels that is about 160 MB of raw pixels, plus the copies made on the way to the screen. On a laptop nobody notices. On a cheap phone with 2 GB of memory, Android may simply kill the app.

## What we measured

Before changing anything, we measured it. Five files went through the real path, from one account to another over a local relay, and View was tapped on each, on an Android emulator:

| image | memory added by one tap |
|---|---:|
| PNG, 40 MP | +172 MB |
| JPEG, 40 MP | +131 MB |
| WebP, 40 MP | +173 MB |
| GIF, 40 MP | +190 MB |
| ordinary 12 MP phone photo | +60 MB |

The numbers come from a test setup, not from every phone, but the picture is clear: almost all of it is the full-size decode before shrinking.

## What we looked at

The ideal fix would decode straight into a smaller size. For JPEG that is an old trick, but the decoder library we use does not offer it, and for PNG, WebP and GIF it would mean writing a lot of our own code next to the parsers. That is exactly the kind of code you want less of.

So 0.66.1 does two simpler things:

- **The limit depends on the phone.** Android tells the app how much memory the phone has. Below 3 GB, or on a phone Android marks as low-memory, the viewer takes images up to 16 megapixels. Below 6 GB, up to 24. Above that, 40, the same as on the desktop.
- **Fewer copies.** The decoded picture used to be copied twice more on its way to the screen. Now the engine hands the pixels straight to Android in the format the bitmap takes, and those copies are gone.

After the change, the same files on an emulator with 2.4 GB of memory: the 40-megapixel images are refused before decoding and add about 1 MB. The 12-megapixel photo still opens and needs about 10 MB less than before.

## What you lose

An image above your phone's limit no longer opens in the Android viewer. It says "this image cannot be shown", and the file stays: you can save it and open it elsewhere, or view it in the desktop app. The limit is chosen from total memory, not free memory, so a phone that is short of memory at that moment can still be killed on a large image; the lower limits make that less likely, not impossible.

Most phones save ordinary photos at 12 megapixels, and those open everywhere. If yours shoots at 50 megapixels, that photo was already above the 40-megapixel limit and still opens nowhere.

The details are in [ADR-044, amendment 1](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/044-viewing-images.md). The update is out on GitHub and Homebrew and is rolling out on Google Play; the F-Droid build is still in review.
