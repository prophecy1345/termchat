# What's new

Shown inside termchat.app: Ctrl+P, n in the terminal, Settings → What's new in
the desktop app.

## 0.86.0

- **SSH keys from verified contacts.** When a verified contact sends an SSH
  public key or a server's host key, each on a line of its own, the
  terminal app (pick the message, K) and the desktop app (right-click, Add
  SSH key) offer to put it in `~/.ssh/authorized_keys` or
  `~/.ssh/known_hosts`. You see the exact line, its SHA256 fingerprint and
  the file first. A changed host key is replaced only when you press
  Replace, with the old and new fingerprints side by side. From a contact
  you have not verified, the app opens the safety number instead. See
  docs/guide/ssh-keys.md.

## 0.85.1

- **Typing on the desktop unlock screen no longer lags on Wayland.** The
  password field asked for focus on every frame, and each time the input
  method was switched off and on again. Now it asks only when it has lost
  focus.

## 0.85.0

- **Linked devices follow a code join.** After joining a group with a code,
  your other devices get the group too, through the group's main admin and
  still without a contact between you. A device linked later follows, and
  one you remove leaves the group when it next moves. The main admin needs
  this version as well; until then only your primary device is in.

## 0.84.1

- **Linked devices enter groups after a code join.** Once someone had
  joined a group with a code, the main admin no longer let anyone's new
  linked devices into that group, their own included, and could not make
  the first helper admin. Both work again.

## 0.84.0

- **Joining a group with a one-time code.** The group's main admin presses
  **g** in the terminal's members list, **Group code** in the desktop or
  Android one: a code anyone can paste in their usual add-contact field to
  join without being the admin's contact, with no confirmation asked. One
  join per code, at most one live code per group; it dies in a day, when
  the group moves and when the admin leaves or loses the role. The one who
  joined is an ordinary member; only the issuer and the joiner know a code
  was used. For now only the joiner's primary device enters: their other
  devices do not get the group yet, and the app says so after the join.
- **Block and report group members.** In the members list, beside a member:
  **B** / **Block** hides their new posts in every group of yours and
  refuses their private contact requests, while the group itself keeps
  working and they are not told. **R** / **Report** sends exactly the text
  you type to the operator of the relay hosting the group — nothing else is
  attached, no history, no keys, no names — and blocks them even if the
  report cannot be sent. As with contact blocks, this is the one device's.
- **Android: an Update button.** When a newer version is out, **What's new**
  opens Google Play, F-Droid or the releases page, wherever the app came
  from. Installs from Google Play no longer show the note on the chat list:
  Play updates by itself, often hours after the release.

## 0.83.1

- **Channels reach members after an update.** A channel created while a
  member's app was too old to show it now reaches that member once the app
  updates, without waiting for the next channel change.

## 0.83.0

- **Android: app icon and panic wipe.** In **Settings → Security**, **App
  icon** shows termchat.app on the home screen as **Calculator** or
  **Notes**, and notifications take that name as their title. Android's app
  list and the top of each notification still say termchat.app. **Panic
  wipe** erases the phone when you hold the chat list title for 3 seconds,
  without a question and without telling your contacts; letting go earlier
  cancels. Both are off until you turn them on.

## 0.82.0

- **Three looks to pick from.** In the desktop app **Settings → Appearance →
  Look**, on Android **Settings → Look**: **synth** (as before), **plain**
  without effects and with softer corners, or **2000s** with grey window
  chrome, white fields and raised buttons, in the spirit of the instant
  messengers of that time. The look changes no layout, and nothing changes
  until you pick one.
- **Screen readers in the terminal.** Run `termchat --plain`: each new
  message appears on its own line with its time before the text, nothing is
  redrawn. `/chats` picks a chat, `/help` lists the commands, and a secret
  sent once opens in its own window that leaves nothing in the scrollback.

## 0.81.1

- Desktop: a secret's line ("Secret sent", "Secret" with **Show**) showed
  as an empty bubble. Fixed.
- `termchat recv` and bots built on it no longer get the word "Secret" for
  a secret sent once; the secret itself never reached them.
- Guide: a one-hour SSH certificate after a yes in termchat, with
  `termchat ask` and `ssh-keygen -s`.

## 0.81.0

- **Send once.** For a Wi-Fi password, a door code or a one-time login: in a
  contact's chat choose **Send once** (chat menu on Android, right-click on
  **Send** on the desktop, `/once` in the terminal). The field is masked, up
  to 1024 bytes. Your chat keeps only "Secret sent" once the relay has it,
  and your other devices get nothing. The contact taps **Show** (Enter on the
  picked line in the terminal) and reads it in its own window; when it
  closes, the line becomes "Secret opened". It cannot be answered,
  forwarded, searched or exported, and an unopened one goes after 7 days.
  Both of you need 0.81.0; an older app on their side gets nothing.
- Pasting code into the terminal's message box keeps its tabs.
- Android: the slow-mode line also shows above the answer box in a thread.

## 0.80.0

- **Slow mode and speakers in group channels.** The main admin opens
  **Channels**, then **Rules** next to a channel (`r` in the terminal),
  `#general` included. **Slow mode** makes members wait 10 s to 1 h between
  posts; admins and moderators are not slowed. Members see "Slow mode: one
  message every 30 s" above the message box and a countdown after they post.
  In a channel where only admins post, the main admin can pick **Speakers**:
  members who post there like admins, for a talk or a guest. Apps older than
  0.80.0 ignore slow mode and do not show speakers' posts; the form says how
  many members may still run one.
- **AI features stay out of sight until you want them.** AI menus, the AI
  settings tab and **Add AI contact** appear only after **AI contacts** is
  turned on in the settings, or once an AI contact exists.
- Every app's channel list marks channels where only admins
  post.
- Security fixes from the audit of 2026-12-14:
  - The command line checks that the daemon socket belongs to you before it
    sends any message, file or request through it.
  - A huge `--timeout` or `--wait` is refused instead of stopping the
    daemon.
  - Android: wiping the account, including with the duress password, also
    clears its notifications, alarms and settings held in memory.
  - An incognito identity made for an introduction that nobody used goes
    away after 7 days, and at most 5 wait at once.
  - The relay refuses oversized group messages that no app sends.
  - The AI bot script follows no redirects, takes only `https://` (or
    `http://` on the same machine) and checks who owns its key file.
  - Passwords and secrets passed from the Android app are wiped from memory
    after use.

## 0.79.0

- **Announcement channels.** The main admin can turn on **Only admins can
  post** when creating or renaming a channel (Tab in the terminal form). The
  main admin and helpers post there; everyone else reads, replies in
  threads, reacts and votes. Instead of the input field they see one line:
  "Only admins can post. Reply in a thread." The moderation log records
  every change of the setting. Update every member's app first: older apps
  still show the posts but miss later changes to the channel list.
- Edits and deletes are no longer lost when the disk fails to save them:
  the change is undone and the error shown, instead of a silent success
  that a restart would undo.
- A message sent for later in a muted group waits until the mute ends
  instead of being dropped.
- A note deleted on one device stays deleted when another device edits or
  stars it at the same time; a note that failed to reach a linked device is
  sent again.
- Changing an AI contact's address turns its pending messages for later into
  unsent messages, so nothing goes to the new address unasked.
- A vote no longer removes an edit waiting in the group queue before it.
- Reminders keep the author of their message; Android cancels the right
  message for later when two fall in the same second.
- Android: the channel form keeps what you typed when a save is refused, and
  the channel buttons wrap instead of hiding **Delete** off screen.
- Search over all chats builds snippets only for the results it shows.

## 0.78.0

- **Optional vim keys in the terminal.** The interface setting adds
  Normal/Insert modes with `hjkl`, `gg`/`G`, half-page scrolling, `/` for
  search and `:` for the existing input commands. Picking a message switches
  to Normal, and `r` or `e` on it goes straight to typing the answer or edit.
  It is off by default; off, the keys and help look exactly as before.
- **Sign and verify in public.** `termchat sign` signs a text or, with
  `--detached`, any file up to 1 MiB with your main identity; `termchat
  verify` checks it offline and `--contacts` names the contact who signed.
  A published signature shows your public key and cannot be revoked. The
  daemon signs for other commands only with `--allow-sign`.
- A mistyped terminal input command keeps its text in the field, so a
  message like `/etc/hosts is wrong` is not lost; send it with `//`. Tab
  adds the space after a command that takes an argument.

## 0.77.0

- **Diffs in colour.** A code block marked `diff` or `patch`, or one that
  starts with `diff --git`, shows added lines in green, removed lines in red,
  and hunks and file headers in their own colours, in all three apps.
- **Save block.** A message or note with a code block can save it to a file:
  **Save block** in the menu on the desktop and Android, `b` on a selected
  message in the terminal. The file holds the text you see, tabs kept;
  hidden control characters are left out and counted. Nothing is replaced
  or opened.
- **Commands in the terminal input.** `/expire 1h`, `/file PATH`,
  `/search TEXT`, `/mute 1d` and `/help` do what the menu does. Tab completes
  a command or an `@name`. A mistyped command is not sent; to send text that
  starts with `/`, type `//`.
- **A clearer `termchat --help`.** Commands come in groups with one line
  each, in colour at a terminal. `termchat help COMMAND` shows its options
  and examples, an argument error takes two lines, and a mistyped command
  suggests the nearest one instead of opening the app.

## 0.76.0

- **Unread count in your status bar.** `termchat unread` prints how many
  unread messages wait in chats, groups and channels that are not muted. It
  asks the running `termchat daemon`, needs no password and shows only the
  number, no names. `--format tmux` prints `3 unread` and nothing at zero;
  `--format waybar` prints the JSON Waybar expects. The guide has recipes for
  tmux, Zellij, Waybar and Neovim.
