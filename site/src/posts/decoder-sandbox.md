---
title: "A bad picture stays in its box: termchat.app 0.70"
description: "In termchat.app 0.70 on Android, a received image is decoded in a separate isolated process with no access to your account, keys, files or the network. A bug in the decoder can crash only that process. Android 8.1 or newer is now required."
date: 2026-12-11T14:00:00Z
lang: en
---

Images are a classic way into a phone through a messenger. Someone sends a file built to trip a bug in the image decoder, and the code that was meant to draw it runs theirs instead. Several known attacks on large messengers started that way, some of them without the victim tapping anything.

termchat.app has been careful here since [0.30](/blog/view-images/). A received image never opens by itself: you tap **View**, and only then our own Rust code decodes it, with limits on pixels and memory. No system decoder, no previews, no thumbnails. Rust rules out most of the memory mistakes those attacks relied on. The decoder still depends on libraries that contain some low-level `unsafe` code, and a bug there cannot be ruled out.

0.70 takes that remaining risk out of the app's process on Android, under [amendment 2 to ADR-044](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/044-viewing-images.md).

## What changed

When you tap **View**, the app reads the file's bytes and hands them to a small service that Android runs with `isolatedProcess`. That process gets its own user id and the most restricted SELinux domain an app can have. It cannot open the app's files, has no network, and cannot reach the app's keys in Android Keystore. It takes bytes in, gives pixels back, and can do nothing else.

The app does not trust the answer either. Before drawing, it checks that the width and height are within the viewer's limit of 2,560 on a side and that the buffer is exactly `width × height × 4` bytes. Anything else, a crash, a hang longer than 20 seconds, a malformed reply, ends the same way: the viewer says "this image cannot be shown", and the app carries on. Your chats, keys and connection are in a different process and never see the failure.

We tested that on purpose. A debug build that kills the decoder in the middle of a picture left the app running with the same process id, and the next picture opened in a fresh decoder.

## What it costs

Starting a process is not free. On our test emulator, a release build opened the first picture after a pause in about a third of a second, start included; the very first one after installing or updating took a few seconds while Android prepared the code. After that the decoder stays warm for 30 seconds, so a run of pictures pays the start only once.

Memory moves rather than shrinks: the app's own peak goes down on large images, and the decoder process uses about as much as decoding used to. The pixel limits by phone memory from 0.66 stay as they were.

The isolated service needs shared memory that Android has had since 8.1, so **termchat.app now requires Android 8.1 or newer**. Phones on Android 8.0 keep the version they have but no longer get updates. That is about half a percent of active Android devices.

## Limits

- It is still one tap, not zero. A hostile image reaches the decoder when you choose to view it.
- Isolation narrows what a decoder bug can touch; it does not make the kernel or Android's own services bug-free. An exploit could try to go after those from inside the sandbox.
- The desktop app and the terminal are unchanged. The desktop app decodes inside the app, as before.
- Your own pictures that you send to an AI contact are still prepared in the app's process: those are files you chose, not something a contact sent.

The full design, with the measurements and the options we turned down, is in [ADR-044](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/044-viewing-images.md). The release is on [GitHub](https://github.com/prophecy1345/termchat.app/releases/tag/v0.70.0) and on Google Play.
