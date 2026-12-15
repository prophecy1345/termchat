# Warrant canary

Русская версия: [canary.ru.md](canary.ru.md). Decision: [ADR-081](adr/081-warrant-canary.md).

[termchat.app/canary.txt](https://termchat.app/canary.txt) is a dated statement about relay.termchat.app, signed with `termchat sign` and renewed every month. This page says how to check it and how the operator renews it. Renewal is done with termchat.app itself: a reminder arrives in a chat, the answer goes in the same chat, and the signature follows.

## Checking it

```sh
curl -sO https://termchat.app/canary.txt
termchat verify canary.txt
```

`verify` works offline and returns **6** for a valid signature from a key it does not know. Check three things:

1. The printed fingerprint is the canary key: `10422 63112 96412 43123 36994 56792` (also on the [privacy page](https://termchat.app/privacy/) and in [self-host.md](self-host.md)).
2. The `Date:` line is this month or last month, and today is not past `Next update:`.
3. All four numbered lines are there.

If any of the three fails, treat the canary as stopped: assume one of the four statements is no longer true. Exit **7** means the text or the signature was changed.

The `Latest release commit:` line is the commit of the relay's version tag. It did not exist before that release, so a canary cannot be signed months ahead. Compare it with `git rev-parse v<version>^{commit}` in a clone of the repository.

## What it says and what it cannot

The four statements are about the operator of relay.termchat.app: no warrant or court order for its data, no gag order, no request to change the relay or the apps, no request to hand over a key. A canary works only as long as the operator stops renewing it when one of them comes. Whether a gag order can also force renewal is not settled by courts and differs by country. A canary does not catch a hosting provider acting without the operator, and it says nothing new about metadata: see the [threat model](threat-model.md).

## For the operator: how renewal works

Everything runs on the operator's own computer, never on the relay server (a seized server must not hold the canary key), with tools that are already there: a termchat daemon for a separate canary identity, `scripts/canary.sh`, and the system's scheduler to start it once a day: launchd on macOS, a systemd timer on Linux.

1. Every day at 10:00 the scheduler starts `scripts/canary.sh`. If the computer was asleep or off, it runs once when it is back.
2. If this month's canary is already signed, or you said no this month, the script stops there.
3. Otherwise it reads the relay's version from the relay itself (the `x-termchat-version` header of ADR-010), finds that tag's commit, and builds this month's text.
4. The canary identity sends you the whole text in your chat with it, with `termchat ask`. You see something like:

   ```
   Time to renew the relay canary. Answer yes only if all four lines below are still true; no means it is not renewed this month.

   relay.termchat.app warrant canary
   ...
   To approve, send: yes f4bc2801e9029d71
   To decline, send: no f4bc2801e9029d71
   ```

   The desktop and Android apps put the two answers on two buttons under the message.

5. Read the four lines. Answer in the same chat from your **primary device** (the device you made your identity on; a linked device does not count): press a button or send the line.
   - `yes CODE`: all four are still true. The script signs the text, writes `site/public/canary.txt`, commits and pushes to `main`. GitHub Pages publishes it in a few minutes. The canary identity answers "Signed and pushed".
   - `no CODE`: one of the four is no longer true, or you do not want to sign. Nothing is signed this month and nothing more is asked until the 1st of next month. The canary goes stale on the 7th, and that is the message. You do not have to explain anything anywhere.
   - No answer within 23 hours: the question closes, and the next day's run asks again.

The code changes with every question. A reply with an old code does nothing.

### Rules for the operator

- Never sign a canary you are not sure of. When in doubt, answer no: a late canary is better than a false one.
- Never automate the answer. A script that says yes keeps the canary alive after you can no longer speak, and that defeats it.
- If a statement became false and you can say so, you may also remove that line by hand in a later canary instead of stopping it. Do not reword a line.

## Setting it up

Do this once, on the computer that will hold the canary key, in this order: the terminal app in step 2 and the daemon in step 4 cannot hold the identity at the same time. Steps 1–3 are the same everywhere; step 4 depends on the system. Replace `Owner` with how the canary identity names your contact (`TERMCHAT_HOME=~/.termchat-canary termchat contacts --password-file ~/.termchat-canary/pw`).

### 1. The canary identity

```sh
mkdir -m 700 ~/.termchat-canary
openssl rand -base64 32 > ~/.termchat-canary/pw
chmod 600 ~/.termchat-canary/pw
TERMCHAT_HOME=~/.termchat-canary termchat init --nickname relay-canary --password-file ~/.termchat-canary/pw
```

This is a new identity used for nothing else. Do not link it to other devices.

### 2. You as its only contact

In your own app, create an invite (**Ctrl+O** in the terminal, **Invite** on the desktop, **Your invite** on Android). Then:

```sh
TERMCHAT_HOME=~/.termchat-canary termchat add 'INVITE' --password-file ~/.termchat-canary/pw
```

Accept the request on your primary device. Then verify both ways: open `TERMCHAT_HOME=~/.termchat-canary termchat`, press **Ctrl+F** on your contact, compare the safety number with the one your phone shows, and press **v**. Do the same on the phone. `ask` talks only to a verified contact.

Note the fingerprint for the site; `verify` prints it:

```sh
echo test | TERMCHAT_HOME=~/.termchat-canary termchat sign --password-file ~/.termchat-canary/pw | termchat verify
```

### 3. A clone that can push

```sh
git clone git@github.com:prophecy1345/termchat.app.git ~/.termchat-canary/repo
```

A clone of its own, so the script never touches a working copy you are editing.

### 4. The daemon and the daily run

Two services: the daemon of the canary identity, always on, and the daily run of the script. The daemon runs with `--allow-sign`: any process of your user can get signatures from this identity without a password. The password file next to it gives the same, so it adds nothing new; it is why this identity signs canaries and nothing else.

#### macOS: launchd

Replace `you` with your username. `/opt/homebrew/bin/termchat` is where Homebrew puts it; check with `command -v termchat`.

`~/Library/LaunchAgents/app.termchat.canary-daemon.plist`:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>app.termchat.canary-daemon</string>
  <key>ProgramArguments</key>
  <array>
    <string>/opt/homebrew/bin/termchat</string>
    <string>daemon</string>
    <string>--allow-sign</string>
    <string>--password-file</string>
    <string>/Users/you/.termchat-canary/pw</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict><key>TERMCHAT_HOME</key><string>/Users/you/.termchat-canary</string></dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
  <key>ThrottleInterval</key><integer>30</integer>
</dict>
</plist>
```

`~/Library/LaunchAgents/app.termchat.canary.plist`:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>app.termchat.canary</string>
  <key>ProgramArguments</key>
  <array>
    <string>/bin/sh</string>
    <string>/Users/you/.termchat-canary/repo/scripts/canary.sh</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key><string>/opt/homebrew/bin:/usr/bin:/bin</string>
    <key>TERMCHAT_HOME</key><string>/Users/you/.termchat-canary</string>
    <key>CANARY_TO</key><string>Owner</string>
    <key>CANARY_REPO</key><string>/Users/you/.termchat-canary/repo</string>
  </dict>
  <key>StartCalendarInterval</key><dict><key>Hour</key><integer>10</integer><key>Minute</key><integer>0</integer></dict>
  <key>StandardErrorPath</key><string>/Users/you/.termchat-canary/canary.log</string>
</dict>
</plist>
```

Load both, then ask for the first canary right away:

```sh
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/app.termchat.canary-daemon.plist
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/app.termchat.canary.plist
launchctl kickstart gui/$(id -u)/app.termchat.canary
```

#### Linux: systemd user units

`%h` is your home folder. `%h/.local/bin/termchat` is where `scripts/install.sh` puts it; a distribution package puts it in `/usr/bin`. Check with `command -v termchat`.

`~/.config/systemd/user/termchat-canary-daemon.service`:

```ini
[Unit]
Description=termchat daemon for the relay canary

[Service]
Environment=TERMCHAT_HOME=%h/.termchat-canary
ExecStart=%h/.local/bin/termchat daemon --allow-sign --password-file %h/.termchat-canary/pw
Restart=on-failure
RestartSec=30

[Install]
WantedBy=default.target
```

`~/.config/systemd/user/termchat-canary.service`:

```ini
[Unit]
Description=Ask to renew the relay canary
Requires=termchat-canary-daemon.service
After=termchat-canary-daemon.service

[Service]
Type=oneshot
Environment=PATH=%h/.local/bin:/usr/local/bin:/usr/bin:/bin
Environment=TERMCHAT_HOME=%h/.termchat-canary
Environment=CANARY_TO=Owner
Environment=CANARY_REPO=%h/.termchat-canary/repo
ExecStart=/bin/sh %h/.termchat-canary/repo/scripts/canary.sh
```

`~/.config/systemd/user/termchat-canary.timer`:

```ini
[Unit]
Description=Daily relay canary check

[Timer]
OnCalendar=*-*-* 10:00:00
Persistent=true

[Install]
WantedBy=timers.target
```

`Persistent=true` runs a missed check once the computer is on again. A `oneshot` service has no start timeout by default, so the script can wait the 23 hours for your answer. Enable both, then ask for the first canary right away:

```sh
systemctl --user daemon-reload
systemctl --user enable --now termchat-canary-daemon.service termchat-canary.timer
systemctl --user start --no-block termchat-canary.service
```

User units run while you are logged in. To keep them running after logout and start them at boot, run `loginctl enable-linger $USER` once.

#### Windows

`termchat daemon` needs a Unix socket and does not run on Windows. Use the Linux steps inside WSL 2 with systemd turned on (`[boot] systemd=true` in `/etc/wsl.conf`). WSL may stop when no terminal is open; `Persistent=true` makes the timer catch up the next time it starts.

### Troubleshooting

- **No question arrives.** `pgrep -fl "termchat daemon"` should show the canary daemon. The script's errors are in `~/.termchat-canary/canary.log` on macOS and in `journalctl --user -u termchat-canary` on Linux. After an upgrade of termchat restart the daemon: `launchctl kickstart -k gui/$(id -u)/app.termchat.canary-daemon` on macOS, `systemctl --user restart termchat-canary-daemon` on Linux.
- **"the relay did not give its version".** The relay is down or the network is; the next day's run tries again.
- **The push fails.** The commit stays in `~/.termchat-canary/repo`; fix access and run `git -C ~/.termchat-canary/repo pull --rebase && git -C ~/.termchat-canary/repo push`. The script does not ask again that month, because the file in the clone is already signed.
- **You answered no by mistake.** Delete `~/.termchat-canary/canary-declined-YYYY-MM` and start the check again: the last command of your system's step 4.
