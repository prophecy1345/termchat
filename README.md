<p align="center"><img src="docs/logo/termchat-mark-dark.svg" alt="termchat.app logo" width="160"></p>

<p align="center">
<a href="https://github.com/prophecy1345/termchat.app/releases/latest"><img src="https://img.shields.io/github/v/release/prophecy1345/termchat.app?style=for-the-badge&labelColor=181825&color=cba6f7&label=release&logo=github&logoColor=cdd6f4" alt="release"></a>
<a href="https://github.com/prophecy1345/termchat.app/commits/main"><img src="https://img.shields.io/github/last-commit/prophecy1345/termchat.app?style=for-the-badge&labelColor=181825&color=94e2d5&label=commit&logo=git&logoColor=cdd6f4" alt="last commit"></a>
<a href="https://termchat.app/docs/"><img src="https://img.shields.io/badge/docs-read-89b4fa?style=for-the-badge&labelColor=181825&logo=readthedocs&logoColor=cdd6f4" alt="docs"></a>
<a href="https://play.google.com/store/apps/details?id=app.termchat"><img src="https://img.shields.io/badge/google%20play-get-a6e3a1?style=for-the-badge&labelColor=181825&logo=googleplay&logoColor=cdd6f4" alt="google play"></a>
<a href="https://www.reddit.com/r/termchat_app/"><img src="https://img.shields.io/badge/r%2Ftermchat__app-join-fab387?style=for-the-badge&labelColor=181825&logo=reddit&logoColor=cdd6f4" alt="reddit"></a>
<a href="https://github.com/sponsors/prophecy1345"><img src="https://img.shields.io/badge/sponsor-%E2%99%A5-f38ba8?style=for-the-badge&labelColor=181825&logo=githubsponsors&logoColor=f38ba8" alt="sponsor"></a>
<a href="https://www.patreon.com/termchat_app"><img src="https://img.shields.io/badge/patreon-support-f38ba8?style=for-the-badge&labelColor=181825&logo=patreon&logoColor=f38ba8" alt="patreon"></a>
</p>

# termchat.app

По-русски: [README.ru.md](README.ru.md).