- **The desktop badge skips muted channels.** The count on the tray icon and
  the dock now leaves out channels you muted, as the chat list does.
- `termchat --help` prints the usage instead of opening the app.

## 0.75.2

- **Channels sit under their group on Android.** In the chat list, channel
  names now start just right of the group icon, like files in a folder,
  instead of far to the right. The channel you opened last is no longer
  highlighted after you go back to the chat list.
- **Channels reach your other devices after an update.** When one of your
  devices updated to a version with channels, your other device, if you are
  the group's main admin, did not send it the channels made in the meantime.
  It now does. A device that already missed them gets the list with the next
  change to the channels.

## 0.75.1

- **Channels line up under their group.** In the desktop app, channel names
  now start on the left under the group name with a small indent, like files
  in a folder, and the unread count sits at the right edge of the row.

## 0.75.0

- **Channels in the chat list.** A group with channels now lists them under
  its name in the chat list, each with its own unread count, so you can see
  where the new messages are and open that channel directly. Select the group
  name to collapse or expand the list; it starts expanded. A group with only
  `#general` looks as before. In the terminal, Up/Down highlight a channel,
  Enter opens it and Left/Right collapse or expand the group.

## 0.74.1

- **Vote and RSVP alerts know their channel.** A vote in a poll or an answer
  to an event from `#dev` now alerts you while `#general` is open, as a
  message from `#dev` does.
- **A typed `#` in a channel name works.** Creating or renaming a channel as
  `#weekend` no longer fails with "invalid or duplicate channel names"; the
  name is stored as `weekend`.
- **Android: where to update.** The update notice in What's new points to
  Google Play or the APK on the releases page.

## 0.74.0

- **Channels in a group.** A group starts with `#general` and looks as
  before. The main admin can add up to 16 channels such as `#dev` from
  Channels in the group menu (Ctrl+R, then c in the terminal). The group
  header shows the open channel and the unread count in the others; each
  channel keeps its own draft and can be muted on its own. A reply lands in
  its parent's channel. A deleted channel's messages stay read-only under
  Former channels. Every member reads every channel. The channel travels
  inside the group's encryption, in the same message as the post. Everyone
  in the group needs 0.74.0: older apps show only `#general`.
- **Group messages no longer go missing for one member in a burst.** The
  relay paced each member's copy of a group message a second time and could
  skip it while the sender saw it accepted. It now paces a group once.
- **Fixes from an internal review:** a group document could show Sent with
  a chunk missing; a message held for later could vanish after a restart or
  read "in 1m" for ever; the terminal could edit the wrong message when an
  older one expired; removing an AI key or sending a document could report
  success when the save failed; messages held while you were timed out now
  go when the timeout ends.

## 0.73.0

- **Mention labels in a group.** The main admin can give members labels
  such as `backend` or `design` in Members (Mention labels; b in the
  terminal). Anyone in the group can then write `@backend` to reach just
  those people, even if they muted the group. Do not disturb still silences
  it. Labels are shared inside the group's encryption; the relay sees only
  ciphertext. Up to 16 labels and 64 assignments per group.

## 0.72.0

- **@all in a group.** The main admin and the other admins can write `@all`
  (or `@here`, which means the same: everyone, not who is online) to reach
  every member, even those who muted the group. From anyone else the word
  is plain text. Do not disturb still silences it.
- **Mentions are no longer missed** when several group messages arrive at
  once: each message decides its own alert.

## 0.71.1

- **Groups work again after restoring a backup.** Your group messages failed
  with "could not encrypt the group message"; they now go out, and the ones
  that failed are sent again. Other members' apps hand you their keys again
  when you first write after the restore, so their messages become readable
  too. Members on 0.71.0 or older do that only when their own key changes.

## 0.71.0

- **Search all chats.** Find a word across contacts, groups (answers in
  threads too) and Notes at once, newest first: Ctrl+P, then f in the
  terminal; ⋮ → Search all chats in the desktop app, or Ctrl+F (Cmd+F on a
  Mac) with no conversation open; ⋮ → Search all chats in the chat list on
  Android. Choosing a hit opens its conversation at that message. Search
  runs on your device only; the query and results are not saved or sent.
  Upper and lower case do not matter; accents do.
- **Search inside a conversation finds documents by name** in every app.
  Document contents are never searched.

## 0.70.2

Security fixes from an audit.

- **A backup no longer opens what you write after restoring it.** A restored
  account, the move to the phone-bound format on Android, and a password
  change on the desktop and in the terminal now give your saved state a new
  data key. An old backup or an old copy of the files, even with its
  password, cannot read anything saved afterwards. Your documents and the
  duress password keep working.
- **Android: phone-bound state now turns on at the first unlock after your
  first backup**, not right after the backup: the new key needs your
  password.
- **Android: a backup is added to the duress wipe list before it is
  written**, so a crash in between cannot leave a copy the wipe misses.
- **Android: a failed restore no longer loses the old state.**
- **Tor bridges: lyrebird is updated to 0.10.1** with fixes in the Snowflake
  transport's network libraries.
- **Relay: every incoming frame counts against the limits**, including
  malformed ones and pings.

## 0.70.1

- The encryption library (vodozemac) is updated to 0.12.0. Nothing changes
  in how the app looks or works; your saved state and sessions carry over.

## 0.70.0

- **Android: received images are decoded in a separate isolated process.**
  When you tap **View**, the picture is decoded in a process of its own
  that has no access to your account, keys, files or the network. A bug in
  the image decoder can crash only that process; the viewer then shows
  "this image cannot be shown" and the app keeps running. The first image
  after a pause may take a moment longer to open.
- **Android 8.1 or newer is now required.** Phones on Android 8.0 keep the
  version they have but no longer get updates.

## 0.69.0

- **Android: the saved state is bound to the phone.** After your first
  backup, the encrypted state is additionally locked by a key in the
  phone's hardware key store (Android Keystore), so a copy of the app's
  files does not open without that phone. Backups stay portable and
  protected by their password alone. If the phone ever loses that key, the
  lock screen offers **Restore** from your backup.

## 0.68.0

- **A group emoji pack.** The main admin of a private group can attach one
  of their emoji packs from the group menu (**Group emoji pack**). Everyone
  in the group then sees its sprites in that group's messages, and the
  group's picker has a tab for it. It is drawn without anyone installing it,
  only inside that group, and is erased when you leave; **Add to my packs**
  copies it into your own. A group without a pack looks as before, and
  only the main admin sees the menu item.
- A deleted message's document is no longer lost when saving the state
  fails: the file stays until the save succeeds.
- Clearing your status reaches your contacts even when the app closes
  right after: it counts as sent only once the relay has it.
- When the main admin role moves while a pin change is still unsent, a
  restart no longer leaves the old pin on that device.
- `termchat watch` no longer sends a false outage alert when a heartbeat
  arrives just as the timer runs out.

## 0.67.1

- "A message could not be decrypted" no longer appears when nothing is
  missing. When the network dropped just as a message was confirmed to the
  relay, the relay sent it again, and the second copy could not be read
  (an encrypted message opens only once). Such repeats are now recognised
  and confirmed quietly; real failures still show.

## 0.67.0

- Statuses: with **Status** on in Settings (off by default), **Set status**
  shows your contacts a short line and, if you want, a do-not-disturb mark,
  end-to-end encrypted and one-to-one only; you see theirs the same way,
  after the security marks in the list and the chat. Do not disturb
  silences every chat and group for you, mentions too, while a contact
  marked **Notify during do not disturb** still reaches you. It ends by
  itself after the time you pick, or never.

## 0.66.1

- Android: very large images are refused before decoding on phones with less
  memory (16 or 24 megapixels instead of 40), and admitted images need less
  memory because two pixel copies are gone. The file can still be saved.

## 0.66.0

- Groups: choose your own nickname and one of the fifteen icons in each
  private group with **Your group profile** in the group menu. Everyone in
  the group sees them in the feed, the members list, polls and events; an
  empty nickname is the roster one, the letter is no icon. Names that
  collide, spell a role word or mix look-alike scripts show five fingerprint
  digits on both sides. New members and newly linked devices learn the
  current profiles end-to-end encrypted when they join.
- Chats and groups: the missing-messages line says why, when it can: the
  relay lost the chat's queue, you were offline longer than the relay keeps
  messages (14 days), or the reason is unknown. Messages that arrived whole
  but come in a newer format are counted apart, with a hint to update.
- Events: the card lays out its answers and buttons in rows on every
  client; Change time on Android starts from the current time and refuses
  dates that do not exist. A local time the clocks skip is refused, and one
  they pass twice asks for an offset such as +02:00.
- Fixes from two reviews of 0.65.0: a restore that fails keeps the old
  state; a reminder of a message whose timer ran out no longer rings, and
  deleting an event removes its reminders; a report confirms the block, not
  that the operator keeps the report; the relay stores a group message for
  all readers in one transaction and warns when others can read its
  database; partly received documents are never written through a link.

## 0.65.0

- Events: the chosen answer and reminder show as pressed in the terminal,
  desktop and Android apps; pressing the chosen reminder again removes it.
  Buttons in one's own event read left to right on the desktop.
- Reminders and messages sent later wait behind one Reminders button over
  the input on the desktop and Android, in a window with Cancel, Done and
  Show, so many of them no longer crowd the chat.
- Desktop: reaction sprites under a message are no longer cut off on
  standard-density screens.

## 0.64.0

- Groups: members can create end-to-end encrypted events with Going, Maybe
  and Can't go answers. The author can move or cancel the time, and each
  device can keep one local reminder at the start, 15 minutes or 1 hour
  before it.

## 0.63.1

