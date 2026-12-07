---
title: "Your own notification sound: termchat.app 0.61"
description: "termchat.app 0.61 lets you pick your own sound for new messages on desktop, in the terminal and on Android. The app stores only a path, never ships a sound of its own, and a sound file can't reach the network on Windows."
date: 2026-12-07
lang: en
---

Somebody asked for this half as a joke: could the new-message sound be the one from the messenger they used as a teenager? Everyone who grew up with one remembers that sound better than half the passwords they've had since.

So 0.61 lets you pick your own sound. It's a small feature, and most of the work went into making sure a sound file stays just a sound file.

## Where it is

On the desktop and in the terminal it's in Settings, under Notifications: **Choose sound** picks a file, **Default sound** goes back to the system sound, and **Play** tries the choice right away. On Android, **Notification sound** opens the system's own sound picker for the messages channel. Android already does this well, so the app doesn't reinvent it.

We don't ship any sounds. The old classics belong to someone, so you bring your own file.

## What the app keeps

Only the path to the file, in the local settings, and the screen shows just the file name. The path can contain your user name on the computer, so it never goes into logs or error messages, and it isn't part of a backup: on another device the file wouldn't be there anyway. On Android the app keeps nothing at all; the choice lives in the system.

## A sound file is still a file

termchat.app never decodes audio itself. It hands the file to the system's player (`afplay` on macOS, `paplay` on Linux, the built-in WAV player on Windows) in a separate process, with the path as a plain argument and no shell in between. A broken or hostile file can still hit that player, the same as if you double-clicked it, but not the app.

Before every play the file is checked again: it has to be a real file, up to 1 MiB, with an extension the system's player takes. If it's gone or the player fails, you hear the system sound instead. And while one custom sound is still playing, the next one is skipped, so a burst of messages with a long file doesn't pile up players.

The fun detail is Windows. A path like `\\server\share\sound.wav` looks harmless, but opening it makes Windows connect to that server and offer your login hash to it. So on Windows only files on a local drive like `C:\` are accepted. Nobody can hand you a "cool sound" that quietly phones home.

## The formats

- macOS: `.aiff`, `.aif`, `.wav`, `.mp3`, `.m4a`
- Linux: `.wav`, `.ogg`, `.oga`, `.flac`, and `.mp3` if your system's libsndfile can play it
- Windows: `.wav` on a local drive

Details are in the guide for the [desktop app](/docs/desktop/#settings), the [terminal](/docs/terminal/#notification-sound) and [Android](/docs/android/).
