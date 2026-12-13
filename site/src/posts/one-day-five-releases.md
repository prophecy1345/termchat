---
title: "Announcement channels, vim keys and public signatures: termchat.app 0.75.2 to 0.79"
description: "One Sunday, five releases: announcement channels where only admins post, an unread count for your status bar, coloured diffs, vim keys in the terminal and signatures anyone can check offline."
date: 2026-12-13T21:00:00Z
lang: en
---

On Sunday termchat.app went from 0.75.2 to 0.79.0. Some of it is for groups, some for the terminal, and a few fixes make sure nothing you write gets lost.

## Groups

- **Announcement channels (0.79).** The main admin can mark a channel **Only admins can post**. The main admin and helpers post there. Everyone else reads it, replies in threads, reacts and votes, and sees "Only admins can post. Reply in a thread." where the input field was. `#news` stays clean, and the talk moves into threads under each post. Every change of the setting goes into the moderation log. [Channels](/docs/messages/)
- **Channels in their place (0.75.2).** On Android, channel names now sit right under their group's icon, like files in a folder. Channels created while your other device ran an older version now reach it after the update.

## Terminal

- **Vim keys (0.78).** Turn them on in the settings to get Normal and Insert modes, `hjkl`, `gg` and `G`, half-page scrolling, `/` for search and `:` for commands. Pick a message and press `r` to answer it or `e` to edit it. They are off by default, and with them off the keys work as before. [Vim keys](/docs/terminal/#vim-keys-optional)
- **Commands in the message box (0.77).** `/expire 1h`, `/file PATH`, `/search TEXT`, `/mute 1d` and `/help`, with Tab completion. A mistyped command is never sent as a message. [Commands](/docs/terminal/#commands-in-the-message-box)
- **Unread count in your status bar (0.76).** `termchat unread` asks the running daemon and prints only a number, with no names and no password. It has formats for tmux and Waybar, and the guide has recipes for Zellij and Neovim too. [Status bar](/docs/scripts/#unread-count-in-a-status-bar)
- **A clearer `termchat --help` (0.77).** Commands come in groups with one line each. `termchat help COMMAND` gives the details, and a typo suggests the nearest command.

## Code in chats

- **Diffs in colour (0.77).** A `diff` block shows added lines in green and removed lines in red, in all three apps.
- **Save block (0.77).** Save a code block from a message to a file. The file holds the text you see. Nothing is opened or run.

## Public signatures

**Sign and verify (0.78).** `termchat sign` signs a text or a file with your main identity, and `termchat verify` checks it offline. Use it to sign a release note, a key or a statement that people can check without a chat. With `--contacts`, verify also names the contact who signed. A published signature shows your public key and cannot be taken back, so sign only what you mean to stand behind. [Public signatures](/docs/scripts/#public-signatures)

## Fixes

An audit of the new code found a few ways to lose a change. All of them are fixed in 0.79:

- If the disk fails to save an edit or a delete, the app now undoes it and shows the error. Before, it reported success and a restart could undo the change.
- A message for later in a muted group now waits until the mute ends. Before, it was dropped.
- A note deleted on one device stays deleted when another device edits it at the same moment.
- Changing an AI contact's address turns its pending messages for later into unsent messages, so nothing goes to the new address without you.

The full list is in the [changelog](/changelog/). Update every member's app before you turn on announcement channels: older apps still show the posts, but they miss later changes to the channel list.