- Groups: a muted member can still delete their own messages while an edit,
  reaction or vote waits for the timeout to end, and what waited goes out as
  soon as they are unmuted. A removal or mute that arrives before the admin
  list naming its moderator now waits for that list instead of being lost.
- Android: the Mute durations stand in a column, so the dialog fits a
  narrow phone.

## 0.63.0

- Groups: the main admin can make ordinary members moderators. Moderators
  and admins can remove ordinary members' text messages for everyone and
  mute ordinary members for 1 hour, 1 day or 7 days; removals name the
  moderator, and the muted member's input shows the local end time. The
  timeout is cooperative, not a cryptographic ban.

## 0.62.1

- Fixes from the code audit of 2026-12-07: a wipe finds every registered
  backup, Clear history keeps nothing half-done when saving fails, a pin made
  during a write error still reaches the group, Android acts on the right
  group message when two share an id, the moderation log keeps quick pins,
  later removals and namesakes apart, Android forgets a pending share on
  wipe and checks a picked backup without reading it all, a custom sound
  plays on Windows PowerShell, and the relay forgets refused addresses.
- Desktop: no stray gap in the empty Moderation log text.

## 0.62.0

- Groups: a local Moderation log in the terminal, desktop and Android apps
  shows verified member, admin and pin actions, newest first. It is never
  sent or included in backups, starts when this device joins, and follows
  Clear history, leaving and rejoining.

## 0.61.0

- Desktop and terminal: a custom notification sound file can be chosen
  in Settings; Default sound returns to the system sound and Play checks
  the choice. Only the file name is shown; the path is not part of a backup.
- Android: Notification sound in Settings opens the system sound choice
  for the messages channel.

## 0.60.1

- Desktop and Android: the pinned message's menu offers Unpin instead
  of Pin. A right click (desktop) or a long press (Android) on the pin
  bar opens the pinned message's menu.

## 0.60.0

- One pinned message in a chat or a group (in a group only the main admin
  pins): it shows as a bar over the messages in the terminal, desktop and
  Android apps; activating it jumps to the message, opening its thread for
  a thread reply. Pinning again replaces it; deleting or expiring the
  message hides the bar. Contacts on older versions simply see no pins.

## 0.59.7

- Relay: behind the Docker Compose setup, each client has its own
  limits again. Since 0.59.5 all of them shared Caddy's address. New
  flag `--trust-proxy-from <IP>` names a proxy that is not on the same
  machine; update `deploy/docker-compose.yml` and run
  `docker compose up -d`.

## 0.59.6

- Android: downloading a document, starring a note and asking for an
  emoji pack act on the message you tapped even if an older one just
  disappeared; cancelling a message for later never cancels another.
- Desktop: Edit in the thread panel puts the text in the thread's own
  field; Esc or a click on "Editing" cancels.

## 0.59.5

- In a group, a quote and a thread stay with the message they answered:
  a member who reuses another message's id can no longer take them over
  once the original is gone. A quote that was unclear when it arrived
  shows as gone.
- Relay: `--trust-proxy` now trusts `X-Forwarded-For` only from a proxy
  on the same machine.

## 0.59.4

- Desktop: the thread panel shows messages as the group does: names,
  formatting, reactions and the right-click menu.
- Android opens long group chats with many answers faster.
- The relay spends less time on its 10-minute upkeep.

## 0.59.3

- A thread has a field of its own: what you type there no longer shows
  up in the group's field, and the group's text no longer in the thread.
  In the terminal, Esc out of a thread used to leave its text where Enter
  sent it to the whole group.
- Desktop: the thread panel has its own formatting buttons and emoji,
  its field and SEND sit at the bottom, and opening a thread puts the
  cursor there.
- Android: formatting buttons and emoji in a thread, and answers there no
  longer repeat the first message as a quote.
- A message that disappears on its timer now leaves the Android screen at
  once, even in a quiet chat, and a thread whose first message is gone
  closes.
- Android: a reaction lands on the message you tapped even if an older
  one just disappeared; a half-typed thread answer goes when the app
  locks or is wiped.
- A message the disk could not save is not sent, and a message for later
  that came due during a save failure waits for the next try instead of
  vanishing.
- Terminal: Esc out of an edit in a thread no longer turns the group's
  text into that edit.

## 0.59.1

- Threads are now for groups only, and they keep the group's chat clean:
  answers to a message move into its thread, and the chat shows only
  "N replies" under the message. **Answer** in a group opens the thread.
  Direct chats have no threads again: answers stay in the chat with their
  quote. Members on older versions still see every answer in the chat.

## 0.59.0

- Threads: a message with answers shows "N replies" and the time of the
  last one; open it to read every answer in one flat list. In the terminal
  pick the message and press **t** (**Esc** closes), on the desktop use
  **Open thread** or the replies line (a panel on the right), on Android
  tap the replies line. What you send there answers the thread's first
  message, so contacts on older versions see an ordinary answer. Nothing
  changes on the wire.

## 0.58.4

- Relay: a send no longer recounts its queue; each queue keeps its count
  and size, so full queues do not slow down everyone else. The relay's
  database moves to version 5 on its first start.

## 0.58.3

- A password or duress password change that could not be saved no longer
  takes effect later: the old one stays, as the error says.
- A backup can no longer be written over the app's own data file, where
  the next save erased it.
- Android: a wrong, huge file picked as an emoji pack is refused without
  reading it all into memory.
- The guide's links to the emoji pack format work again on the site.

## 0.58.2

- Four built-in emoji are redrawn so you can tell what they are: thinking,
  clap, broken heart and party.
- Desktop: scroll bars no longer cover messages or the emoji picker; they
  have their own column.

## 0.58.1

- Android: emoji in messages are drawn again, the picker closes after you
  choose one, and the extra line over the field is gone.

## 0.58.0

- Emoji picker on the desktop and Android: a tab for the built-in set and
  one for each installed pack, named after the pack. A long name is cut to
  eight characters with "…"; the full name shows on hover.
- Android: the emoji button has the colour of the formatting buttons, and
  a tap outside the picker closes it.

## 0.57.1

- The emoji picker floats over the smile button, five sprites in a row
  with a scroll, and no longer blocks the chat on the desktop and Android.
- Terminal: the emoji list scrolls with the cursor past the 14th line.
- The emoji pack guide shows how to make, check and add your own pack.

## 0.57.0

- Pixel emoji in the style of the reactions: 50 built-in sprites, written
  as `:smile:` in a message. The desktop and Android draw them in the colours
  of your theme; the terminal shows the text. Ctrl+J or the smile button
  over the field.
- Your own emoji packs: a small text file that travels as an ordinary
  encrypted document and installs only when you press Add pack. Forward,
  Save and Delete in the emoji settings; Ask for pack on a message that
  uses a pack you do not have; `termchat pack check` to test a file. No
  catalogue, no downloads, nothing installed by itself.

## 0.56.0

- The relay limits incoming data in bytes, per connection and per address,
  and closes a connection that keeps writing to queues that do not exist.
  A reconnect no longer starts a fresh budget. Over Tor only the
  per-connection limit applies.
- Editing an AI contact to another host or port is a new provider: the
  stored key is removed and its memory cleared, so the new server never
  gets the old key or conversation. A new model or path keeps both.
- AI chat: an answer stays with its own question when another one waits;
  Clear memory also cancels what is still queued; locking ends requests in
  flight; a confirmed file never goes to a changed address; edits there are
  no longer kept for sending; Android shows an answer at once in an open
  chat.
- A wipe overwrites large files piece by piece and goes on past a file it
  cannot erase; when it fails late, the state is not written back.
- Android: the backup reminder goes only once the copy is where you chose,
  and a wipe deletes a backup only if the file there is still that backup.
- Tor: Arti 0.49 (Arti 2.9.0) with its security fixes.

## 0.55.1

- Desktop: buttons in every dialog sit on the right, the main action
  rightmost and Close always in the bottom right corner. Settings keeps
  one height for all tabs, so Close no longer jumps between them.
- The AI chat's input says "Message to the AI".

## 0.55.0

- Files in an AI chat: attach a UTF-8 text file up to 256 KiB or a PNG,
  JPEG, WebP or GIF image up to 10 MiB, or forward one there. Each file asks
  first, naming the AI contact, its host and the exact form that goes out.
  Images are drawn again without their metadata (no location from a photo)
  and their file names never reach the provider. The file is not stored:
  the chat keeps only a line with its name and size. PDF is not supported.

## 0.54.0

- AI contacts, off until you add one: Add → AI contact on the desktop,
  Settings → AI on Android, Ctrl+P then d in the terminal. Each talks to an
  OpenAI-compatible address you choose, such as a local Ollama, OpenRouter
  or Gemini, with its own model, key and memory; up to eight. The chat says
  in one line that it is an AI, not end-to-end encrypted, and where the text
  goes. Only what you type or forward there leaves the device; keys never
  go into backups or to linked devices.

## 0.53.0

- Restore asks for the backup's password before anything is replaced. The
  right password opens the backup at once; a wrong one leaves the previous
  state untouched. After a restore the backup's passwords are the device's.
- Backups can carry their own optional duress password. It cannot be the
  backup's password; typing it while restoring erases the state and the
  selected backup. Older backups, and backups written with the field empty,
  have no such password.
- Polls: Voters shows each option beside the people who chose it, each name
  in its colour from the group chat, in the terminal, desktop and Android.
- Desktop: Voters, poll options and Close poll answer clicks again. The
  group's actions moved into one ⋮ menu, like a chat's, and both menus are
  grouped into sections, with what loses something last, in red.
- Desktop: the tray icon is plain white (on macOS it follows the menu bar).
  The app now asks macOS for badges too, so the Dock shows the unread count;
  if notifications were allowed before, turn on badges in System Settings →
  Notifications → termchat.app.

