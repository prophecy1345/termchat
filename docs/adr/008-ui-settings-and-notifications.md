# ADR-008: interface settings, sound and notifications

Status: **accepted** (maintainer, 2026-10-16). Date: 2026-10-16. Русская версия: [008-ui-settings-and-notifications.ru.md](008-ui-settings-and-notifications.ru.md).

## Context

The client's interface was rebuilt after herdr: themes, mouse, menus, a contact
list with unread counts, sound and pop-up notifications. Some of this reaches
beyond the encrypted state file or beyond the terminal itself, which changes
what is visible on disk and in the system. So under rule 2 it needs the
maintainer's decision.

## 1. Interface settings live in a plain file

**Proposal.** `~/.termchat/settings.json` (mode 0600, written with
`data::write_atomic`). It holds only:

- the theme;
- sound on/off;
- system notifications on/off;
- the contact list width;
- mouse on/off.

No keys, names, contacts, times or counters. A broken or foreign file reads as
the defaults.

**Why plain.** The unlock and first-run screens should use the chosen theme, and
before the password is typed the encrypted data is not available.

**Cost.** The file shows that termchat is installed, which `~/.termchat/state`
shows anyway. A theme choice says nothing about contacts.

**Erasing.** `data::wipe` (the wipe action and the duress password, ADR-003)
erases this file too. After erasing, the folder looks like a fresh install.

## 2. Unread counts are stored in the encrypted file

The `Contact::unread` counter used to be lost on exit. It is now saved with the
rest of the data inside the encrypted file. It never reaches the relay or any
plain file.

## 3. Sound

An external system player plays the sound in the background:

- macOS: `afplay /System/Library/Sounds/Glass.aiff`;
- Linux: `canberra-gtk-play -i message-new-instant`, otherwise `paplay` with the
  standard freedesktop sound;
- Windows: `powershell -NoProfile -Command [System.Media.SystemSounds]::Asterisk.Play()`;
- with no player, the terminal bell `\x07`.

The arguments are fixed in the code. No message text, contact name or other
outside input goes into the command. At most once every 2 seconds, so a burst of
messages does not turn into noise. On by default, can be turned off in the
settings.

**Rejected.** A bundled sound file (licensing, binary size) and an audio library
(a new dependency for one sound).

## 4. Notifications

- **Inside termchat:** a card in the bottom-right corner for 5 seconds with the
  contact's name and "new message" or "contact request". The message text is not
  shown. It does not appear if that chat is open and the terminal window has
  focus.
