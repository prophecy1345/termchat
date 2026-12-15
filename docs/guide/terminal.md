---
title: "termchat.app in the terminal: the screen, marks and keys"
description: "The termchat.app terminal client: what is on the screen, what the marks next to contacts mean, every key, the menu and the mouse."
---

# Terminal

Русская версия: [terminal.ru.md](terminal.ru.md).

`termchat` runs in any terminal window. Use the keyboard or the mouse. **?** or **F1** lists the keys at any time; **Ctrl+P** opens the menu, which also holds a manual.

## Screen readers

Run `termchat --plain` in a terminal with an existing profile. For a new profile, run `termchat init --nickname alice` first, using your own nickname. Enter your password when asked. The flag applies to this session only. Running `termchat` opens the usual screen.

The client announces the open chat, the date and up to ten recent messages. New events appear at the bottom. Each message starts with its number, sender and local time. For example, `Message 1 from alice at 09:01: Hi`. A date line marks a change of day. If local time is unavailable, the date line says so and times use UTC. “Accepted by relay” means the relay took the message. “Delivered” means the other device acknowledged it.

Type a message and press **Enter**. If a message comes in while you type, continue from where you were. **Backspace** removes a character, **Ctrl+U** clears the line and **Esc** cancels. Use the numbers announced in this session for the commands below. They reset on lock.

| Command | Action |
|---|---|
| `/help` | List commands. |
| `/chats`, `/chat 2` | List chats, including Notes and groups, then open chat 2. |
| `/channels`, `/channel 3` | List channels in the open group, then open channel 3. |
| `/older`, `/latest` | Read the previous ten messages or return to the latest ten. |
| `/reply 1 Hello`, `/thread 1` | Reply to message 1 or read its group thread. |
| `/search text` | Search the current direct chat or Notes. In a group, search all chats. |
| `/requests`, `/accept 4` | List contact requests or accept request 4. |
| `/once`, `/open 5` | In a direct chat, enter a secret at the hidden prompt or open secret 5 once. |
| `/lock`, `/quit` | Lock or exit. **Ctrl+C** also exits. |

The message box commands below also work, including `/mute`, `/expire` and `/file`. Type `//help` to send the literal text `/help`. Files and offers are described in a line. Exit and run `termchat` to save them, vote or manage events.

**Privacy.** Ordinary messages and input stay in terminal scrollback even after locking or expiry. Wait for the hidden prompt after `/once` before typing a secret. Only `/open` uses a temporary screen. **Enter** or **Esc** closes it. Locking or a focus loss reported by the terminal also closes it. Terminal software and screen readers may keep their own records.

## The screen

```
 contacts                  │ alice·36335   ! not verified (Ctrl+F)
                           │
 ! alice·36335             │ alice·36335  2m
 ● bob              2      │ hi!
 ? carol·58121             │
                           │ you  now
                           │ hello ✓
                           │
                           │ › message
 + add              ≡ menu │
 ● online  you  ! no backup: Ctrl+P          ^P menu  ? keys  ^K lock  ^Q quit
```

- **Left:** contacts, the most recent chat on top. Click one, or use **↑/↓**. The number on the right counts unread messages. Drag the line between the list and the chat to resize it. In a narrow window the list hides; **↑/↓** still switch chats.
- **Right:** the chat. Messages are grouped under the sender's name and their age (`now`, `2m`, `3h`, `4d`). **PgUp/PgDn** or the mouse wheel scroll back; `↓ PgDn` shows you are not at the newest message.
- **Bottom:** where you type. Long text wraps.
- **Status bar:** `● online`, `● online via Tor` or `○ connecting…`, your nickname, and warnings. The hints on the right can be clicked.

## Marks