## 0.52.1

- Desktop: a poll shows its question again when formatting is on, and
  each option is one clickable row with a square, the count and a thin
  share line.

## 0.52.0

- Desktop: a tray icon on macOS, Windows and Linux desktops with a
  StatusNotifier tray. A dot marks unread messages. The icon opens the app
  and its menu offers **Open** and **Quit**. **Keep running in the tray when
  the window is closed** is off by default and works on macOS, Windows and
  X11 when the tray is available.

## 0.51.0

- Private groups can create encrypted polls with up to ten options in the
  terminal, desktop app and Android. Choose one or several answers, see the
  tally and open **Voters** to see who chose each option (ADR-057).

## 0.50.0

- Tor: one person can no longer stop everyone else over Tor from making
  invites, adding contacts or linking devices. Once the relay's shared
  budget for new addresses is spent, the app solves a small puzzle,
  about a second on a phone, instead of waiting up to an hour (ADR-056).
  Needs the relay at 0.50.0. Groups still wait as before.
- Relay: `--max-queue-gib` sets how much disk all queues may take
  (10 GiB by default), and fresh queues share a 2 GiB pool of their own,
  so filling the relay with new queues fills only that (ADR-055).
  `--puzzle-effort` sets the puzzle's cost (1 to 16, default 6).

## 0.49.0

- Documents: large files go several times faster over Tor and to a far
  relay. Several parts are now on their way at once instead of one
  (ADR-054); the relay keeps them in order. Needs the relay at 0.49.0.

## 0.48.3

- Android: chats stay responsive while the app prepares or opens a large
  attachment, even on slow storage. A pending send stops if the recipient
  disappears or the account is wiped.

## 0.48.2

0.48.0 and 0.48.1 were built but not published; their changes are here.

- Android: a document sent in the background can no longer reach another
  contact when the chat list changes meanwhile.
- Battery and storage: incoming messages are saved together, at most once
  a second, instead of the whole state after each one (ADR-053); the
  relay hears they arrived with the next save. A burst of
  messages no longer writes the phone's storage over and over. After a
  crash, up to a second of messages arrives again.
- Secrets: a secret answer kept by an earlier version loses its value when
  the app opens, and a secret answer to a contact on a very old app is not
  copied to your other devices either (ADR-051).
- Documents: a lost last acknowledgement is resent even after the history
  was cleared, in a chat without history, or after the update from 0.47.
- Android: saving and sending large documents no longer freezes the app,
  a tap in the Share dialog sends once, and a newer share replaces a
  slower earlier one.
- Fixes: a message cancelled while the disk was full stays planned and
  you are told; a backup save never removes another file beside it.
- Relay: a group message with no member queue is refused; an upgrade an
  older relay left halfway finishes; cleanup goes in small steps.

## 0.47.0

- Documents: when the app stopped right after a large document arrived,
  before the relay took the last acknowledgement, the sender kept its copy
  and could not send you another document for up to a week. The
  acknowledgement now goes again on the next start (ADR-043, note of
  2026-11-30).
- Android: picking, sharing and saving documents no longer freeze the app
  while a cloud provider loads the file. A group stops reading a picked file
  at its 1 MiB limit instead of reading up to 25 MiB first.
- Relay: the cleanup every ten minutes deletes old messages in small
  batches, so sends no longer wait for it after a long downtime.
- Release builds: macOS is compared against the build that ships, and a
  release takes about 17 minutes again.

## 0.46.0

- Terminal: a secret answer is never kept, not even one that comes too late.
  Any app stores a received `secret CODE VALUE` as "secret received"; the
  daemon hands the value to a waiting `ask-secret` only (ADR-051, amendment
  1). An answer after the timeout, after a daemon restart or to a question
  already answered gets a short reply saying why the value was not used.
- Relay: a group message that no member's queue could take is refused, so
  `send --group` tries again instead of reporting success. A database
  upgrade stopped halfway no longer keeps the relay from starting.
- Saving a backup to `backup.tc` no longer removes a file named
  `backup.tmp` beside it.
- A message to send later, or a reminder, that could not be saved is not
  planned and you are told so, instead of vanishing at the next start.
- Documents: a refused part stops only the document it belongs to, not an
  earlier offer to the same contact.

## 0.45.0

- Relay: `termchat-relay --metrics-listen 127.0.0.1:9464` serves relay-wide
  numbers for Prometheus: connections, queues online, bytes waiting, envelopes
  accepted and errors by code (ADR-052). Off by default, loopback only, no
  queue IDs or addresses. The self-host guide says how to scrape it and why
  to keep the data briefly.
- Groups: an invite reaches all of a person's devices or none. When the relay
  refuses a reader for one of them, the invite waits for nobody: you are told,
  and you can invite them again. Before, a refused reader left them "invited"
  for good with no invite sent.
- Terminal: "delete for both" works in groups again.

## 0.44.0

- Terminal: `termchat ask-secret alice "staging DB password?"` asks a
  verified contact for a secret and prints the answer's value to stdout,
  for a script to use (ADR-051). The value is taken only with the
  question's one-time code, and the daemon keeps it nowhere.
- Android: under such a question, **Send secret** takes the value in a
  hidden field. Any app sends a secret answer to the contact's main
  device only, with no copy to your other devices, and keeps just
  "secret sent" once it is out.
- Release builds: macOS is now built twice and compared byte for byte,
  as Linux and Android already were.

## 0.43.0

- Terminal: `termchat mcp --phone-after 5m` asks a coding agent's question
  on the computer first, as a yes or no dialog in the agent's window, and
  sends it to your phone only if nobody answers there in that time. The
  first answer wins; the other place is told (ADR-049, amendment 1). Needs
  a client that can show such dialogs, such as Claude Code in a terminal.
- Guide: a Claude Code hook that sends a short line to your phone when a
  permission prompt has waited for minutes.

## 0.42.2

- Groups: when two admins change a group at the same moment, the change
  that reached the group first wins, and the other admin's change is made
  again on top. Before, the group split for good: a timer could silently
  not apply, and a new member could miss messages. A second change waits a
  moment until the first is through.
- Groups: a group holds at most 32 devices, linked ones included, and the
  apps now say so. Before, a group past that could not finish removing a
  member, and the removed member kept reading.

## 0.42.1

- Relay: an invite queue charges large envelopes by size (ADR-050). A
  flood of 64 KiB junk filled a public invite's queue in about 15
  seconds; it now takes about 23 minutes, as with small messages.
  Contact requests are unaffected.

## 0.42.0

- Android: a question from `termchat ask` or `termchat mcp` shows Yes and
  No buttons. One tap answers; no more typing the 16-character code.

## 0.41.0

- Terminal: `termchat mcp`, a pager for coding agents (ADR-049). Claude
  Code, Codex and other agents can tell you on your phone that a task is
  done, or ask a yes or no question and wait for your answer. Messages go
  to one contact, or to your own Notes, set once in the config line. The
  agent cannot read your messages. See the scripting guide.

## 0.40.6

- Viewing a very large photo needs less than half the memory it did
  (about 160 MB instead of up to 485 MB at the 40-megapixel limit), so
  phones with less memory can open it.
- Terminal: the alert receiver remembers at most 1000 alert texts for
  counting repeats, instead of every text of the last day.

## 0.40.5

- A group message larger than any app sends (64 KiB) is refused. Before,
  a member could pad one out by hand and give every member four times the
  traffic (review 2026-11-29b, ADR-043 note).
- Site: Astro 7.4.13.

## 0.40.4

- The formatting buttons (bold, code, quote and the rest) work the same
  in every app, emoji included: one implementation in the engine.
- Android: the leave-group warning says who runs the group after you
  whenever you are its main admin, as on the desktop and in the
  terminal.
- Less repeated code between the desktop, the terminal and Android:
  reactions, timers, mute and short times come from the engine (PLAN L.2).

## 0.40.3

- Deleting, editing, answering or forwarding a message always acts on
  the one you picked. Before, if an older disappearing message ran out
  while the question was open, the action could hit the message next to
  it, and "delete for both" could delete another of yours.
- Terminal: m on a disappearing message and e on a document say why
  they do nothing.
- Android: Renew says the public invite is new only when it is; a
  shared file shows its size as the chat does.
- Desktop: a wrong word in the wipe dialog says so, and a search in
  Notes says "Nothing found" when the filter hides every hit.
- The daemon's socket is never reachable before it is private.
- Less code in every app, the same behaviour (PLAN L.1).

## 0.40.2

- Introductions no longer answer by themselves. When a contact asked you
  to meet someone you already know, your app told them so at once; a
  changed app could use that to learn whom you know, or that an
  incognito identity is yours. Now such a request waits like any other
  and sends nothing back; only an answer you give yourself goes out
  (ADR-045 amendment 1).
- A contact can leave at most 5 introductions waiting with you, of
  either kind; introductions and large documents come from a contact's
  main device only.
- In a group, a document that reuses the id of an earlier one is
  refused, so Save, View and Discard always act on the one you picked.
- Desktop: the save dialog of a group document no longer copies the
  whole file every frame.

## 0.40.1

- Security fix, please update: one message with a note nested inside
  itself thousands of times closed the app, and again at every start,
  until the message expired on the relay after 14 days. Anyone who could
  write to you could send it: a contact, a group member, or someone with
  your invite. It is now refused while it is read (ADR-046 amendment 4).
  Nothing was read or changed; it only stopped the app.
- The nightly fuzzing now reaches the largest message sizes.

## 0.40.0

- Remind me: bring a message back later, in 10 minutes to a day. Remind
  me in its menu on desktop and Android, m on a picked message in the
  terminal. It waits over the input until you dismiss it, rings even in
  a muted chat, and keeps no copy of the text: it goes with the message.
  Android wakes for each reminder, locked or not.
