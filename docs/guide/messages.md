---
title: "Messages in termchat.app: answers, edits, reactions, files, disappearing"
description: "Sending messages and documents in termchat.app, answering, editing, deleting and reacting, disappearing messages, chats kept in memory only, search, and what the warnings in a chat mean."
---

# Messages

Русская версия: [messages.ru.md](messages.ru.md).

## Notes to yourself

**Notes** is a chat with yourself: links to read later, addresses, drafts. It has its own row above your contacts, labelled "only on your devices". Write, edit, delete and forward notes; its menu holds only what fits a chat with yourself: **Search**, **Export**, the disappearing timer and **Clear history** (on Android also on a long press on its row). Notes cannot be answered or reacted to, and Notes itself is not renamed, muted, pinned or archived.

- **On one device nothing leaves it.** Notes stay in the encrypted state file and never go on the wire.
- **With linked devices** each note, edit and delete reaches your other devices, end-to-end encrypted, directly between them. A contact can never write into your Notes.
- A newly linked device sees notes written from then on, not older ones; a device offline for more than 14 days misses what was written meanwhile.
- **Keep it in order:** write `#tags` in a note (`#work`, `#read-later`). Over Notes a row of filters shows **All**, **Favorites**, **Links** and, once a note has a tag, **By Tags**: a list of your tags with their counts, with a cross next to it to go back to All. Tap a filter again to go back to All. Star a note to keep it in Favorites: **Star** under it on the desktop, the long-press menu on Android, **Shift+↑** then **s** in the terminal (**Ctrl+P**, **f** steps through the filters there). Tags and stars reach your other devices too. Links are never opened or previewed.
- Documents in Notes are not supported yet.

## Sending

Type and send: **Enter** in the terminal and the desktop app (**Shift+Enter** there starts a new line), **Send** on Android. A message holds up to 16 000 bytes: about 16 000 Latin or 8 000 Cyrillic characters. Pasted text is only text; it never acts as key presses.

Next to your messages: `…` (terminal) or "sending" while it goes out, one check (`✓`) once the relay has it, `✗` or "failed" with the reason. In a chat, two checks (`✓✓`) say it is on a device of theirs, and two in the theme's accent colour that they read it. Their app sends these a few seconds to half a minute later, or with its next message; a contact on 0.25 or older sends none, and groups have none. Both can be turned off in [Settings](settings.md).

If your contact is offline, the relay keeps the encrypted message for up to 14 days and hands it over when they come back.

A message you started and did not send stays in its chat as a draft: when you open another chat, lock the app or quit, and on the next start. Drafts live in the encrypted state file, never in a chat with **No history**. Editing one of your sent messages takes the place of the draft.

## Markdown formatting

Markdown works in chats, groups, Notes and reply previews. Use `**bold**`, `*italic*` or `_italic_`, `~~strikethrough~~`, and `` `inline code` ``. Put three backticks on separate lines above and below a code block. Start a line with `> ` for a quote, `- ` or `* ` for a bullet, or `1. ` for a numbered item. A backslash makes the next character literal. HTML tags and image markup appear as text.

**Diffs.** A code block that opens with ```` ```diff ```` or ```` ```patch ````, or whose first line starts with `diff --git `, shows added lines in green, removed lines in red, and `@@` hunks and file headers in their own colours. The text stays as written; the colours come from your theme.

**Save block.** A message or note with a code block gets **Save block** in its menu on the desktop and Android; in the terminal, select the message and press `b`. The file holds the text you see, tabs kept; invisible control characters are left out, and the menu says how many. It is named `block.diff` or `block.txt`, never replaces a file, and is not opened.

On desktop and Android, the pixel buttons above the input wrap a selection or insert Markdown at the cursor. In the terminal, **F2–F9** insert formatting and **F10** starts a new line. The input shows the text that will be sent. Copying a message or forwarding it keeps the Markdown source.

