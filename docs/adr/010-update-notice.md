# ADR-010: telling the user a newer version is out

Status: **accepted** (maintainer, 2026-10-17); the Android update button by install source added by [amendment 1](#amendment-1-2026-12-14-accepted-by-the-owner-the-android-update-button-by-install-source) 2026-12-14. Русская версия: [010-update-notice.ru.md](010-update-notice.ru.md).

## Context

Users learn about a new version only by checking GitHub. Security fixes reach
them late. The client should say "termchat X is out" in the "what's new"
window and explain how to update for the way it was installed.

The usual way, asking GitHub or a website for the latest version, is a new
connection to a third party. It shows that IP address uses termchat, at what
times, and bypasses Tor unless routed through it (threat model: metadata).

## Decision

### 1. The relay says its version in the handshake
The relay adds one HTTP header to its WebSocket upgrade response:
`x-termchat-version: 0.1.11` (its own crate version). The client reads it from
the response it already gets. No new connection, no new party, no new frame:

- the client sends nothing new, so the relay learns nothing new;
- the header travels inside TLS (or Tor), like everything else on that
  connection;
- an older client ignores the header; an older relay does not send it, and the
  client then says nothing.

New `ServerFrame` variants were rejected: an older client drops the connection
on a frame it cannot decode, so it would reconnect forever.

The public relay is redeployed with every release, so its version is the
latest. A self-hosted relay reports its own version, which is what the
operator runs; self-host.md says so.

### 2. What the client shows
If the relay's version is newer than the client's (numeric `major.minor.patch`
compare):

- the status bar says `termchat X is out: Ctrl+P, n`, and the menu item is
  marked, like unread news;
- the "what's new" window starts with "termchat X is out" and how to update,
  chosen from where the running binary lives:
  - under a Homebrew prefix (`/Cellar/`): `brew update && brew upgrade termchat`;
  - in `~/.local/bin`: the install.sh command from the README;
  - on Windows: the install.ps1 command;
  - anything else: the releases page.
- The notes of the new version are not shown: they are in the new binary. The
  window gives the releases link for them.

The client never downloads or runs anything itself.

### 3. What a malicious relay can do
Claim a higher version than exists: the user sees a notice, runs their package
manager, and nothing changes. The command and the links are built into the
client; nothing from the relay but the version number is shown, and it is
shown only if it parses as `digits.digits.digits`.

## Metadata, honestly

Nothing new: no extra connection, no extra request. The relay already knows
when and from where a client connects.

## Amendment 1 (2026-12-14, accepted by the owner): the Android update button by install source

**Context.** On Android, section 2 shows a banner "termchat.app X is out" and a line of text: update from Google Play, or the APK on GitHub. Two problems. Play updates the app by itself, often hours after the relay is redeployed while the release waits for review, so a Play user sees a banner for an update Play does not offer yet. And the text leaves the user to find the right place by hand.

**Decision.**

1. The app reads where it was installed from with `PackageManager.getInstallSourceInfo(packageName).installingPackageName` (Android 11 and later) or `getInstallerPackageName` (Android 8.1 to 10). The answer stays on the phone; nothing is sent anywhere.
2. Three cases:
   - **Google Play** (`com.android.vending`): no banner on the chat list. The dot on **What's new** in the menu stays. The window shows "termchat.app X is out" and an **Open Google Play** button, which opens the app's Play page (`market://details?id=app.termchat`, inside the Play app).
   - **F-Droid** (`org.fdroid.fdroid`, `org.fdroid.basic`, or another installer whose name we list in the code): banner as today; the window shows an **Open F-Droid** button, which opens `market://details?id=app.termchat` in that installer.
   - **Anything else** (an APK from GitHub, a file manager, `adb`, no answer): banner as today; the window shows an **Open releases page** button, which opens `https://github.com/prophecy1345/termchat.app/releases/latest` in the browser.
3. If the store app is gone or refuses the link, the button falls back to the releases page. The button opens a page and nothing more: the app still never downloads or installs anything itself (section 2).
4. The links and the package names are built into the app. From the relay, as before, only the version number is shown, and only if it parses as `digits.digits.digits` (section 3).
5. App icon disguise (ADR-079) does not change any of this: the installer is the same for every alias.

**Metadata.** Reading the installer sends nothing. A tap on the button opens Google Play, F-Droid or GitHub outside termchat.app: that is a new connection to that party, made by the store or the browser, not through termchat.app's Tor, and it shows that this phone looks at termchat.app. The button says where it goes, and nothing opens without a tap.

**Limits.** A relay that claims a version which is not out yet makes the Play page show "Open" instead of "Update". The installer name can be faked by whoever installed the APK; then the button only opens the wrong store page. Other platforms do not change.