- Documents arrive much faster: the receiver saves once a second instead
  of after every part, and tells the relay it has them only after that
  save (ADR-047 amendment). A stop in between costs a second of parts
  again, nothing more.
- Turning on "no history" drops messages waiting to go later; before,
  they were saved.
- Messages waiting to go later are no longer lost if the app stops while
  several are due.
- `termchat recv --save-dir` that could not write a document offers it
  again on the next run, also through the daemon.
- The daemon lets go of a `recv --follow` reader that stopped reading,
  instead of holding its messages in memory without end.
- Long group histories: expired messages are pruned only when some
  expire, and every app counts reactions once per screen.
- Relay: per-queue limits are forgotten once at rest, so memory no longer
  grows with every queue ever used.
- The website dates a release as soon as it is public.
- macOS install script: a failed upgrade keeps the installed app.

## 0.39.0

- Contact icons: mark a contact, a group or Notes with one of 15 line
  drawings instead of its letter: a person, code, a branch, a server,
  a heart, a key and others. Icon in its menu on desktop and Android,
  Ctrl+P, c in the terminal (two characters there). The icon stays on
  this device: the contact never learns it, and your other devices
  keep their own.
- Settings in tabs: Appearance, Notifications, Contacts and devices,
  Security on desktop; Appearance, Notifications, Security, About on
  Android. A dot on the tab says there is no backup yet.
- Android: Notes with no messages no longer shows "20785d" beside it.

## 0.38.0

- Markdown in messages, groups and Notes: **bold**, *italic*,
  ~~strikethrough~~, `code`, code blocks, quotes, lists and
  `[label](address)` links (ADR-048). One parser in the engine reads it
  for all three apps; HTML, images and headings stay plain text.
- A link shows its full address next to the label. Clicking or tapping
  it copies the address; termchat.app never opens it. In the terminal,
  pick the message and press l.
- Formatting buttons above the input on desktop and Android; F2 to F10
  in the terminal.
- Copy a whole message: c on a picked message in the terminal, Copy
  text in the desktop menu.
- Settings: Show formatting (on by default) shows the source text
  instead.
- Recipients on older versions see the source text, which reads fine
  as it is.

## 0.37.2

- Desktop: a note on the status line, such as an error, goes after 6
  seconds and when you open another chat, instead of staying until
  something else replaced it.

## 0.37.1

- A linked device no longer refuses to write to a contact who updated
  after it was linked ("their app knows no second devices yet"). Your
  main device now passes a contact's newer version to your other
  devices, and once after updating catches up the ones already behind
  (ADR-028, amendment of 2026-11-26). Update the main device; the
  contact need not.

## 0.37.0

- Mentions in groups: write @ and someone's nickname to reach them even
  if they muted the group. Their own app recognizes its name in the
  text; nothing new is sent.
- Android: Connect the open chat at once now shows its new state when
  tapped. It changed before too, but the screen kept saying off.

## 0.36.1

- Android: a chat with a message waiting to go later crashed the app on
  open. Fixed; the waiting message itself was kept and still goes.

## 0.36.0

- Send later: write a message now and let it go in 10 minutes, 1, 3 or
  8 hours or a day. Long-press Send on Android, right-click SEND in the
  desktop app, Ctrl+P then u in the terminal. It waits only on this
  device, encrypted, and can be cancelled until it goes.
- Unpicking the last picked message now ends picking, instead of
  leaving Delete here and Cancel on screen.

## 0.35.0

- Pick several messages and delete them on this device: in the terminal
  Shift+Up, then Space marks and x deletes; in the desktop app and on
  Android, Select in a message's menu, then Delete here. The others and
  your other devices keep them; what is still on its way stays.
- Android: a long message no longer fills the screen while you type it.
  The field stops at 6 lines and scrolls inside, level with the buttons.
- Terminal: the colour theme now colours the whole screen, not only the
  input and the text.
- Alerts: termchat hook --quiet 22:00-08:00 (UTC) holds alerts at night
  except firing ones with severity critical or page, and sends the rest
  as one summary per route when the quiet hours end.

## 0.34.1

- A message that arrives while the disk cannot save it is no longer
  lost: the relay keeps it until a save works.
- Large documents go on after the connection drops or either app
  restarts, instead of stalling.
- Saving, opening or discarding a document acts on that document even
  when older messages expired meanwhile.
- Backups no longer carry group history, drafts or unsent messages.
- Restore refuses a file that is not a termchat.app backup.
- A new chat or identity gets its address once the relay's rate limit
  allows, instead of never until a reconnect.
- Documents save the state once per round of chunks instead of once per
  chunk: faster with a long history.
- Terminal: recv through the daemon fails when a document cannot be
  written, and keeps it in the app; send fails when the message expired
  before the relay took it.
- Release: the Linux programs and the Android app published are the ones
  built twice with equal bytes, now on ARM Linux too.

## 0.34.0

- Notes filters (ADR-046, amendment 3): tap a filter again to go back to
  All. Tags moved into one By Tags drop-down, shown once a note has a tag,
  with a cross to clear it. Untagged is gone.
- Documents go much faster (ADR-047): 1 MiB in under 10 seconds instead
  of about 3 minutes, 25 MiB in under a minute instead of about 2, once
  your relay is 0.34.0 or later. Encryption does not change; the relay
  paces document chunks apart from text, at up to 10 a second.

## 0.33.2

- Notes written while your other device was not updated yet now reach it
  once it is (ADR-046, amendment 2): up to the 30 newest written since it
  was linked, with their stars. Notes lost on 0.33.0 and 0.33.1 before
  this do not come back.
- A deleted note disappears instead of leaving "message deleted".

## 0.33.1

- Notes menus fit a chat with yourself: Search, Export, the disappearing
  timer and Clear history, also on a long press on its row on Android. A
  note offers Delete instead of Delete for both, and no answer or
  reactions. In the terminal, s stars a picked note.

## 0.33.0

- Notes (ADR-046): a chat with yourself for links, drafts and reminders.
  On one device nothing leaves it. With linked devices each note, edit,
  delete and star goes to your other devices, and only to them. Devices
  see notes written after they were linked. Documents in Notes come later.
- Keep Notes in order: write `#tags` in a note, then filter by All,
  Untagged, Favorites, Links or a tag. Star a note to keep it in
  Favorites. Nothing fetches a link's page.
- Notes has its own row above the contacts in every app.
- Builds: the Tor bridge helper falls back to the module source when the
  Go proxy fails.

## 0.32.0

- Introduce two of your contacts (ADR-045): in the chat with Bob pick
  Introduce, then Carol. Carol is asked first and can allow, allow from a
  new incognito identity, or decline; only then does Bob get her invite,
  and he decides whether to add her. Carol's app accepts him by itself.
  The new contact starts not verified: compare your safety number. Nobody
  passes on a queue or a key of their own, and nobody can be reached
  without saying yes. Everyone needs 0.32.0.

## 0.31.0

- Incognito invite: the apps say a new identity is being made and clear
  that line once its invite opens; on Android the button waits meanwhile
  instead of seeming to do nothing.
- `termchat hook`: the same alert on the same route within 10 minutes is
  counted instead of sent again; the next one sent says how many repeats
  were held back.
- `deploy/cli.Dockerfile`: a 15 MB image of the command-line client for a
  Compose sidecar or a Kubernetes CronJob.

## 0.30.0

- View a received image on the desktop and Android (ADR-044). A PNG,
  JPEG, GIF or WebP waiting unsaved gets View; only that click decodes it,
  inside termchat.app with limits, never through a system decoder. Zoom
  with the wheel or a pinch. No thumbnails in the chat, nothing written to
  disk, the first frame of a GIF only. The terminal shows no images.
- Large documents are about five times faster: 25 MiB in about 2 minutes.
  The relay now paces parts of a large document apart from text
  (ADR-043, amendment 1).
- An offer nobody has answered yet no longer holds back the next file to
  the same contact.
- A file's actions sit in one row right under it, and buttons and menu
  items no longer end in "…".

## 0.29.0

- Documents up to 25 MiB (ADR-043). Above 1 MiB the contact first gets an
  offer and the bytes go only after they choose to download it, so nobody
  gets a large file they did not want. 25 MiB takes about 10 minutes.
  Both of you need 0.29.0, and the relay too. Not in groups yet: there the
  limit stays 1 MiB.

## 0.28.1

Fixes from the fourth internal security review (review 2026-11d,
ADR-042 amendment 4):

- Groups: an admin who stepped down or handed the group over can no
  longer slip a queue token of their choice to an admin; a helper can no
  longer freeze a group with the last roster number, list a member twice,
  or drop other members' linked devices; a member can no longer pass on
  another member's session key as their own and hide that member's
  messages.
- Android: a share from another app can no longer point at termchat.app's
  own private files.
- `termchat hook` logs no path for a request without the token; the AI
  bot refuses a key file others can read and a remote plain-http API.

## 0.28.0

- A muted chat or group shows a struck bell beside its name in the list
  (a dim ~ before its count in the terminal). On Android, Mute keeps its
  menu open: each tap takes the next span, so any span can be picked.
- Clear a chat's or group's history on this device: Ctrl+P, w in the
  terminal, Clear history in the desktop and Android menus. The others
  and your other devices keep theirs; what is still on its way stays.
- `termchat systemd-unit CONTACT` (or `--group NAME`) prints a unit for
  `OnFailure=` that tells them "backup.service failed on myserver".

## 0.27.0

- Several admins in a group: the main admin makes up to three more, who
  invite their own contacts and can step down. Only the main admin
  removes people, sets the timer and makes admins; nobody can remove the
  main admin, who hands the group over or leaves, and then the admin made
  first takes over. Each change is checked by every member against the
  list in force, and a removed admin's key opens nothing once the group
  moves (ADR-042). Every member needs this version first.
