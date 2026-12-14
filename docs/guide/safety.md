---
title: "termchat.app backups, moving devices, locking, duress password, wiping"
description: "Back up your termchat.app identity, restore it, move to a new device, lock the app, set a duress password and wipe everything, with what each one does and does not protect."
---

# Backups, locking, wiping

Русская версия: [safety.ru.md](safety.ru.md).

Your identity, the keys, exists only on your device. **Without a backup, a lost or broken device means a lost identity**, and your contacts must add you again.

## Backup

- **Make one:** **Ctrl+P**, then **b** in the terminal; **Back up your identity** in the settings of the desktop app and on Android. Choose where to save it and a password for the backup (the terminal's **Ctrl+G** makes one up).
- It holds your identity and contact list, not your messages.
- **Duress password** is optional. If you set one for this backup, typing it while restoring erases this backup and the state on that device. It is separate from the device's duress password, though you may choose the same words. Backups written before this field existed, or with it empty, have no such password. It cannot protect a copy someone copied beforehand.
- **Move it off this device:** a USB stick, another computer. termchat.app remembers where it wrote a backup, and any wipe, the duress password included, erases the backup still at that path, so one left on this disk does not give you away. A copy elsewhere is not touched by that wipe; that copy is how you get your identity back.
- Until you make one, the app reminds you: "no backup" in the status bar, a dot by the menu item.

## Restore

On the first-run screen of a new device: **Ctrl+B** in the terminal, **Restore from a backup** in the desktop app, **Restore** on Android. Give the backup file and the **backup's** password. The password is checked before anything is replaced; the right one opens the backup at once, without a second unlock. If the backup was written with its own duress password, typing that password here erases instead. Once restored, the backup's passwords become the device's passwords: its password unlocks the device, and its duress password, if set, wipes it at the unlock screen until they are changed in settings. Chats start fresh, and contacts see that you restarted the conversation. Groups keep working: what you write reaches them at once, and messages from other members become readable once their app has answered your first message. Members on 0.71.0 or older answer only when their own key changes, which can take up to a week.

Use one device at a time: two devices with the same identity would fight over the same keys.

## Moving to another device

1. On the old device, make a **fresh** backup: an older one lacks the contacts you added since.
2. Copy it to the new device, and quit termchat.app on the old one.
3. Install termchat.app on the new device and restore from the backup, as above. Change the password later in settings if you like.
4. Check that your contacts are there and send each a message. Their next message starts a new conversation with this device; anything sent during the move may be lost.
5. On the old device: settings → security → wipe, and type **`MOVED`**, not `WIPE`. `MOVED` erases only that device and tells nobody. `WIPE` would delete your account: contacts would see that you left, on the new device too.
6. Delete the backup file wherever you no longer need it, or keep it somewhere safe as your next backup.

## Locking

termchat.app locks itself after a few minutes without a key press, click or touch: 5 by default, 1, 5, 15 or 30 in settings (security tab in the terminal, **Lock after** in the apps). **Ctrl+K** in the terminal, **Lock** in the desktop app and on Android lock at once. Locking removes keys and messages from memory; unlock with your password.

## Change password

Settings → security → **change password**: the current one, then the new one twice.

## Duress password

A second password. Typing it at the unlock screen silently erases everything, the backup still at its remembered path included, and shows the first-run screen, as if termchat.app had never been used.

Know its limits before you rely on it:

- it does not help if someone copied your disk before;
- the code is public, so whoever makes you unlock may know the feature exists;
- destroying data after a seizure can be a crime where you live.

Set it in settings → security (**duress password**, **Set a duress password**, **Duress password**). Leave the new password empty to turn it off.

## Wipe everything

Settings → security → wipe, then type:

- **`WIPE`** to delete the account: keys, contacts and history are erased from this device, with no undo. Your contacts get a goodbye (their chat with you becomes read-only), and the relay deletes your queues. Without a connection, the app asks whether to wipe without telling them.
- **`MOVED`** after restoring on another device: erases only this device and tells nobody.

The duress password never says goodbye: it wipes silently.

Files you saved from chats live outside termchat.app; a wipe does not erase them.

## Panic wipe (Android)

Settings → security → **Panic wipe: on**. Then press and hold the **termchat.app** title of the chat list for 3 seconds: a red bar fills, and at the end this phone is erased the way `MOVED` erases it, with no question and without telling your contacts. Letting go earlier cancels. With TalkBack, the title has a **Panic wipe** action instead of the hold. Off by default.

What stays: copies on your contacts' devices, backups this phone did not write or that were moved elsewhere, your queues on the relay until they expire, the installed app itself, and Android's own records (usage statistics, the store's install record). At the unlock screen, use the duress password instead.

## App icon (Android)

Settings → security → **App icon**: `termchat.app`, `Calculator` or `Notes`. The home screen and the share menu show the chosen name and icon, and notifications use that name as their title with the text "Updated". Android closes the app when the icon changes; open it again from the new icon. A wipe keeps the icon you chose.

What it does not hide: Android's list of apps, app info and the store still say termchat.app; Android puts the real app name and icon at the top of every notification; whoever taps the icon sees the termchat.app unlock screen. It hides the app from a glance at the home screen, not from a search of the phone.