| Mark | Meaning |
|---|---|
| `●` | unread messages |
| `?` | a contact request you have not accepted |
| `!` | safety number not verified yet |
| `×` | blocked |
| `-` | the contact deleted their account |
| `↻` | needs a new invite (from before anonymous queues) |
| `#` | a group; the number on the right counts its members |
| `z` | the contact asks not to be disturbed (their [status](messages.md#your-status)); `~` is a chat you muted |
| `AI` | the local AI pseudo-contact, never end-to-end encrypted |
| `alice·36335` | name plus the start of the fingerprint: for unverified contacts, and whenever two names look the same |
| `…` `✓` `✗` | your message: sending, on the relay, failed |
| `▲ ♥ ☺ ◎ ☹ ✧ ▼` | reactions: like, love, laugh, wow, sad, thanks, dislike |

## Commands in the message box

Start a line with `/` to see commands. Press **Tab** to complete a command or a group member’s `@nickname`. If several match, Tab fills in their common prefix. Press it again to cycle through them. **Enter** runs the command.

| Command | Action |
|---|---|
| `/expire 1h` | Set disappearing messages for the chat or whole group (main admin only in groups). Choose `off`, `5m`, `1h`, `1d` or `1w`. |
| `/file ~/My notes.txt` | Send a document as with Ctrl+L. Type the path without quotes, even if it contains spaces. |
| `/search text` | Search this direct chat or Notes. From a group, search all chats. |
| `/mute 1d` | Mute the chat, the whole group in #general, or the current channel elsewhere. Choose `1h`, `1d`, `always` or `off`. |
| `/help` | Show the commands and their arguments. |

A slash followed by a letter starts a command. Unknown commands stay local. To send a literal slash, double it. For example, `//usr/bin` sends `/usr/bin`. A line starting with `/1` or `/ ` is ordinary text.

## Keys

| Key | Action |
|---|---|
| **Enter** | send |
| **↑ / ↓** | choose contact |
| **PgUp / PgDn** | scroll the chat |
| **Shift+↑** or **Ctrl+N** | pick a message: **Enter** answer (in a group: open its thread), **e** edit, **d** delete for both, **1**–**7** react (again to take back), **m** remind me, **P** pin (again on the pinned one to unpin), **K** add an SSH key from a verified contact ([SSH keys](ssh-keys.md)), **Space** mark, **x** delete the marked on this device, **Esc** back |
| **P** with nothing picked, or a click on the pinned bar | jump to the pinned message, opening its thread for a thread reply |
| **Ctrl+A** | add a contact from an invite |
| **Ctrl+O** | your invite: **c** copy, **p** public, **i** incognito, **r** revoke unused |
| **Ctrl+Y** | accept a request |
| **Ctrl+F** | safety number: **v** marks verified |
| **Ctrl+S** | search this chat |
| **Ctrl+T** | disappearing messages: off, 5m, 1h, 1d, 1w |
| **Ctrl+E** | no history: this chat stays in memory only |
| **Ctrl+L** / **Ctrl+G** | send a file / save the newest received file |
| **Ctrl+R** | rename the contact |
| **Ctrl+B** | block / unblock |
| **Ctrl+D** | delete the contact, or reject a request |
| **Ctrl+X** | report to the relay operator |
| **Ctrl+P** | menu: **s** settings, **f** search all chats, **q** AI settings (with **AI contacts** on), **k** keys, **m** manual, **n** what's new, **o** invite, **a** add, **d** add AI contact, **b** backup, **g** new group, **v** devices, **l** link to my main device (a new device); with a chat open, **c** its icon (the next one each time) |
| **Ctrl+K** | lock now |
| **Ctrl+Q** or **Ctrl+C** | quit |
| **?** or **F1** | the list of keys |
| **Esc** | close a window, cancel an answer or edit |

Editing what you type: **←/→**, **Home/End**, **Alt+←/→** (by word), **Ctrl+W** (delete a word), **Ctrl+U** (delete to the start).

While typing, **F2** inserts bold, **F3** italic, **F4** strikethrough, **F5** inline code, **F6** a code block, **F7** a link, **F8** a quote, **F9** a list item, and **F10** a new line. The input shows the Markdown you will send.

Pick a message with **Shift+↑** or **Ctrl+N**. **c** copies its source text. **l** shows its link addresses, **↑/↓** selects one, **PgUp/PgDn** scrolls a long address, and **Enter** copies it. Links appear in the chat as `label <address>`. Copying uses the terminal clipboard (OSC 52).

## Vim keys (optional)

Vim keys are off by default. Turn them on in the terminal settings: **Ctrl+P**, **s**, the **interface** tab, **Vim keys**. This affects only the terminal app. When they are off, every key and the **?** / **F1** help stay exactly as above.

The status line shows **NORMAL list**, **NORMAL history** or **INSERT**. The client starts in **NORMAL**. Menus and other windows keep their own keys; arrows still move in them.

| Key | Action in vim mode |
|---|---|
| **i** or **a** | enter **INSERT** without changing the text or cursor |
| **Enter** | in history, enter **INSERT**; in the contact list, open the contact or channel, or fold/expand a group header |
| **Esc** | in **INSERT**, return to **NORMAL**; in **NORMAL**, cancel or go back as before |
| **h** / **l** | choose the contact list / the history for **j** and **k** |
| **j** / **k** | move down / up in the chosen list or history |
| **gg** / **G** | first / last row or message; one **g** only waits for the second key |
| **Ctrl+D** / **Ctrl+U** | in history, half a page down / up |
| **/** | search, as `/search` without text |
| **:** | open the command line with `/`: `:mute 1d` then **Enter** is `/mute 1d` |
| **?** | the list of keys |
| **P** | jump to the pinned message |

In **INSERT** every printable key is text, including `j`, `k`, `g`, `G`, `h`, `l`, `:`, `/`, `?` and `P`. **Enter** sends or runs a command, **Tab** completes commands and names, and **F2**–**F10** insert formatting. Pasted text enters **INSERT** instead of being lost.

Picking a message (**Shift+Up**, **Ctrl+N**) switches to **NORMAL**: **j** and **k** move the pick, and the other message keys stay as they are. **r** and **e** start the answer or edit in **INSERT**. **Enter**, **i** or **a** drop the pick and enter the input; use **r** to answer. **Ctrl+D** in the list still deletes a contact or leaves a group after confirmation. A `:` command starts only in an empty input; otherwise nothing changes and the status says `input not empty`.

## Groups

A small private group of up to 32 devices (32 people with one each; fewer when members use several), by invitation only ([ADR-027](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/027-small-private-groups.md)).

- **New group:** **Ctrl+P**, then **g**, and a name. You are its main admin.
- **Invite:** in the group, **Ctrl+R** opens the members, **a** lists contacts you can invite. Any admin invites, only their own contacts, on a version that knows groups.
- **Join:** the invite comes in your chat with the admin who invited you; **Ctrl+Y** there joins.
- **In the group:** edits, deletes and reactions work as in a chat, and an answer opens the message's [thread](messages.md#threads). Each member's name has a colour of its own, the same on every device. Only the main admin sets the timer (**Ctrl+T**). Polls and events are created from the group header or **Ctrl+P**; see [Messages](messages.md#group-events).
- **Documents:** **Ctrl+L** sends one (up to 1 MiB, one at a time), **Ctrl+G** saves the newest one received, as in a chat.
- **Join code:** in **Ctrl+R** the main admin presses **g**: a one-time code anyone can paste in their usual add-contact field to join without being the admin's contact, with no confirmation asked. One join per code, at most one live code per group; it dies in a day, when the group moves and when the admin leaves or loses the role. In the code's window **c** copies it and **r** revokes it. The one who joined is an ordinary member; only the issuer and the joiner know a code was used. The joiner's linked devices follow their primary in through the main admin, still without a contact, once the admin's app is 0.85 or newer; a device they remove leaves the group with its next move.
- **Joining with a code:** paste the code into the add-contact field (**Ctrl+A**) and press **Enter**. The consent screen shows the issuer's fingerprint; the group's name appears only once you are in. Pick the nickname members will see and press **Enter**. Needs a version that knows join codes on both sides.
- **Block a member:** **Ctrl+R**, pick the member, **B**. Their new posts stay hidden in every group of yours and their private contact requests are refused; the group itself, key exchange and moderation keep working, and they are not told. **B** again lifts it. Blocking is this device's, like contact blocks.
- **Report a member:** **Ctrl+R**, pick the member, **R**. Type in your own words what they did: exactly that text goes to the operator of the relay hosting the group, who reads it. Nothing else is attached: no history, no keys, no names. The member gets blocked in your groups either way, even if the report cannot be sent.
- **Remove:** **Ctrl+R**, pick the member, **x** (main admin only). The group moves to a new queue; they read nothing from then on.
- **Moderation log:** **Ctrl+R**, then **l**. It shows the verified member, admin, moderator and pin actions this device knows, newest first; it starts when this device joins and starts anew after Clear history or a rejoin. Rows whose signer cannot be verified after a catch-up gap are marked.
- **Channels:** **Ctrl+R**, then **c**: arrows pick a channel, **Enter** opens it, **m** mutes it. The main admin also has **n** new, **e** rename, **u** and **d** to move, **x** delete. With channels the header shows the open one and the unread count of the others.
- **Admins:** up to 4, marked "main admin" and "admin" in **Ctrl+R**. There the main admin picks a member and presses **m** to make or remove an admin, or **h** to hand the group over (then **y** to stay, **l** to leave). Another admin can only invite their own contacts, and steps down with **d**. Only the main admin removes people, sets the timer and makes admins. If the main admin leaves, the admin made first takes over. Every member's app must be updated first. Make admins only of people you trust: an admin can cut a member off at the relay ([ADR-042](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/042-group-admins.md)).
- **Moderators:** in **Ctrl+R** the main admin picks an ordinary member and presses **o** to make or remove a moderator. A moderator or admin picks an ordinary member's text message and presses **d** to delete it for everyone, or picks a member and presses **t** for a timeout; the choices are exactly 1 hour, 1 day and 7 days. A removed message shows "Message removed by" and the moderator's name. A muted member's input is replaced by the local end time. The timeout is cooperative: a modified client can still write, so it is not a ban.
- **Your group profile:** **Ctrl+P**, **y** picks your own nickname and icon in this group; see [Messages](messages.md#your-group-profile).
- **Group emoji pack:** **Ctrl+P**, **j** (main admin: attach or remove one of your packs) and **x** (add the group's pack to yours) appear only for the main admin and in a group that has a pack; see [Emoji and packs](https://github.com/prophecy1345/termchat.app/blob/main/docs/emoji-packs.md#a-pack-for-a-group).
- **Leave:** **Ctrl+D**. The others are told; the chat stays with you, read-only.

A new member does not see what was said before they joined.

## Mouse

Click a contact to open it; right-click it for everything you can do with it. Drag the edge of the contact list to resize it. While the mouse is on, the terminal's own text selection needs **Shift** held while dragging (Option in some macOS terminals); or turn the mouse off in settings.

## Notification sound

In settings, **Notifications**, **Choose sound** asks for the absolute path of your own sound file; the app shows only its name. **Default sound** returns to the system sound, and **Play** checks the choice. The app stores the path, not a copy of the file, and the path is not part of a backup. Formats: macOS `.aiff`, `.aif`, `.wav`, `.mp3`, `.m4a`; Linux `.wav`, `.ogg`, `.oga`, `.flac` and sometimes `.mp3` (prefer the first four; MP3 support depends on the system's libsndfile); Windows only a local `.wav` on a drive such as `C:\`, never a network path. The file can be at most 1 MiB.