- A member whose place in a group the relay no longer knows is told so:
  an admin may have cut them off at the relay.

## 0.26.0

- Delivered and read: two checks when your message is on a device of
  theirs, two in the accent colour when they read it. Read receipts are
  off by default and mutual: off, you neither send nor see them; delivery
  receipts can be turned off too. Receipts wait a random few seconds, or
  go with your next message, so their timing tells the relay less; never
  in groups, never to a contact request (ADR-041). Contacts see them once
  they update too.
- Android: long press a chat or group in the list for its menu, without
  opening it.
- macOS desktop: the "New message" notification comes with the app's own
  icon instead of Script Editor's.

## 0.25.0

- `termchat hook` takes webhooks from Alertmanager, Grafana, Uptime Kuma,
  Gatus or anything that can POST, and passes each alert on as an
  encrypted message to a verified contact or a private group, with a
  token, fixed routes and limits (ADR-039).
- `termchat page` pages a verified contact until someone answers
  `ack CODE`, passes the page to the next person after a while, and tells
  everyone who acknowledged it or that it resolved; `termchat resolve`
  closes it. A webhook route can page: a firing alert opens a page, the
  resolved one closes it (ADR-040).
- Android: share text or a file from another app into a chat.
- Desktop: Cmd+K (Ctrl+K) goes to a chat by name, F1 lists the keys, and
  the unread count shows on the Dock icon or in the window title.

## 0.24.1

- Tor (Arti) 2.8.0, with fixes for several low-severity security issues;
  the Tor Project asks every arti-client user to update.

## 0.24.0

- Without Tor, chats connect at once after you unlock, instead of one by
  one over 30 seconds: the relay sees one IP address for all of them
  anyway (ADR-038).
- A chat or group whose connection is not up yet says "connecting…" in
  its header, so a message that has not arrived yet is not a mystery.
- New setting, off by default: Connect the open chat at once. With Tor,
  the chat you open skips the wait after unlock; the relay may then see
  which chat you opened.
- New theme, thoroughbred: heritage gold and polo green, in every app.
- Security updates: url 2.5.9 (RUSTSEC-2026-0592, a stack overflow on
  nested `blob:` URLs) and rustls-webpki 0.103.17, the certificate checks
  for the relay's TLS.

## 0.23.0

- Compare safety numbers with a QR code: the desktop app and Android show
  it next to the digits, the terminal draws it (q in the Ctrl+F window),
  and Android scans the code on the other screen (ADR-037).
- Drafts stay with their chat when you switch chats or lock, encrypted
  like the rest.
- Mute a chat or group for an hour, a day or always; unread still counts.
- Pin and archive chats. Archived chats sit above the others under their
  own heading; in the desktop app and on Android each section folds.
- Forward a message or a received document to another chat or group,
  with no mark of where it came from.
- Export a chat or group to a plain text file, on an explicit command and
  with a warning that the file is not encrypted.
- The desktop app searches the open chat and can show a system
  notification that says only "New message", as on Android.
- The apps draw their own fine pixel icons instead of emoji and system
  glyphs.

## 0.22.0

- `termchat send CONTACT --expires 5m` sends one direct message with a timer
  of its own, from 10 seconds to 7 days, for a secret that should not stay
  in either chat.
- A queued message now keeps the timer it was written with, even if the
  chat's timer changes before it goes out.

## 0.21.0

- `termchat run -- COMMAND` runs a command and then sends one report to a
  contact or private group: exit status, duration, host and the last lines
  of output, with `--failures-only` for quiet successes (ADR-035).

## 0.20.2

- The `termchat watch` alert counts in whole minutes when it can, as in
  "backup-box has been silent for 15 minutes".

## 0.20.1

- `termchat ask` accepts a reply regardless of letter case and spaces at
  the ends, so `Yes CODE ` from a phone keyboard counts (ADR-034).
- `termchat watch send --every` takes at least 10 seconds and
  `watch monitor --after` at least 30.

## 0.20.0

- Scripts can list private groups, send text, and receive new texts and
  replies by group name or ID, directly or through the daemon (ADR-033).
- Group queue moves stop old-session sends and hold new text until the
  new queue and encryption session are ready.

## 0.19.0

- `termchat ask` lets scripts wait for an approval from a verified contact
  using an encrypted direct message (ADR-032, Linux and macOS).

## 0.18.0

- `termchat watch` sends an encrypted heartbeat from a server to a second
  host. The watcher messages a verified contact if the server goes silent
  (ADR-031, Linux and macOS).
- Android: What's new wraps release notes to the available screen width.

## 0.17.3

- Groups: your own devices no longer show in a group's invite list; they
  join your groups by themselves.
- Groups: while a member uses a version before 0.17, a group stays on its
  members' main devices. Once they update, the devices kept out now join;
  before, they never did.
- The status line no longer keeps saying "confirmed: linking finishes when
  the other screen agrees" after the device is linked.

## 0.17.2

0.17.1 was tagged but never released; 0.17.2 has everything below.

- Linking a device: the main device waits until the new one can show the
  fingerprint too (through Tor its answer takes up to half a minute), so
  both screens show it together and "The same" is not pressed alone. The
  new device no longer hides its fingerprint window behind a note.
- Android: a note said in a chat no longer stays over the chat list after
  you go back.

## 0.17.1

- Relay: once all queues together reach the relay's cap, it still takes
  messages for small queues and refuses only large ones, so a relay filled
  on purpose keeps carrying everyone else's messages (ADR-030).
- Android: the attach button is a paperclip drawn like the timer's
  envelope, instead of the coloured emoji.

## 0.17.0

The rest of the security fixes from the third source review (ADR-030).
After updating, link your other devices to your main one again: erase each linked device (wipe, MOVED) and link it from the first screen. The main device keeps its history.

- Each device signs that it joins your identity, and every device list is
  checked for it: a list can no longer name a key whose holder did not
  agree. Lists from earlier versions are dropped on the first unlock.
- Copies of what you send go to your other devices with the chat they are
  for, and land nowhere else.
- Groups show "N message(s) missing so far", as chats do, when the relay
  withholds or loses group messages.
- Contacts on versions before 0.17 hear only your main device until they
  update.

## 0.16.1

Security fixes from the third source review (review-2026-11c, ADR-030):

- A contact could plant a contact with someone else's fingerprint, or
  erase your sessions with another contact, through a device list naming
  a key that is not theirs. Such lists are now refused, and a key known
  only from a list never counts as a contact.
- A relay address from a contact (a group invite, or with Tor on) could
  make your state file refuse the right password. Addresses are checked
  when they arrive, and a relay that cannot be reached never stops
  unlocking.
- A group member who is not the admin could remove another member.
- A contact could point your app at a service on your own computer.
- Group members could fill your contact-request slots; the relay's report
  journal could be filled by reconnecting.
- The threat model now says what a contact's own relay learns without Tor,
  that the group admin holds the readers' tokens, and that groups do not
  show missing messages yet.

## 0.16.0

- Link a new device from its first screen (ADR-028): choose a password
  and link instead of creating an identity, no nickname to make up. The
  link code shows as soon as the relay is reached. Terminal: Ctrl+L;
  desktop: Link to my main device instead; Android: Link to my main
  device.
- Contacts you make after linking a device now reach it too. Before, only
  the contacts from the moment of the link did.
- A contact's first message to your new device no longer gets lost while
  their app sets up a session with it.
- Linked devices no longer ask for a backup: back up the main device; a
  lost linked one is removed and another linked.
- Android: the disappearing timer is a crumbling envelope, and a tap says
  what the timer became.

## 0.15.3

- A command, Ctrl+Q in the terminal, closing the desktop window or
  stopping `termchat daemon` now waits until the relay took what was just
  sent (up to `--timeout`, or 5 s on quit). Before, a contact request
  accepted right before quitting could stay unanswered for good, and the
  other side could see a false "1 message(s) missing".

## 0.15.2

- Desktop: Send a file has Choose… for the system's Open dialog, and a
  file dropped on the window opens the send dialog with it. Save has
  Choose… for the folder. The path fields stay for the keyboard.
- A file macOS keeps only in iCloud now says to download it in Finder
  first, instead of "Resource deadlock avoided".

## 0.15.1

0.15.0 was tagged but never released: in the terminal, Ctrl+L and Ctrl+G
did nothing in a group. 0.15.1 has the fix and everything below.

- Documents in groups (ADR-027): send one into a group as into a chat,
  up to 1 MiB and one at a time; every member gets it and saves it by
  hand, never opened. Terminal: Ctrl+L and Ctrl+G in the group; the
  file button on the desktop, 📎 on Android.
- `termchat daemon`: a command it turns away now says why, instead of
  "Broken pipe".

## 0.14.0

For scripts and servers (ADR-029, Linux and macOS):

- `termchat daemon` keeps a server identity open. While it runs, `send`,
  `send-file`, `recv`, `contacts`, `invite` and `add` go through it: no
  password per command, an answer within a second instead of a new
  connection (10-30 s over Tor), and several commands at once. A bot
  can now answer "status" from your phone. See Scripts and servers in
  the guide for a systemd unit.
- The daemon listens only on a socket in the state folder and lets in
  only its own user. While it runs it holds the password in memory:
  give it a server identity, never your main one.
- `send` no longer reports a message as sent too early when older
  messages in a chat with a timer disappear while it waits.

## 0.13.0

- Groups on every device (ADR-028): accept an invite on one device and
  the others join too; a device linked later joins by itself, and a
  removed one leaves. Each device reads and writes there; your
  messages from one show on the others. New groups are made on the main
  device. A group with a member on an app before 0.12 keeps to main
  devices.