- **System notifications** through the terminal (OSC 9; OSC 99 in kitty). **Off**
  by default. When on, they show only the fixed text "termchat: new message",
  with no name or text. Reason: the operating system keeps a notification
  history outside termchat (macOS in a plain database in the user's profile), and
  it survives erasing termchat's data.
- **The terminal window title:** `termchat` or `termchat (N)`, where N is the
  total unread count. No names: the title is visible to the task bar, the window
  switcher and screen recordings.

## 5. Mouse

Mouse capture is on by default, as in herdr. While it is on, ordinary text
selection with the mouse is captured; in most terminals selection works with
Shift held. Capture can be turned off in the settings.

## What does not change

The protocol, the relay, the encrypted file format (apart from saving `unread`)
and the cryptography. Message contents are still never scanned (ADR-006).

## Amendment 1 (2026-12-07, accepted): a custom notification sound

The fixed system sound is not enough for some users. This amendment allows one
user-chosen local file as the new-message sound for the whole application. No
sound files are bundled, neither the file nor its path leaves the device, and
the protocol and cryptography do not change.

### Decision

1. **Stored setting.** `sound_file: Option<PathBuf>` is added to the plain
   settings file with a serde default, so settings written before this field
   load unchanged. Only the path is stored; the sound bytes are not copied into
   termchat's data. `None` means the fixed system sound of section 3. The path
   must be absolute: the system file dialogs already return absolute paths, a
   relative path would depend on the working directory at a later start, and on
   Unix the leading `/` also keeps the first character of the player's argument
   from being `-`.
2. **Validation.** Choosing a file checks, without decoding it: it is a regular
   file, it is at most 1 MiB, and its extension is in the list for this OS. The
   extension comparison ignores case. Because the settings file is JSON, a path
   that cannot be represented as a JSON string is rejected instead of letting a
   later settings save fail. The same cheap checks run before every playback
   because the file can change or disappear after it was chosen. At
   selection time an unsupported type or an oversized file is rejected with a
   fixed error that does not contain the path. At playback time a missing,
   invalid or unplayable file falls back to the fixed system sound without
   interrupting the user. A player that cannot be started or exits with a
   failure status falls back the same way. The settings screen may show only a
   fixed line such as "sound file not found" or "sound file cannot be played",
   never the path.
3. **Formats.** For the format decision the engine checks only the extension
   and size; it never parses audio itself and gets no audio dependency. The
   external OS player remains the only decoder.

   | OS | player | accepted extensions |
   | --- | --- | --- |
   | macOS | `afplay` | `.aiff`, `.aif`, `.wav`, `.mp3`, `.m4a` |
   | Linux | `paplay` | `.wav`, `.ogg`, `.oga`, `.flac`, `.mp3` |
   | Windows | `System.Media.SoundPlayer` | `.wav` |

   `.aif` is included with `.aiff` because both extensions are used for the same
   AIFF family. The extension list is a selection guard, not proof of the file's
   contents; players may inspect the bytes, so it is not a security boundary.
   `paplay` delegates file decoding to libsndfile. libsndfile has MPEG decoding
   since version 1.1.0 when built with mpg123, but an installation can still be
   older or built differently. The extension check cannot detect that, so an
   MP3 failure on Linux uses the fallback above; the user guide must say that
   WAV, Ogg and FLAC are the reliable Linux choices. `System.Media.SoundPlayer`
   accepts only WAV, and not every encoding inside a WAV file is guaranteed;
   such a failure also falls back.
4. **No shell and no command-string concatenation.** On macOS and Linux the
   player is started through `std::process::Command`; the path is a separate
   argv element, never joined into a command string. Quotes, spaces and
   semicolons in it are data, not syntax. Because only absolute paths are
   accepted, a Unix path cannot begin with `-` and be mistaken for a player
   flag.
5. **Windows path passing.** The Windows process is PowerShell with a fixed
   script. The path is not inserted into the script and is not passed where
   PowerShell could parse it as a switch. It is passed in the child process
   environment as `TERMCHAT_SOUND`, and the fixed script is equivalent to:

   ```powershell
   $ErrorActionPreference = 'Stop'
   try {
       $player = New-Object System.Media.SoundPlayer "$env:TERMCHAT_SOUND"
       $player.Load()
       $player.PlaySync()
       exit 0
   } catch {
       exit 1
   }
   ```

   PowerShell expands the variable after parsing; the script text never changes.
   A value such as `'; evil` is therefore only a string given to the
   `SoundPlayer` constructor. It is never evaluated as PowerShell source, there
   is no `Invoke-Expression`, and a leading `-` cannot turn it into a PowerShell
   switch because it is not part of PowerShell's command line.

   Windows accepts only a local textual path that begins with an ASCII drive
   letter, `:` and a path separator, such as `C:\` or `C:/`. Explicit UNC and
   network forms are rejected both when the file is chosen and before every
   playback; these forms include `\\server\share`, `\\?\UNC\...`,
   `//server/...` and every path that does not have the drive-letter form. The
   reason is SMB: if `SoundPlayer` opens a network path, Windows can send NTLM
   authentication material to a remote server. The error is fixed and never
   contains the path.
6. **Path privacy and backups.** The full path can contain the operating-system
   user name or otherwise describe the machine's layout. At rest it appears only
   in the mode-0600 settings file; the interface shows only the file name. The
   full path must not appear in logs, errors or panic messages. The player's
   standard output and error stay closed as they are today, so its diagnostics
   cannot carry the path into the terminal or a log. An application backup does
   not carry `sound_file`: backups contain the encrypted state, not this plain
   settings file. If a future backup format ever includes interface
   settings, this field must be omitted or reset first. The reason is not only
   privacy: the path is usually wrong on another device. A wipe already deletes
   the settings file under ADR-003, so the stored path is erased with the rest
   of the local settings.
7. **Android.** Android already lets the user choose the sound of a
   notification channel in system settings, so the app does not store a sound
   path at all. The settings screen gets a button named `Notification sound`
   that opens `Settings.ACTION_CHANNEL_NOTIFICATION_SETTINGS` for the messages
   channel, with `Settings.EXTRA_APP_PACKAGE` set to the application package and
   `Settings.EXTRA_CHANNEL_ID` set to the messages channel id. The app must not
   call `setSound` on the channel or set a sound on individual notifications,
   and it must not delete and recreate the channel. Creating a channel with an
   existing id is a no-op on Android, so creating it again at startup cannot
   reset the user's sound choice. If the user deletes the channel and the app
   recreates it on the next start, the system default applies again; that is
   Android's normal channel behavior.
8. **Length and the sound gap.** The file is not inspected for duration and is
   not cut short: the player plays it to the end. The existing two-second
   minimum between sound starts stays. Unlike the first sketch, a second custom
   sound is dropped, not queued, while the previous custom player is still
   running. This is deliberate: 1 MiB of compressed audio can play for minutes,
   and starting every two seconds would let a burst of messages accumulate
   player processes.
   Suppressing the overlap needs no duration parsing or decoder; it only uses
   whether the child process is still running.
9. **Scope.** One sound applies to the whole application. Per-contact or
   per-group sounds are postponed and need their own decision. Desktop and
   terminal settings use the plain buttons `Choose sound`, `Default sound` and
   `Play`, with no ellipsis. The desktop uses the same native file dialog
   already used for documents; the terminal interface can use its existing path
   form. No sound files or third-party sound names are added to the repository,
   documentation, website or tests; test input is generated by the test or is an
   empty file. No new Rust or Gradle dependency is added.
10. **Threat model addition.** termchat treats the sound file as opaque bytes
    and never decodes it. Decoding happens in the external OS player process and
    its system libraries. A malformed file can therefore attack that player or
    decoder, but not termchat's own process directly; the process boundary is
    the only isolation promised here. A contact cannot choose or modify the file
    through termchat, but an accepted contact can trigger playback by sending a
    message. This is honest exposure of the system decoder, not protection
    against malicious local files.

### Acceptance

- Settings written before `sound_file` load unchanged.
- A wrong extension and a file over 1 MiB are rejected at selection time with
  errors that do not contain the path.
- A missing file, an invalid file, a player start failure and a player failure
  status fall back to the fixed system sound.
- A custom sound that is still playing suppresses the next custom sound instead
  of overlapping it.
- Command construction is tested without starting a player: quotes, semicolons,
  spaces and a file name beginning with `-` remain data, no shell is used, and
  on Windows the path is not part of the script text.
- Windows tests reject `\\server\share`, `\\?\UNC\...`, `//server/...` and
  paths without an ASCII drive letter, with no path in the error.
- The interface shows only the file name; logs, errors and panic messages do not
  contain the full path.
- The Android button opens the messages channel settings, and the app neither
  sets a channel sound nor resets the user's choice when creating channels at
  startup.
- No dependency, relay, protocol or cryptographic behavior changes.