Write a link as `[label](address)`. The chat shows the label followed by the complete address. Click or tap it to copy the address. In the terminal, pick the message with **Ctrl+N**, press **l**, select the address with **↑/↓**, then press **Enter**. **PgUp/PgDn** scroll through a long address. Opening the copied address in another app can reveal your IP to the site. [Terminal keys](terminal.md)

Turn off **Show formatting** to see the source in the chat. Search always looks at and shows the source text. [Settings](settings.md#formatting)

## Answers, edits, deletes, reactions

Since version 0.9, between apps that both run 0.9 or newer:

- **Answer** a particular message. The answer shows the first line of what it answers; it carries a pointer, not the text, so a disappearing message still disappears on time.
- **Edit** your own message. The other side sees the new text and an "edited" mark. No history is kept, and the timer of a disappearing message does not move.
- **Delete** your own message for both of you. A line "message deleted" stays. A delete is a request: a modified app, a screenshot or a backup on the other side keeps what it kept.
- **React** with one of seven signs: like, love, laugh, wow, sad, thanks, dislike. The same one again takes it back. One reaction each per message.

How:

- **Terminal:** **Shift+↑** or **Ctrl+N** picks the newest message; **↑/↓** move. Then **Enter** answers, **e** edits, **d** deletes (after **y**), **1** to **7** react, **Esc** goes back to typing. While you answer or edit, the top of the field says so; **Esc** cancels.
- **Desktop:** right-click a message: the seven reactions on top, then **Answer**, and **Edit** and **Delete for both** on your own. The line over the field says what SEND will do; a click on it or **Esc** cancels.
- **Android:** long press a message: the reactions, **Answer** and **Copy**, and **Edit** and **Delete for both** on your own. **×** over the field cancels.

## A pinned message

One message per chat or group can be pinned: it shows as a bar above the messages, and everyone in the conversation sees the same one. Pinning again replaces it. In a group only the main admin pins and unpins; in a chat both sides can, and the latest write wins. A pin can point at a thread's reply: opening it opens the thread. If the message is deleted, expires or the history is cleared, the bar goes away; the pin itself is kept, so nothing older can come back in its place. Documents cannot be pinned yet, and Notes take no pins. A contact whose app is older than 0.60 simply sees no pins.

- **Terminal:** pick the message (**Shift+↑**, then **↑/↓**) and press **P**; **P** on the pinned message itself unpins. **P** with nothing picked, or a click on the bar, jumps to it. The help (**?**) lists the keys.
- **Desktop:** right-click a message, **Pin**; **Unpin** is there while a pin exists. A click on the bar scrolls to the message.
- **Android:** long press a message, **Pin**; **Unpin** is there while a pin exists. A tap on the bar scrolls to the message.

A contact on 0.8 or older cannot read these. Until their app says it can, yours sends them plain messages and offers no answers or reactions in that chat ("their app is older"). When you first update, contacts still on 0.8 see one "could not be decrypted" line and one "1 message lost": nothing is lost in fact.

## Threads

In a group, answers live in threads, so the group's chat stays readable. Under a message with answers the group shows "N replies" with the time of the last one; the answers themselves are in the thread, not in the chat. A direct chat has no threads: answers there stay in the chat with their quote, as before.

Answer a message in a group and its thread opens, with its own field at the bottom:

- **Terminal:** pick the message with **Shift+↑** or **Ctrl+N** and press **Enter**. The thread takes the whole window; **Esc** closes it.
- **Desktop:** **Answer** in the right-click menu, a double-click, or the replies line. The thread opens as a panel on the right; its **Close**, or **Open thread** again, closes it.
- **Android:** **Answer** in the long-press menu, or a tap on the replies line, opens the thread as a screen of its own; back leaves it.

The thread shows its first message on top, then every answer by time, oldest first. What you send there answers the first message, so the thread stays flat even when you answer someone's answer. Closing the thread keeps what you typed. The count is of all answers, not unread ones. A search in the group finds answers inside threads too.

Nothing extra goes on the wire: a thread answer is an ordinary answer. Members on 0.58 or older see every answer in the chat with its quote, as before.

If the first message is deleted, the thread stays readable and can still be answered. If it disappeared on its timer, the thread comes apart: the answers to it show up in the chat again. A document is answered in the chat, not in a thread.

## Emoji

Emoji are pixel sprites in the style of the reactions, written as `:smile:` in the text. The desktop and Android draw them in the colours of your theme; the terminal shows the text. Pick one with the smile button at the end of the formatting buttons, or **Ctrl+J** on the desktop and in the terminal. Your own packs, their file format and **Add pack**, **Forward**, **Save**, **Delete** and **Ask for pack**, and the main admin's pack for a group (**Group emoji pack** in the group menu): [Emoji and packs](https://github.com/prophecy1345/termchat.app/blob/main/docs/emoji-packs.md).

## Your group profile

In each private group you can choose a nickname and one of the fifteen icons that count only in that group. Open **Your group profile** in the group menu, type a nickname (an empty field is your roster nickname) and pick an icon or the letter, then save. Everyone in the group then sees that name and icon next to what you write, in the members list, in polls and events. Until you choose anything, nothing changes: the group shows the nickname the admin's roster copied when you joined, and the letter.

- **Terminal:** in the group **Ctrl+P**, **y**; **Tab** cycles the icon, **Enter** saves.
- **Desktop:** group menu → **Your group profile**, then **Save**.
- **Android:** group menu → **Your group profile**, then the check mark.

Names are not unique in a group. If yours matches another member's, spells a role word like "admin", or mixes look-alike Latin and Cyrillic letters, the apps add the first five digits of the member's fingerprint to both sides, so nobody passes for someone else or for a role. Roles themselves only ever come from the signed admin and moderator lists. A member who leaves keeps their last name next to what they wrote, but not the icon. New members and newly linked devices learn the current names and icons directly from the other members, end-to-end encrypted like everything else.

## Group polls

Open **New poll** in a private group, enter a question and two to ten options, and turn on **Multiple answers** to allow more than one choice. The question and options are fixed once the poll is sent.

- **Terminal:** **New poll** in the group header or **Ctrl+P**, **p**. **Tab** moves between fields, **Ctrl+A** adds an option, and **Ctrl+T** toggles multiple answers. Click **Open poll**, or pick the message with **Shift+↑** and press **v**. Click an option or press **1** to **9** or **0** for the tenth.
- **Desktop:** choose **New poll** in the group menu (⋮ in the group header), then click an option in the poll to vote.
- **Android:** open the group menu and tap **New poll**, then tap an option in the poll to vote.

Choose a selected option again to withdraw it. Each bar shows the share of voters who chose that option. Group members can open **Voters** to see who chose each option. Only the author can **Close poll**. The group's disappearing timer removes the poll and its votes together. A member using an older client will miss the poll without an alert to the author.

## Group events

Open **New event** in a private group, enter a title, start as `YYYY-MM-DD HH:MM`, an optional duration in minutes and an optional place. The time is read in the device local zone; if the system cannot say it, the apps use and mark UTC. Members answer **Going**, **Maybe** or **Can't go**; choosing the same answer again withdraws it. The chosen answer and reminder stand out as pressed. Only the author can **Change time** or **Cancel event**. **Remind me** offers **At start**, **15 min before** and **1 hour before**; pressing the chosen one again removes it. The reminder is local, moves after a time change, and goes away with cancellation, deletion or expiry. Title and place cannot be edited. Events are end-to-end encrypted like other group messages and disappear with the group timer.

## Send later

Write a message now and let it go later: in 10 minutes, 1, 3 or 8 hours, or a day. On Android long-press **Send**; in the desktop app right-click **SEND**; in the terminal type the message, then **Ctrl+P**, **u** and a number. On Android and the desktop, a **Reminders (N)** button over the field opens what waits in this chat; in the terminal it is in the same **Ctrl+P**, **u** window. There you can cancel it.

The message waits only on this device, in its encrypted state, and goes out as an ordinary message when its time comes, so the relay learns nothing in advance. It goes only while the app is unlocked (open, or in the background on Android); if it is locked then, the message goes at the next unlock. A chat without history keeps nothing for later, and turning it on drops what waited.

## Remind me

Bring a message back to mind later: in 10 minutes, 1, 3 or 8 hours, or a day. On Android long-press the message, or in the desktop app right-click it, and pick **Remind me**; in the terminal pick it (**Shift+Up**), press **m** and a number. Nothing is sent to anyone.

When the time comes, a "reminder" card or notification appears, even in a muted chat; a system notification shows no name and no text. It then waits in **Reminders** as **Reminder** until you mark it **Done**. Before that it is listed there with its time, and you can cancel it; **Show** scrolls to the message.

The reminder lives only on this device and keeps no copy of the text: it points at the message, so it goes when the message goes (deleted by its author, history cleared). A disappearing message, an older message from before answers and reactions, and a chat without history take no reminder.

On Android the app is woken for each reminder, even locked. Locked, it can only say "Reminder"; which message shows at the next unlock. The alarm comes within about ten minutes; a phone in deep sleep may hold it longer, and after the phone restarts it comes at the next unlock. The times of waiting reminders are kept in the plain app settings, so the locked app can wake for them; which chat and what are never there. Notifications must be on (**Settings → Notifications**). On desktop and in the terminal a reminder comes while the app is unlocked, else at the next unlock.

## Forward

Send a message or a received document on to another chat or group. It goes as a new message of yours, with no mark of where it came from, and follows the timer of the chat it lands in. A document can be forwarded until you save or discard it; after that it is a file on your disk, and you send it from there.

- **Terminal:** pick the message (**Shift+↑**), press **f**, choose the chat and press **Enter**.
- **Desktop:** right-click the message → **Forward**, then click the chat.
- **Android:** long press the message → **Forward**, then tap the chat.

## Documents

Files of up to 25 MiB, end-to-end encrypted like messages. Up to 1 MiB a file goes at once: 1 MiB takes under 10 seconds (about 3 minutes with a relay older than 0.34.0, and in groups). A larger one is first offered, and its bytes go only when the contact downloads it: 25 MiB takes under a minute on a fast link, to a far relay and over Tor too, as long as the link carries about 4.5 Mbit/s; several parts are on their way at once. A relay older than 0.49.0 takes each part only after the one before, so there a far relay or Tor is slower: over Tor about 6 minutes (about 2 minutes nearby with a relay older than 0.34.0, about 10 with one older than 0.30.0), and nobody gets a large file they did not ask for. Both of you need 0.29.0 or later. Files work only between accepted contacts, and in groups (there up to 1 MiB).

- **Send:** **Ctrl+L** in the terminal (type the path); in the desktop app **File**, then **Choose** for the system dialog, or drop a file on the window; the paperclip on Android. In chats and in groups alike.
- **Offered:** a file over 1 MiB first shows as "offered". **Ctrl+G** in the terminal asks for it (type `DISCARD` to decline instead); the desktop app and Android have **Download** and **Decline** under it. An offer nobody answers is dropped after 7 days.
- **Receive:** the file waits in the chat as "unsaved". **Ctrl+G** in the terminal saves the newest one into a folder you type (`~/Downloads` by default; the folder must exist), or discards it if you type `DISCARD`. The desktop app has **Save** under it (**Choose** picks the folder), Android **Save** and **Discard**.

**View an image** (desktop and Android): a received PNG, JPEG, GIF or WebP gets **View** under it while it waits unsaved. Only that click decodes it, inside termchat.app, with limits: 40 megapixels on desktop, and 16, 24 or 40 on Android depending on memory (below 3 GiB, below 6 GiB, or larger); zoom with the wheel or a pinch, Esc or back closes. On Android the decoding runs in a separate isolated process with no access to your account, keys, files or the network; if it fails, the viewer says "this image cannot be shown". A larger image stays savable. The first frame of a GIF only; nothing is cached or written to disk. Once you save or discard the file, View goes with it.

Apart from that, termchat.app never opens, previews or renders a file, and never overwrites one when saving. Files from contacts can be harmful: check before you open them. A saved file lives outside termchat.app, and wiping does not erase it.

## Disappearing messages and no history

- **Disappearing messages** (**Ctrl+T** in the terminal, the timer button next to the field in the apps): off → 5 minutes → 1 hour → 1 day → 1 week. It applies to what you send from then on, and the message disappears on both sides when its time is up. The chat title shows `⏱`.
- **No history** (**Ctrl+E** in the terminal, ⋮ → **No history** in the apps): this chat's history is never written to disk. It is gone when you lock or quit. A large document still passes through the encrypted spool folder while it arrives, and is cleared from it at the next start.

## Send once

For a Wi-Fi password, a door code or a one-time login. In a contact's chat: **Send once** in the chat menu (Android), in the right-click menu of **Send** (desktop), or `/once` (terminal). The field is masked. Up to 1024 bytes. Your chat keeps only the line **Secret sent** once the relay has it, and your other devices get nothing.

The contact sees **Secret** with **Show** (in the terminal: pick the line with Shift+Up, then Enter). The secret opens in its own window; when the window closes, or the app leaves the screen, the line becomes **Secret opened** and it cannot be opened again. **Copy** on Android marks the clipboard sensitive and clears it after 30 seconds; on the desktop the text can be selected. A secret no one opens goes after 7 days, or sooner with the chat's disappearing timer. Each of the contact's devices can open its own copy once.

A secret cannot be answered, edited, forwarded, pinned, reacted to or found by search, and it is not in exports or backups. It goes only to contacts, not to groups or Notes. Both of you need 0.81.0 or later; an older app on their side gets nothing, and you see why.

Show once is a courtesy, not a lock: whoever opens it can read it aloud, photograph the screen or run a modified app that keeps it. Until it is opened, the secret sits in the contact's state file, encrypted with their password, as every message does. A secret someone must keep belongs in a password manager.

## Pin and archive chats

Archived chats sit above the others, under their own heading; pin a chat to keep it at the top of your contacts. In the desktop app and on Android the Archived, Contacts and Groups headings fold: click or tap one to hide or show its chats. An archived chat still receives messages and counts them as unread; mute it as well to keep it quiet. In the terminal: **Ctrl+P**, then **i** pin or **z** archive, or right-click the contact; in the desktop app and on Android, the chat menu → **Pin** or **Archive**. Groups keep their own place below the chats.

## Your status

A status is a short line of text (up to 80 characters) and, if you want, **do not disturb**. It shows next to your name in your contacts' apps, after the security marks, never instead of them, and you see theirs the same way. It is off by default: turn **Status** on in Settings (next to the receipts, see [Settings](settings.md#receipts)). The setting is mutual: with it off nothing of yours is shown, you keep nothing of theirs, and turning it off while a status is set sends the contacts a reset.

- **Terminal:** **Ctrl+P**, **h**. Type the text, **Ctrl+D** switches do not disturb, **Tab** picks the end, **Enter** saves, **Ctrl+X** clears. In the list a contact asking quiet has a dim **z** before their count; your own status shows in the status bar.
- **Desktop:** the status bar at the bottom shows yours or **set status**; click it for the form. Theirs is in the list and in the chat header; a moon by the name means do not disturb.
- **Android:** ⋮ → **Set status** in the chat list. Yours shows under your nickname; theirs in the list and the chat header, with the moon for do not disturb.

Pick an end of 1 hour, 8 hours, 1 day or 1 week, or no end; after the end the status clears by itself on both sides. It goes only to contacts who know your main identity, one-to-one inside the end-to-end encryption: never to groups, Notes, AI contacts or incognito contacts. It is not instant: it rides just before the next thing you send a contact, or goes by itself within about ten minutes.

Your own **do not disturb** silences everything: no sound, notification or toast from any chat or group, mentions too. Unread counts still grow, a new contact request still alerts, and your own mark stays visible to you. For the few people who may always reach you, the contact's menu has **Notify during do not disturb**: a mark only your own device keeps, never sent anywhere, covering their direct messages.

## Mute a chat or group

**Ctrl+V** in the terminal, ⋮ → **Mute** in a chat or **Mute** in a group in the desktop app, ⋮ → **Mute** on Android: off → 1 hour → 1 day → always; each tap takes the next step, and the menu stays open until you pick. In the list a muted chat or group has a struck bell beside its name, in the terminal a dim **~** before its count. A muted chat makes no sound and no notification; its unread count still grows, and a new contact request always alerts. On Android, a wake-up that arrives while the app is locked cannot tell which chat it is for, so it still says "New message".

**Mentions:** in a group, write `@` and someone's nickname (`@ann`) to reach them even if they muted the group: their app notices its own name in the text and alerts anyway (the desktop app and Android; the terminal has no group alerts). The main admin and the other admins can write `@all` to reach everyone in a muted group; `@here` means the same “everyone”, not “who is online” — termchat has no online list. From anyone else those words are plain text. Anyone can write `@backend` to reach members with that group label (see **Mention labels** below). Mentions are plain text. The receiving app checks current labels and nicknames when it reads the message. If a nickname matches a label, both the person and the labeled members can get an alert. Do not disturb silences all group alerts.

**Mention labels:** Open **Members** to see labels such as `@backend` next to each member. Anyone in the group can mention a label. Labels give no admin or moderation rights. Only the main admin can change labels, including their own, from any of their devices. In **Members**, choose a person and select **Mention labels** (press **b** in the terminal). Enter names without `@`, separated by commas, such as `backend, design`. Choose **Save**. Clear the field and save to remove all labels from that person. A name starts with a letter or number and can also contain underscores and hyphens. The limit is 24 characters and 64 bytes. Names ignore case. Avoid current nicknames and the reserved words `all` and `here`. A group can have 16 labels and 64 assignments in total. New members may need to wait for the main admin to come online. Older apps still receive the message but may miss the alert. When someone leaves, their labels stop working. If they rejoin with the same identity, any assignments still on the list apply again.

**Channels:** A group starts with one channel, `#general`, and looks the same as before. The main admin can add channels such as `#dev` from any of their devices: open **Channels** in the group menu (in the terminal, **Ctrl+R**, then **c**) and choose **Create channel**. Once a group has a second channel, the group header shows the open channel and how many unread messages wait in the others; tap or click it to switch. Each channel keeps its own draft. The main admin can rename channels, move them up and down, and delete them. A group can have 16 channels, and a name follows the rules for mention labels. Every member reads every channel: a channel sorts the conversation, it does not limit who sees it. You can mute one channel without muting the group. When a channel is deleted, its messages stay on each device under **Former channels**, which is read-only. Every member's app must be updated first: apps older than 0.74.0 show only `#general` and none of the messages in other channels.

**Announcement channels.** The main admin can turn on **Only admins can post** when creating a channel or choosing **Rename** (press **Tab** in the terminal form). The main admin and helpers can post. Everyone can reply in threads, react, vote and respond to events. The moderator role alone does not grant posting rights. Earlier posts stay visible. `#general` stays open.

Update every device first, including the main admin’s other devices. Apps enforce this rule when they receive a post. A modified client can still send it. Older channel-aware apps show it and miss changes to the channel list while any restriction is on. Saving the list on an older main-admin device can clear all restrictions. Devices that receive a post before the setting or role change can keep different histories.

**Slow mode and speakers.** The main admin opens **Channels**, then **Rules** next to a channel (in the terminal, highlight it and press **r**). This works for `#general` too. **Slow mode** makes members wait between posts: Off, 10 s, 30 s, 1 min, 5 min, 15 min or 1 h. Messages, thread replies, files, polls and events all count. Admins and moderators are not slowed. Members see **Slow mode: one message every 30 s** above the message box, and a countdown after they post. In a channel where only admins post, the main admin can also tick **Speakers**: members who may post there as admins do, for a talk or a guest. Admins are not listed, they post anyway. A speaker who leaves the group or becomes an admin drops off.

Your own app holds slow mode when you post, so a modified client can post faster. Speakers are checked by each app that receives a post. Apps older than 0.80.0 ignore slow mode and do not show speakers' posts; the rules form says how many members may run one.

In the chat list, channels appear under the group when it has a second channel or messages from deleted channels. Select a channel to open it, or **Earlier channels** to read the combined history of deleted channels. Select the group name to collapse or expand the list. The group total includes muted channels. Groups start expanded each time you start the app.

In the terminal sidebar, use **Up/Down** to highlight a channel, **Enter** to open it and **Esc** to cancel. Use **Left/Right** to collapse or expand the group while browsing the list or when the message box is empty.

## Export a chat

Save a chat or group as a plain text file: each message with its time in UTC and who wrote it, documents as their names. **The file is not encrypted.** Anyone who can read it reads the chat, disappearing messages included, so keep it somewhere safe and delete it when you are done.

- **Terminal:** **Ctrl+P**, then **e**, and the folder (`~/Downloads` by default).
- **Desktop:** ⋮ → **Export** in a chat, or **Export** in a group, then the folder.
- **Android:** ⋮ → **Export**, then where to save it.

An existing file is never overwritten.

## Clear a chat's history

Delete every message of a chat or group on this device: **Ctrl+P**, then **w** in the terminal; ⋮ → **Clear history** in a chat or **Clear history** in a group in the desktop app; ⋮ → **Clear history** on Android. The others, and your other devices, keep theirs; what is still on its way (a message not sent yet, a document still arriving) stays. The cleared messages are wiped from the state file. This cannot be undone.

To delete only some messages on this device, pick them: in the terminal **Shift+↑**, move with **↑/↓**, **Space** marks a message, **x** deletes the marked ones (or the picked one) after **y**; in the desktop app right-click a message → **Select**, click the others, then **Delete here**; on Android long-press a message → **Select**, tap the others, then **Delete here**. The same rules hold: the others and your other devices keep them, and what is still on its way stays.

## Search

To search the open conversation: **Ctrl+S** in the terminal, ⋮ → **Search** on Android, and **Ctrl+F** (**Cmd+F** on a Mac), ⋮ → **Search** or **Search** in a group in the desktop app. Results show as you type; **Esc** or **×** closes the search.

To search everything already on this device: **Ctrl+P**, then **f** in the terminal; ⋮ → **Search all chats** in the desktop app, or **Ctrl+F** (**Cmd+F** on a Mac) with no conversation open; ⋮ → **Search all chats** in the chat list on Android. It covers contacts, groups (answers in threads too) and Notes, newest first; when there are more, only the first 50 are shown. Choosing a hit opens it and marks it briefly; a thread answer opens its thread. Closing the list discards the query and results.

Both searches look at message text and document names, never document contents. They do not find deleted messages, expired disappearing messages, or system rows. Search runs on your device only; the query and results are not saved or sent anywhere.

## Warnings in a chat

- **"⚠ N message(s) missing so far"**: something sent to you did not arrive, lost or dropped by the relay. It goes away if the message turns up later. After the colon it says why, when that is known: the relay lost this chat's queue, you were offline longer than the relay keeps messages (14 days), or the reason is unknown.
- **"⚠ N message(s) could not be read, probably a newer format"**: they arrived whole, but your version cannot show them. Update termchat.app.
- **"⚠ they restarted the conversation"**: your contact restored a backup or reinstalled. Messages sent around then may be lost; nothing else to do.