- Documents reach every device of a contact; your other devices show
  that you sent one, without the file.
- Linked devices meet each other through the main one, so with three or
  four devices what you send shows on all of them.
- A new colour theme, vice-sunset: hot pink and orange on night purple.
- Your contact's new device no longer warns that they "restarted the
  conversation".

## 0.12.0

One identity on up to four devices (ADR-028).

- Link a new device to your main one with a link code: Ctrl+P, l in the
  terminal, Settings, Link to my main device on the desktop, the menu on
  Android. Add it on the main device under Devices, by pasting or
  scanning the code. Both screens show the identity's fingerprint;
  nothing goes further until you confirm it is the same on both.
- Each device has keys of its own; your fingerprint does not change.
  Contacts write to every device, and what you send from one appears on
  the others. Your contacts move to the new device; history does not.
- The main device names devices ("phone", "laptop") and removes a lost
  one. Labels stay on your own devices; contacts see only how many you
  have.
- For now groups stay on the main device, documents reach a contact's
  main device only, and with three or four devices a linked one's copies
  reach the main device but not the other linked ones.
- Contacts on an app before 0.12 hear only your main device.
- Groups: an invite taken while the group moved to a new queue left the
  member in the old one, unable to read; it now moves them.

## 0.11.1

- Groups: inviting a contact right after accepting their request said
  "their app is older" until they had answered. The invite now waits a
  moment and goes as soon as their app says it knows groups.

## 0.11.0

- Groups: each member's name has a colour of its own, taken from their
  key: the same on every device and in every theme.
- Groups: a new member's messages could stay unreadable for someone in
  the group for good. Their key could come before the admin's new member
  list and was dropped; it now waits for the list.

## 0.10.0

Small private groups (ADR-027).

- Up to 32 people. The one who makes a group is its admin: only they
  invite their own contacts and remove members. There are no links that
  anyone can use and no search: nobody can find a group.
- Megolm from vodozemac, the group ratchet Matrix uses, with keys shared
  over Olm one to one. A new member reads nothing said before they
  joined; a removed one nothing after: the group moves to a new queue and
  everyone starts a new session.
- Answers, edits, deletes and reactions as in a chat; reactions show how
  many chose each one. The admin sets the disappearing timer for all.
- Members who are not each other's contacts can still read each other:
  the admin signs the member list. Compare safety numbers to be sure.
- The relay sees a group queue and how many read it: a group's size is
  visible to its operator. It cannot read the name, the members or the
  messages.
- Terminal: Ctrl+P, g for a new group; in a group Ctrl+R shows the
  members. Desktop: + New above the groups; double-click a message to
  answer it. Android: New group in the menu.
- Groups carry text only for now, no documents.
- Desktop: text fields in dialogs were invisible against the window;
  they show now.

## 0.9.2

- Documentation: a user guide at termchat.app/docs, in English and
  Russian, with every step checked. The manual in the terminal client
  (Ctrl+P, m) shows the same guide.
- Terminal: a message with several lines keeps them, and the quote over
  an answer shows its first line. They were joined into one.
- macOS: the desktop app has a rounded Dock icon like other apps, not a
  full square.
- The wipe dialog says the relay deletes your queues; "forgets your key"
  was left over from before anonymous queues.

## 0.9.1

- Answers, edits, deletes and reactions now work when the two of you
  updated at different times. If one side reached 0.9.0 while the other
  was still on 0.8, the chat stayed without them on one phone and had
  them only for one's own messages on the other. The app that updated
  first needs 0.9.1; the chat mends itself at the next connection
  (ADR-026).

## 0.9.0

Answers, edits, deletes and reactions (ADR-025).

- Answer a particular message. The answer points at it and shows its first
  line; it never copies the text, so a disappearing message still goes on
  time.
- Edit or delete your own messages for both of you. Edits keep the timer;
  no history is kept. A delete is a request: a copy or screenshot the other
  side made stays.
- React with one of seven signs, drawn by termchat.app as arcade sprites:
  like, love, laugh, wow, sad, thanks, dislike.
- Terminal: Shift+Up or Ctrl+N picks a message; Enter answers, e edits,
  d deletes, 1 to 7 react. Desktop: right-click a message. Android: long
  press.
- `termchat recv --json` prints edits, deletes and reactions as events,
  and `id` and `reply_to` with each message.
- Contacts still on 0.8 see one "could not be decrypted" line and one
  "1 message lost" when your app first says what it reads. Nothing is
  lost. Answers and reactions work in a chat once both sides run 0.9.
- From now on a newer kind of message is skipped quietly by older apps.
- `termchat invite` waits until its keys are on the relay, so the first
  `termchat add` from it no longer times out.

## 0.8.2

- Desktop: buttons, text fields, drop-down lists and check boxes are
  readable in light themes. They used to stay dark grey with dark text.

## 0.8.1

- Android: accepting a contact request now answers them at once. Since
  0.7.0 the answer went out only after the app was locked and unlocked.
- A contact who takes a fresh invite right away no longer gets stuck when
  the relay has no key for them yet: the app asks again 15 s later.
- A contact deleted and added again no longer hangs.

## 0.8.0

Scripts and servers can now write to you (ADR-024).

- `termchat init`, `invite`, `add`, `contacts`, `send`, `send-file` and
  `recv` run without the screen, so a cron job, a CI run or the end of a
  long command can send you an end-to-end encrypted message, or read your
  answer. See "Scripts and servers" in the user guide (termchat.app/docs).
- Give each server an identity of its own: its password sits on that
  server. It cannot accept requests; you make the link from your app.

## 0.7.1

- A contact who deleted you, or moved to a new device, and adds your
  invite again now learns your name. Before, they saw only the
  fingerprint, and your first answer could go to a queue that was gone.

## 0.7.0

The relay no longer knows who talks to whom (ADR-023). This release
breaks with every earlier one: read this before you update.

- The relay knows anonymous queues, not people. It stores no keys and
  learns no senders: anyone who has a queue's address can write to it,
  and only the address's owner can read it. Each contact gets a queue of
  their own and, with Tor, its own circuit.
- **Every contact must exchange invites again.** Old contacts show "needs
  a new invite". Ask them for one, or send yours: the chat, its history
  and the contact's name stay. Old invites no longer work.
- Blocking a contact deletes their queue: they cannot put a single byte
  in it. Unblocking makes a new one.
- Reports still reach the relay operator, but the relay cannot ban
  anyone any more: it does not know who wrote.
- A contact on another relay can be added.
- Settings → security → connections: one connection for all contacts
  uses less battery, but lets the relay see your queues together. Off by
  default.
- The setting for requests without an invite code is gone: invites
  without a code no longer work, so such requests are always dropped.
- The relay still sees when each queue is written to and read; timing can
  link queues. Without Tor, your IP address links your connections.
- Relay operators: the upgrade erases the old database. `--host` is no
  longer needed. Clients older than 0.7.0 are told to update.

## 0.6.3

More fixes from the second source review (ADR-022).

- Android: without "stay connected", a backgrounded app now locks when the
  lock time is up, also when Android has frozen it. Before, it held its
  keys until you came back. The lock may come a few minutes late.
- Relay: logins of one key are limited (30 at once, then one a minute),
  the report journal stops growing at 10 MiB, and a slow reader holds less
  memory. Operators should update.

## 0.6.2

Fixes from a second source review of the code (not an independent audit;
the findings are in `docs/security/review-2026-11b.md`).

- Android: coming back to the app after the lock time has passed locks it
  at once. Before, the chats could show for a few seconds, and a touch in
  that time kept the app unlocked.
- Terminal and desktop: time asleep counts toward the idle lock, and a key
  pressed after the time is up locks the app instead of extending it.
- An onion relay address is used only through Tor, never through plain DNS
  (ADR-004).
- A deleted contact can no longer be brought back as a contact request by
  a relay that floods the list of sessions already seen (ADR-019).
- Relay: a WebSocket frame larger than 64 KiB is refused before it is read
  into memory. Operators should update.
- The note of a contact request is no longer shown.

## 0.6.1

- Android: the first message after the phone has slept arrives within
  a second or two of its notification, not 10-15 s later under Tor. The
  relay keeps the sleeping phone's connection open and wakes the phone
  with a push; the app reads the message already waiting on that
  connection instead of connecting again (ADR-012). Operators should
  update the relay; with an older relay the app waits 5 s more.
- Android: the "New message" notification goes away when you come back to
  the unlocked app, also when the chat was already open.

## 0.6.0

- **Choose when the app locks itself** (ADR-021): after 1, 5, 15 or 30
  minutes without input, in all three apps. The default stays 5 minutes,
  and there is no "never". Terminal: Settings, security tab. Desktop:
  Settings, "Lock after". Android: Settings, under "Stay connected". A
  longer time gives whoever finds the device unlocked more time to read.

## 0.5.7

- Relay: a message to someone who had just received everything waiting
  for them no longer stays on the relay until their next reconnect. It
  showed as messages that went missing and arrived later, on every
  client, since 0.5.3. Operators should update; the apps are unchanged.

## 0.5.6

- Android: a message no longer waits on the relay after its notification.
  The relay had closed the connection, but the phone did not hear it and
  kept waiting on it; the message came only with the next one. A wake-up
  now always connects again (ADR-012).
- Android: with "stay connected" on, coming back to the app no longer asks
  for the password within seconds when the screen was not touched first.
- Android: the app no longer crashes when it locks with a chat open. The
  crash, too, ended in the password prompt.

## 0.5.5

- Desktop: SEND sits above File and the timer and is as wide as the two;
  together they span the message field's height, and the field takes the
  rest of the row. The timer button keeps one
  width whatever it shows, and the field no longer shows a scroll bar on
  hover.

