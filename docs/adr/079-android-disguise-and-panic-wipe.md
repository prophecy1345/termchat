# ADR-079: Android icon disguise and panic wipe

Status: **accepted** (owner, 2026-12-15). Русская версия: [079-android-disguise-and-panic-wipe.ru.md](079-android-disguise-and-panic-wipe.ru.md). PLAN, items H5 and H6. Builds on [ADR-003](003-duress-password.md) (duress password, what a wipe erases), [ADR-008](008-ui-settings-and-notifications.md) (notifications without content), [ADR-011](011-android-client.md) (Android client) and [ADR-021](021-lock-timeout.md) (lock timeout).

## Context

Someone who takes or checks a phone sees the home screen first. An icon named termchat.app tells them that a private messenger is installed, and that alone can cause trouble at a border or in a family.

The client can already erase itself:

- The **duress password** (ADR-003) on the unlock screen erases the state and the registered backups and then shows the first-run screen.
- **Settings, Wipe** with `WIPE` (contacts are told, the relay deletes the queues) or `MOVED` (only this phone, nobody is told). Both need typing a word, so they are slow under pressure.

Two things are missing. While the app is open and unlocked there is no fast way to erase it. Nothing hides what the app is from someone who looks at the home screen.

## Decision

Both features are Android only and **off** by default (rule 18). When off, they leave no trace on screen. Neither changes the protocol, the engine or the relay.

### 1. Icon disguise (H5)

1. **Settings, App icon:** `termchat.app` (default), `Calculator`, `Notes`. One `activity-alias` of `MainActivity` per choice, each with its own launcher icon and label. Only one alias is enabled at a time, switched with `PackageManager.setComponentEnabledSetting(..., DONT_KILL_APP)`.
2. **Icons are our own** vector drawings in the style of the current launcher icon, not stock or system glyphs.
3. **Notifications follow the disguise.** The title becomes the alias label (`Calculator`, `Notes`) instead of `termchat.app`, the small icon becomes the disguise icon, and the text becomes `Updated` instead of `New message`. With the default icon nothing changes.
4. **Opening the icon opens termchat.app** with its unlock screen. A working calculator in front is not part of this ADR (not yet).
5. **The disguise survives a wipe.** The enabled alias lives in the system package state, not in our settings file. After a wipe the app keeps its disguised icon: if a Calculator icon turned into termchat.app right after a wipe, that would give it away. The Settings screen reads the current choice from the system package state.
6. **The share sheet.** The `SEND` intent filter moves to the aliases, so the share sheet shows the disguise name too.

### 2. Panic wipe (H6)

1. **What it does** is the existing `MOVED` path (`leave(true)`): it erases the state file, the registered backups, settings, notifications, alarms and the cache, then shows the first-run screen. No network: contacts are not told, and nothing waits for the relay. Under pressure, a goodbye to every contact would also be a signal.
2. **Settings, Panic wipe** (off by default) turns on one gesture: **press and hold the chat list title for 3 seconds**. A bar fills while the finger is down. Letting go before the end cancels. There is no dialog: a dialog under pressure is too slow. Accidental wipes are prevented by the hold time and by the gesture being opt-in.
3. **On the unlock screen** the duress password stays the way to erase (ADR-003). The documentation points to it as the "panic PIN". No second mechanism is added.
4. **Option for the owner (not in the recommendation):** a Quick Settings tile that wipes from the lock screen without unlocking. It works when the phone is already being taken. It also lets anyone holding the locked phone erase the account. Its label would have to follow the disguise. Recommendation: not now.

### What stays after a panic wipe or any wipe (documented, en + ru)

- Copies on the contacts' devices and in their backups.
- Backups that this phone did not register (copied elsewhere, on a computer, in a cloud).
- The relay queues until the relay's expiry. The relay sees that this phone stopped fetching.
- The installed app itself, under its disguise. The system still lists it as termchat.app.
- Android's own traces: usage statistics, the install record in Google Play or F-Droid, and backups the user turned on for other apps.

### What the disguise does not hide (documented, en + ru)

- **Settings, Apps** and the app info screen show `termchat.app` and the package `app.termchat`. The application label cannot be changed at runtime.
- The store's list of installed apps (Google Play, F-Droid).
- The ongoing **Connection** notification, if the user turned on staying connected. It follows the disguise like other notifications (point 1.3), but the channel names `Connection` and `New messages` stay in the system notification settings.
- Anyone who opens the icon sees the termchat.app unlock screen.
- Forensic tools: the disguise only hides the app from a glance at the home screen.

## Alternatives considered

- **A working calculator in front** that opens termchat.app after a code. It hides more, but it is a separate app to write and test. Possible later as a separate ADR.
- **Reset the icon to the default on wipe.** A fresh install looks like that. It was rejected because the change from Calculator to termchat.app is more visible than the icon staying.
- **Panic by shaking or by the power button.** Shaking needs a sensor that always listens. Android does not let apps read the power button. Both were rejected.
- **A visible Panic button** in the chat list. It is fast, but it contradicts the disguise and shows that the app expects danger. Rejected.

## Consequences

- Android only. Desktop and the terminal client have no home screen to hide from; the duress password and `Wipe` there stay as they are.
- New launcher drawables and aliases in the manifest; no new dependency, no new permission.
- Notifications read the disguise before they are built (`ConnectionService.notification`).
- Tests: an instrumentation-free unit check that the enabled alias matches the choice, and an emulator check of the hold gesture (cancel before 3 s, wipe after 3 s) and of the launcher, share sheet, recents and notification under each disguise.
- The guide (`docs/guide.md`, `.ru.md`) and the threat model (`docs/threat-model.md`, `.ru.md`) describe both features and the limits above.

## Found while building (2026-12-15)

- Android 12 and later put the application's own name and icon at the top of every notification; an app cannot change them at runtime. Point 1.3 therefore changes only the title, the text and the small icon. The guide and the threat model say so.
- Disabling the launcher alias that started the task closes the app. App icon is a list, like Look, and its hint says that Android closes the app on change. The account stays unlocked in memory and reopens from the new icon.
- The real activity is now `Main`; the alias `MainActivity` keeps the old component name, so home-screen shortcuts survive the update.