A private messenger for people, servers and scripts: on the desktop, Android
and in the terminal. End-to-end encrypted, Tor built in, no accounts.
Website: [termchat.app](https://termchat.app).

- **No phone number, email or name.** You are a key pair and a nickname you
  choose; contacts come only by invitation.
- **Your servers are contacts too.** `termchat ask` holds a deploy until you
  say yes on your phone, `watch` tells you when a box goes quiet, `run` sends
  you the exit code.
- **A relay that learns little.** It holds anonymous queues of ciphertext, not
  who talks to whom. Run your own as a single binary, with an onion address if
  you like.

```sh
brew install prophecy1345/tap/termchat    # or: curl -fsSL https://raw.githubusercontent.com/prophecy1345/termchat.app/main/scripts/install.sh | sh
```

<p align="center"><img src="docs/demo/demo.gif" alt="termchat.app demo: two terminals chat, compare safety numbers, and termchat ask waits for a yes" width="800"></p>

<table>
<tr>
<td width="50%" valign="top"><img src="site/public/preview.png" alt="termchat.app in the terminal"></td>
<td width="50%" valign="top"><img src="site/public/desktop.png" alt="the desktop app"></td>
</tr>
</table>

<p align="center">
<img src="site/public/phone-list.jpg" alt="Android: the chat list" width="220">
<img src="site/public/phone-chat.jpg" alt="Android: a chat" width="220">
</p>

**Status: ready to use, growing with new features.** Cryptography is
[vodozemac](https://github.com/matrix-org/vodozemac) (Olm and Megolm: X3DH-style
handshake and Double Ratchet, the design behind Signal and Matrix), audited in
2022, not home-made. 25+ internal security reviews, published with their
findings and fixes in [docs/security](docs/security/); no independent audit yet.
How it compares with Signal, SimpleX, Session and Briar:
[termchat.app/compare](https://termchat.app/compare/).

What you get: text, documents up to 25 MiB, small private groups with channels,
and one identity on up to four devices.

termchat.app is a free, non-commercial, open-source project created and maintained as a
personal hobby. It has no advertising, subscriptions, paid features or commercial
monetization. Anyone can run their own relay server.

## As minimal as you want it

Anything beyond plain messaging is something you turn on, not something you
learn to ignore. What you do not use is not on your screen: no empty tabs, no
idle buttons, no "try this" banners, and an update never adds something you
did not ask for. Two people on the same version can see a handful of contacts
or a daily workspace. More in the [manifesto](https://termchat.app/manifesto/).

## Everything is a contact

termchat.app has one kind of thing that talks to you: a contact. Someone you
added with an invite, with keys of their own and a safety number you can
compare. A friend is a contact. So is a server that tells you the backup
failed (`termchat send`, `page`, `hook`), and so is a bot of your own that
answers with an AI model ([Your own AI bot](docs/guide/scripts.md#your-own-ai-bot)).
A group is a few contacts in one room, by invitation only.

The one exception is optional and off until you add it: an
[AI contact](docs/guide/ai.md) talks straight to a model endpoint you choose.
It is not a person and not end-to-end encrypted, and only what you send in
its chat goes to the provider.

So there is no bot platform, no public channels, no directory and nothing to search:
nobody reaches you unless you let them in. And every contact gets the same
tools: verify, mute, block, report, disappearing messages, the same
encryption.

## What it protects, and what it does not

The goal is not "impossible to break" but "breaking the server is pointless".

**Protected**
- Message contents, from your provider, Wi-Fi, the relay operator and anyone who
  seizes the relay: it only ever holds ciphertext.
- Old messages if a key leaks later (forward secrecy), and new ones once the attacker
  loses access (post-compromise security).
- Tampering, replays and reordering; dropped messages are detected and shown.
- Impersonation: compare the safety number with your contact once (Ctrl+F).
- Your IP address, from the relay and your provider, when Tor is on.
- Your data at rest: everything on disk is encrypted with your password (Argon2id).

**Partly protected**
- **Metadata.** The relay knows anonymous queues, not people: no keys, no senders,
  no "who writes to whom" (ADR-023). It still sees when each queue is written to
  and read, which can link queues by timing, and message size rounded up to
  512 / 4096 / 16384 bytes. Each contact gets its own connection; without Tor,
  your IP address links them. Nicknames are never visible to it.
- **Someone with your unlocked computer.** Auto-lock after 1 to 30 idle minutes
  (5 by default), Ctrl+K to lock now, disappearing messages, chats without history.
- **Being forced to give a password.** An optional duress password silently erases
  everything. It does not help if the disk was copied first, the code is public, and
  destroying data after a seizure can be a crime where you live.
- **A lost device.** Only with a backup of your identity (Ctrl+P, b).

**Not protected**
- Malware on your device, a keylogger, a compromised terminal or OS.
- A global observer correlating traffic timing (Tor does not stop that).
- Keys in swap or a hibernation file: use your OS's disk encryption.
- On Windows: no core-dump protection and no `0600` file permissions (Unix only);
  the state file is still encrypted with your password.

Full details: [docs/threat-model.md](docs/threat-model.md).

## Install

```sh
brew install prophecy1345/tap/termchat                       # macOS, Linux
curl -fsSL https://raw.githubusercontent.com/prophecy1345/termchat.app/main/scripts/install.sh | sh
```

```powershell
irm https://raw.githubusercontent.com/prophecy1345/termchat.app/main/scripts/install.ps1 | iex   # Windows
```

Then run `termchat`. The desktop app (`TERMCHAT_GUI=1` before `sh`, or
`brew install prophecy1345/tap/termchat-gui`), the Android APK, archives by
hand and how to check that a download is genuine are in
[Install](docs/guide/install.md).

## Documentation

The user guide is at **[termchat.app/docs](https://termchat.app/docs/)**, and
the same pages are in [docs/guide](docs/guide/):

- [Install](docs/guide/install.md) · [First run](docs/guide/first-run.md) ·
  [Contacts](docs/guide/contacts.md) · [Messages](docs/guide/messages.md) ·
  [Devices](docs/guide/devices.md) · [AI contact](docs/guide/ai.md)
- [Terminal](docs/guide/terminal.md) · [Desktop app](docs/guide/desktop.md) ·
  [Android](docs/guide/android.md) · [Tor and bridges](docs/guide/tor.md)
- [Backups, locking, wiping](docs/guide/safety.md) ·
  [Settings and data](docs/guide/settings.md) ·
  [Scripts and servers](docs/guide/scripts.md) ·
  [Run a relay](docs/self-host.md) · [If something goes wrong](docs/guide/trouble.md)

In the terminal client, **?** lists the keys and **Ctrl+P**, **m** opens the
same guide.

Run `termchat watch` on two hosts to get a private message when a server
goes quiet. [Set up server monitoring](docs/guide/scripts.md#get-a-message-when-a-server-goes-quiet)

Use `termchat ask` to pause a script or CI job for approval from a verified
contact. [Set up script approvals](docs/guide/scripts.md#ask-for-approval-before-a-script-step)

Wrap a cron job in `termchat run` to get its exit status, duration and last
lines of output when it ends. [Report how a command ended](docs/guide/scripts.md#report-how-a-command-ended)

Let a script take a password or token from a verified contact with
`termchat ask-secret`, without it ever sitting in a file. [Ask a person for a secret](docs/guide/scripts.md#ask-a-person-for-a-secret)

Give a coding agent (Claude Code, Codex and others) a pager with `termchat mcp`:
it tells you on your phone that a task is done, or asks yes or no and waits.
[A pager for coding agents](docs/guide/scripts.md#a-pager-for-coding-agents)

Notify yourself from GitHub Actions or another CI, or wait for your approval
before a deploy, without keeping an identity in CI secrets.
[CI over SSH](docs/guide/scripts.md#from-github-actions-or-another-ci)

Send reports to a private group and read replies as JSON from your script.
[Use groups from scripts](docs/guide/scripts.md#private-groups)

## Public relay

| | |
|---|---|
| Direct | `wss://relay.termchat.app/` |
| Tor | `ws://rgisnh6oixs4usvi544poxwzxstbxls74x4mtzlwl4a55uuncrpolpad.onion/` |

It stores only what [docs/self-host.md](docs/self-host.md#what-the-relay-stores) lists,
keeps no access log, and is not behind Cloudflare or any other TLS-terminating proxy.
The old address `wss://chat.46-224-214-19.sslip.io/` leads to the same relay and keeps
working for clients set up with it.

## Run a relay

See [docs/self-host.md](docs/self-host.md): Docker with Caddy, or a single static
binary with systemd, plus an onion address with Tor.

## Acceptable use

termchat.app is for private conversations. It is **not** for trafficking people, weapons or
drugs, planning violence, or pushing anyone towards self-harm, and using it for that is
forbidden. We do not scan messages: that cannot work with end-to-end encryption and
would be a backdoor for everyone. Instead termchat.app gives such activity no reach: no user
search, no directory, no public channels or broadcasts, strangers land in "requests",
you can block anyone (Ctrl+B) and report them to the relay operator (Ctrl+X). See
[ADR-006](docs/adr/006-abuse-and-reports.md).

**What a relay operator can hand over:** anonymous queues and when each was written
to and read, undelivered ciphertext (at most 14 days), and reports users chose to
send. Not message contents, not nicknames, not who talks to whom, not IP history
(ADR-023).

**Need help now?** https://findahelpline.com lists helplines in every country.

## Documents

- [User guide](docs/guide/) · [Threat model](docs/threat-model.md) ·
  [Protocol](docs/protocol.md) · [Running a relay](docs/self-host.md)
- [Decisions (ADRs)](docs/adr/): every protocol and security choice, with what it
  costs.
- [Questions and ideas: GitHub Discussions](https://github.com/prophecy1345/termchat.app/discussions) ·
  [Contributing](CONTRIBUTING.md) · [Security policy: how to report a vulnerability](SECURITY.md)

## Support the project

termchat.app is free, with no ads or paid features. If you want to help, [sponsor it on GitHub](https://github.com/sponsors/prophecy1345) or [on Patreon](https://www.patreon.com/termchat_app):
it is built by one person, and donations let me keep working on it and pay for the public relay, signing
certificates for the apps and, one day, an independent security audit. Sponsors get nothing extra in the app.

## Licence

AGPL-3.0-or-later. If you run a modified relay as a service, you must publish your changes.
