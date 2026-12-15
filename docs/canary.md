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

Everything runs on the operator's Mac, with tools that are already there: a termchat daemon for a separate canary identity, `scripts/canary.sh`, and launchd to start it once a day.

1. Every day at 10:00 launchd starts `scripts/canary.sh`. If the Mac was asleep, it runs once on wake.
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

Do this once, on the Mac that will hold the canary key, in this order: the terminal app in step 2 and the daemon in step 4 cannot hold the identity at the same time. Replace `you` with your username and `Owner` with how the canary identity names your contact.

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

### 4. The daemon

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

`--allow-sign` lets any process of your user get signatures from this identity without a password. The password file next to it gives the same, so it adds nothing new; it is why this identity signs canaries and nothing else.

### 5. The daily run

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

Load both:

```sh
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/app.termchat.canary-daemon.plist
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/app.termchat.canary.plist
```

The first canary: `launchctl kickstart gui/$(id -u)/app.termchat.canary` asks right away.

### Troubleshooting

- **No question arrives.** `pgrep -fl "termchat daemon"` should show the canary daemon; `~/.termchat-canary/canary.log` has the script's errors. After `brew upgrade` restart the daemon: `launchctl kickstart -k gui/$(id -u)/app.termchat.canary-daemon`.
- **"the relay did not give its version".** The relay is down or the network is; the next day's run tries again.
- **The push fails.** The commit stays in `~/.termchat-canary/repo`; fix access and run `git -C ~/.termchat-canary/repo pull --rebase && git -C ~/.termchat-canary/repo push`. The script does not ask again that month, because the file in the clone is already signed.
- **You answered no by mistake.** Delete `~/.termchat-canary/canary-declined-YYYY-MM` and run the kickstart command above.
