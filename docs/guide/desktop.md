---
title: "termchat.app desktop app for macOS, Linux and Windows"
description: "The termchat.app desktop app: the same encrypted account in a window, with QR invites, right-click actions on messages, settings, and what a window shows that a terminal does not."
---

# Desktop app

Русская версия: [desktop.ru.md](desktop.ru.md).

`termchat-gui` is termchat.app in a window, for macOS, Linux and Windows: the same account, encryption and relay as the terminal client, with the look of the Android app. [Install](install.md) it with one command or Homebrew.

The terminal client and the desktop app open the same account (`~/.termchat`), but not at the same time: the second one says the account is already open.

## The window

- **Left:** archived chats, your contacts and your groups, each under a heading that folds on a click (**+** beside Groups makes a new one), with **Add**, **Invite**, **Settings** and **Lock** below.
- **Right:** the chat. ⋮ at the top holds **Search**, **Search all chats**, **Safety number**, **Rename**, **Icon**, **No history**, **Block**, **Report** and **Delete** (**Reject request** for a request).
- **Bottom:** the field, **SEND**, **File** and the disappearing-messages timer (**timer off**, then 5m, 1h, 1d, 1w with each click). **Enter** sends, **Shift+Enter** starts a new line.
- **Status bar:** online or connecting, your nickname, warnings.
- **Keys:** **Cmd+K** (Ctrl+K on Linux and Windows) goes to a chat or group by part of its name; **Cmd+F** (Ctrl+F on Linux and Windows) searches the open conversation, or all chats when none is open; **F1** lists all the shortcuts.
- **Unread:** the number of unread messages, in chats, groups and channels that are not muted, shows on the Dock icon on macOS and in the window title elsewhere. Only the number, never a name.

Double-click a message to answer it; in a group that opens its thread. Right-click it to answer, react, and edit or delete your own; see [Messages](messages.md). Where the conversation takes pins, the menu also holds **Pin**; the pinned message's own menu holds **Unpin** instead. The pinned message shows as a bar over the history; a click on it scrolls to the message, opening its thread for a thread reply, and a right click opens the message's menu.

## Statuses

With **Status** on in Settings, the bar at the bottom shows your own status or **set status**; a click opens the form. A contact's status shows in the list and the chat header after the security marks, with a moon by the name when they ask quiet. See [Messages](messages.md#your-status).

## System tray

The termchat icon appears in the macOS menu bar, the Windows notification area, and Linux panels with a StatusNotifier tray. A dot marks unread messages in unmuted chats, groups and channels. Click the icon to open the window, or right-click for **Open** and **Quit**. On native Wayland, the compositor controls which window comes forward.

In **Settings → Appearance**, turn on **Keep running in the tray when the window is closed** to hide the window and stay connected until the app locks. The app can still notify you if notifications are enabled. This setting is off by default. Closing the window still quits on native Wayland or when no tray is available, for example on GNOME without a tray extension.

## Groups

A small private group of up to 32 devices (32 people with one each; fewer when members use several), by invitation only. Nobody can find it.