## 0.5.4

- A message that went missing no longer fills the chat with warnings. One
  "⚠ N message(s) missing" line stays per chat, changes with the count and
  disappears once the message turns up.
- A message or file chunk the relay refuses for now (sending too fast, a full
  queue) is sent again as it was, so it no longer goes missing on the other
  side. A chunk refused for good now fails its file instead of being lost
  without a word (ADR-020).
- Android: when a notification wakes the app or it comes on screen, it
  reconnects at once. Before, a message could arrive up to a minute and a half
  after its notification (ADR-012).
- Desktop: the message field is three lines tall, wraps long text and scrolls
  the rest. Enter sends, Shift+Enter starts a new line.

## 0.5.3

0.5.2 was tagged but never released: its build failed. 0.5.3 is the same
code with the release build fixed.

Fixes from a source review of the code (not an independent audit; the
findings are in `docs/security/review-2026-11.md`).

- A relay can no longer deliver a message a second time. This was possible
  for messages written before the other side's first reply, when the session
  had started on the fallback key (ADR-019).
- The fallback key is now replaced after 7 days on your device's own clock,
  whatever the relay reports (ADR-019).
- A received document is saved under a safe name: never as a hidden file, and
  on Windows never as a device or a stream of another file.
- Message text and document bytes are wiped from memory when the app locks or
  a message disappears.
- The client refuses relay frames larger than the protocol allows.
- A backup's temporary file is never written through a link someone planted.
- Relay: a queue is delivered in pages, so a client that logs in and does not
  read cannot make the relay hold whole queues in memory; push wake-ups in
  flight are capped. Operators should update.

## 0.5.1

- The desktop app shows What's new formatted (headings, lists, bold, code)
  instead of raw Markdown.

## 0.5.0

- **termchat.app in a window** for macOS, Linux and Windows (ADR-018), for
  those who prefer a window to a terminal. Same account, same encryption,
  same relay; the look of the Android app with the site's synthwave touches.
  Contacts and requests, chats with bubbles, disappearing messages, invites
  with a QR code for the phone, the safety number, documents, backup and
  restore, passwords and the duress password, Tor and bridges, wipe.
- Install: `curl -fsSL https://raw.githubusercontent.com/prophecy1345/termchat/main/scripts/install.sh | TERMCHAT_GUI=1 sh`
  (macOS, Linux), `brew install prophecy1345/tap/termchat-gui`, or on Windows
  `$env:TERMCHAT_GUI = 1; irm https://raw.githubusercontent.com/prophecy1345/termchat/main/scripts/install.ps1 | iex`.
  It is not signed with a paid certificate; installed these ways it opens
  without a warning. See the README for a browser download.
- A window shows more to the rest of the computer than a terminal:
  screenshots and screen recording see it, and the text passes through the
  window system and the graphics driver.
- The terminal client and the app share the account but not at the same
  time: whichever opens second says termchat.app is already open.

## 0.4.1

- **Security update:** vodozemac 0.11.2 for RUSTSEC-2026-0445 and -0451.
  Versions 0.11.0 and 0.11.1 of the encryption library kept more copies of
  session secrets in memory, for longer, than intended. Nothing changes on the
  wire, so your contacts do not need to update at the same time.
- The terminal client no longer starts twice on the same account: it says
  "termchat is already open in another window". Two copies would overwrite
  each other's saved state.

## 0.4.0

- **Documents** (ADR-017). Send a file of up to 1 MiB, end-to-end encrypted
  like a message: **Ctrl+L** in the terminal, the paperclip on Android. Save a
  received one with **Ctrl+G** (or Save on Android, through the system dialog),
  or discard it. termchat never opens, previews or renders a file, and never
  overwrites one on save. Files from contacts can be harmful: check them before
  you open them.
- 200 KB takes about 10 s, 1 MiB about 3 min: chunks are paced under the
  relay's send limit. The relay sees a run of 16 KB messages, so it can
  estimate the size of a document.
- Files work only between accepted contacts. **Both sides need 0.4.0**:
  older versions show "a message could not be decrypted" for each chunk.
- Dependencies: zstd, zstd-safe and zstd-sys updated for RUSTSEC-2026-0391,
  -0398, -0403 and -0410.

## 0.3.3

- **Android: new signing key** (RSA 4096, ADR-016), the one Google Play accepts,
  so the app is signed the same on GitHub, F-Droid and Google Play. New
  fingerprint: `9F:FB:61:1C:DD:1B:3A:AE:63:30:3F:B7:12:0B:85:F7:67:0D:08:BD:B8:24:D6:7C:7C:85:37:09:88:0C:2A:7F`.
  If you installed 0.3.2 or older, uninstall it first (back up your identity
  before), then install this one.

## 0.3.2

- Android: every release also ships an app bundle (.aab) for Google Play.
  The APKs are unchanged.
- The store icon now shows the termchat mark; it was blank.

## 0.3.1

- Android: "Generate a passphrase" now shows the passphrase under the fields
  with a Copy button, instead of a warning line that was easy to miss.

## 0.3.0

- **One-time invites.** Every invite you show carries a code that works once,
  so a forwarded or leaked invite cannot be reused. "Revoke unused" stops all
  the ones you handed out but nobody used.
- **Public invite** for a profile or a post: reusable until you renew it, and
  renewing stops the old one.
- Invites from older versions have no code. Requests from them are accepted
  while settings → security → "accept requests without an invite code" is on;
  turn it off once your old contacts are added. New accounts start with it off.
- **Incognito contacts.** An incognito invite, or "add incognito", talks to
  one contact from a new identity of your own: its own keys, name and relay
  account. Contacts of different identities cannot link you, and over Tor the
  relay cannot either. Deleting the contact deletes that identity.
- **Tor bridges** for where Tor itself is blocked: paste obfs4, webtunnel or
  snowflake bridge lines in settings → security, and Tor enters only through
  them. lyrebird, the Tor Project's transport program, now ships next to
  `termchat` and inside the Android app, built from source.
- **Search a chat**: Ctrl+S in the terminal, "Search" in the chat menu on
  Android. It runs on your device only.
- **Fixes from an external security review**, among them: a full queue no
  longer locks a slow (Tor) client out of the relay; strangers together get
  at most a quarter of anyone's queue; the fallback key is no longer rotated
  by claims alone; backups leave out a request's held messages; nicknames
  mixing alphabets always show fingerprint digits.
- Invites from this version need termchat 0.3.0 or later on the other side.

## 0.2.3

- Android: the QR code scanner opens upright and follows the phone's rotation,
  instead of always turning sideways.
- The install notes explain how to get messages while the Android app is
  closed: wake-ups through ntfy or another UnifiedPush app, or staying
  connected in the background.

## 0.2.2

- The app store texts, icon and screenshots move to `fastlane/` at the
  repository root, where F-Droid reads them. No changes in the app.

## 0.2.1

- The Android build works in F-Droid's build server: the signing setup no
  longer breaks when F-Droid strips signing blocks, and the version is written
  where F-Droid's update checker looks for it.

## 0.2.0

- **Reproducible Android builds**: the APK can be rebuilt from source to the
  same bytes, so F-Droid can ship our signed APK, and both sources update each
  other.
- Version numbers now follow the project's rules: new features raise the
  minor number (CONTRIBUTING.md). The Android app should have been 0.2.0;
  this is it.

## 0.1.14

Android, after a security review:
- Android no longer copies the app's data to a new phone (device-to-device
  transfer); moving goes through termchat's own backup.
- A report sends exactly the text shown, even if more arrives meanwhile.
- Restoring from a read-only place works.
- Passwords leave the settings screen's memory right after use.
- A wipe also removes the settings file and the cache.
- Message text is shown without characters that reorder it (bidi overrides).

## 0.1.13

- **termchat for Android**, built on the same engine as the terminal client
  (ADR-011): chats, invites with QR codes, backups, passwords, the duress
  password, WIPE and MOVED, Tor, and the same colour themes.
- **Push wake-ups** (ADR-012): the relay can ping a UnifiedPush server of your
  choice when a message waits, so the phone shows "New message". Off by default.
- New theme **termchat** in the terminal too: near-black with a lime accent.

## 0.1.12

- The update notice for Homebrew says `brew update && brew upgrade termchat`:
  without `brew update` Homebrew may not see the new version for up to a day.

## 0.1.11

- **What's new** in the menu (Ctrl+P, n): this list. After an update the
  status bar points here until you open it.
- **Update notice.** When your relay runs a newer termchat, the status bar
  says so, and "what's new" shows how to update: `brew upgrade termchat` for
  Homebrew, the install command otherwise. No extra connection: the relay
  reports its version when you connect (ADR-010).

## 0.1.10

- **Every wipe erases backups left on this device.** termchat remembers where
  it wrote a backup or restored one from; a wipe (duress password, `WIPE`,
  `MOVED`) erases a backup still at that path. Copies moved elsewhere are not
  touched. See ADR-003.
- The backup form no longer suggests `~/termchat-backup`: type where it goes,
  a USB stick for example.

## 0.1.9

- The chat menu says what Ctrl+T does: `disappearing: off → 5m`, `1h → 1d`,
  `7d → off`.

## 0.1.8

- **Moving to another device.** Type `MOVED` instead of `WIPE` to erase the
  old device silently, without telling contacts or leaving the relay. The
  manual has the steps (section 8).

## 0.1.7

- **Wiping tells your contacts.** `WIPE` sends a goodbye to every contact and
  asks the relay to forget your key. Their chat with you becomes read-only and
  is marked `-` in the list. The duress password still sends nothing.
- A message to a contact who is gone shows "contact is no longer on the relay".

## 0.1.6

- Wiping also removes the Tor directory.
- Security fixes in the relay and in relay URL parsing.