- **Create:** **+** beside the Groups heading, then a name. You are its main admin.
- **Invite:** **Invite** in the group. Any admin invites, only their own contacts, on a version that knows groups; an invited one shows **Invited** with a check mark.
- **Join:** the invite comes in your chat with the admin who invited you, with **Join** and **Decline**.
- **In the group:** each run of messages shows who wrote it, each name in a colour of its own; edits, deletes and reactions work as in a chat, and an answer opens the message's [thread](messages.md#threads). Only the main admin sets the timer. **New poll** and **New event** are in the group menu; see [Messages](messages.md#group-events).
- **Your group profile:** the group menu picks your own nickname and icon in this group; see [Messages](messages.md#your-group-profile).
- **Group emoji pack:** the group menu shows it only to the main admin (to attach or remove one of their packs) and in a group that has one (to add it to your own packs); see [Emoji and packs](https://github.com/prophecy1345/termchat.app/blob/main/docs/emoji-packs.md#a-pack-for-a-group).
- **Join code:** in **Members** the main admin presses **Group code**: a one-time code anyone can paste in their usual add-contact dialog to join without being the admin's contact, with no confirmation asked. One join per code, at most one live code per group; it dies in a day, when the group moves and when the admin leaves or loses the role. The code's dialog copies (**Copy**) and revokes (**Revoke**) it. The one who joined is an ordinary member; only the issuer and the joiner know a code was used. The joiner's linked devices follow their primary in through the main admin, still without a contact, once the admin's app is 0.85 or newer; a device they remove leaves the group with its next move.
- **Joining with a code:** paste the code into the add-contact dialog and press **Add**. The consent screen shows the issuer's fingerprint; the group's name appears only once you are in. Pick the nickname members will see and press **Join group**. Needs a version that knows join codes on both sides.
- **Block a member:** in **Members**, **Block** beside their name. Their new posts stay hidden in every group of yours and their private contact requests are refused; the group itself, key exchange and moderation keep working, and they are not told. **Unblock** lifts it. Blocking is this device's, like contact blocks.
- **Report a member:** in **Members**, **Report** beside their name. Type in your own words what they did: exactly that text goes to the operator of the relay hosting the group, who reads it. Nothing else is attached: no history, no keys, no names. The member gets blocked in your groups either way, even if the report cannot be sent.
- **Members:** **Members** lists everyone with their fingerprints; the main admin removes people there (**Remove**). The group moves to a new queue; they read nothing from then on.
- **Moderation log:** the group's menu has **Moderation log**, the verified member, admin, moderator, pin, mention label and channel actions this device knows, newest first. It starts when this device joins and starts anew after Clear history or a rejoin; rows whose signer cannot be verified after a catch-up gap are marked.
- **Admins:** up to 4, marked MAIN ADMIN and ADMIN in **Members**. There the main admin has **Make admin** or **Remove admin** and **Hand over** (tick "Leave the group too" to leave as well) beside each member. Another admin can only invite their own contacts, and has **Step down** beside their own name. Only the main admin removes people, sets the timer and makes admins. If the main admin leaves, the admin made first takes over. Every member's app must be updated first. Make admins only of people you trust: an admin can cut a member off at the relay ([ADR-042](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/042-group-admins.md)).
- **Moderators:** the main admin makes an ordinary member one with **Make moderator** in **Members**, and takes the role back there. A moderator or admin has **Delete for everyone** on ordinary members' text messages and **Mute** beside ordinary members; the choices are exactly **1 hour**, **1 day** and **7 days**. A removed message shows "Message removed by" and the moderator's name. A muted member's input is replaced by the local end time. The timeout is cooperative: a modified client can still write, so it is not a ban.
- **Leave:** **Leave**. The others are told; the chat stays with you, read-only.

A new member does not see what was said before they joined. Documents go to the group as in a chat (up to 1 MiB, saved only by hand).

## Invites with a QR code

**Invite** shows your one-time invite as a QR code for the Android app to scan, with **Copy invite** for the text. Under "Other invites" are **Public invite**, **Incognito invite** and **Revoke unused invites**. See [Contacts](contacts.md).

## Settings

**Settings** under the contact list, in five tabs:

- **Appearance:** the look (synth, plain or 2000s), the theme (the same as in the terminal and on Android), **Show formatting**, and **Keep running in the tray when the window is closed**.
- **Notifications:** the sound and system notification for new messages, delivery and read receipts. **Choose sound** picks your own sound file, **Default sound** returns to the system sound, and **Play** checks the choice. The app shows only the file name. It stores the path, not a copy of the file, and the path is not part of a backup. Formats: macOS `.aiff`, `.aif`, `.wav`, `.mp3`, `.m4a`; Linux `.wav`, `.ogg`, `.oga`, `.flac` and sometimes `.mp3` (prefer the first four; MP3 support depends on the system's libsndfile); Windows only a local `.wav` on a drive such as `C:\`, never a network path. The file can be at most 1 MiB.
- **Contacts and devices:** **One connection for all contacts** and **Connect the open chat at once** (see [Tor and bridges](tor.md)); **Devices** lists your devices, **Link to my main device** on a new one (see [Devices](devices.md)).
- **AI:** the optional local AI pseudo-contact, described in [AI contact](ai.md).
- **Security:** **Lock after** 1, 5, 15 or 30 minutes, **Back up your identity**, **Change password**, **Set a duress password**, **Turn Tor on/off**, **Tor bridges**, **What's new in this version**, and **Wipe everything** (see [Backups, locking, wiping](safety.md)). A dot on the tab means there is no backup yet.

## What a window shows

A window shows more to the rest of the computer than a terminal does. Screenshots and screen recording can see it; there is no protection like Android's. The text passes through the window system and the graphics driver. If that matters for a conversation, use the terminal client, and lock the app (**Lock**) when you step away.
