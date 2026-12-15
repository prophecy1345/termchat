---
title: "SSH keys from someone you verified"
description: "termchat.app 0.86 puts an SSH public key or a server's host key from a verified contact into ~/.ssh, after one confirmation that shows the line, its fingerprint and the file."
date: 2026-12-15T13:20:00Z
lang: en
---

The first `ssh` to a new server shows a fingerprint and asks "Are you sure you want to continue connecting?". Almost everyone types yes without checking it. The check needs the real fingerprint from someone who has it, over a channel you trust, and that is usually more trouble than the question seems worth.

The other direction has the same gap. To let a colleague into a box you need their public key. It arrives in a chat, an email or a ticket, and you paste it into `authorized_keys` and hope it is theirs.

termchat.app already has the trusted channel: a contact whose safety number you compared. So since 0.86 it can carry the key and put it in the right file.

## Sending a key

A key is plain text. Send the line as it is, on a line of its own:

```
# your public key, for someone who will let you log in
cut -d' ' -f1,2 ~/.ssh/id_ed25519.pub | termchat send alice

# a server's host key, for someone who will connect to it
printf '%s %s\n' "$(hostname -f)" "$(cut -d' ' -f1,2 /etc/ssh/ssh_host_ed25519_key.pub)" | termchat send alice
```

Nothing new goes over the wire. The message is an ordinary encrypted message, and Android shows it as ordinary text: a phone has no `~/.ssh`.

## Adding it

In the terminal app pick the message and press K. In the desktop app right-click it and choose Add SSH key. Before anything is written you see who sent it, the exact line, its SHA256 fingerprint and the file it goes to: `authorized_keys` for a user key, `known_hosts` for a host key. For `authorized_keys` the dialog also says what that means: whoever holds the private key can log in to this account.

If the line is already there, the app says so and writes nothing. If `~/.ssh` does not exist yet, it is made with mode 700 and the file with 600.

## Only from a verified contact

The key is only as good as the channel. If you have not compared the safety number with the sender, K opens the safety number instead, with a note to verify the contact first. Once you have, the key can go in.

## When a host key changes

That is the case `ssh` shouts about, and so do we. If `known_hosts` already has a key of the same type for that host, the dialog shows the old and the new fingerprint and a warning that someone may be in the middle. Cancel is the default button; Enter does nothing. Only an explicit Replace swaps the line, through a temp file and a rename, after reading the file again. Hashed lines stay where they are: `ssh-keygen -R HOST` removes them.

## What it does not do

It does not make a key trustworthy by itself. It moves the trust you already have in a contact onto a key they sent, and no further. A contact whose device is compromised can send a bad key, as they could send a bad message. Certificates and DSA keys are not offered. The guide is in [SSH keys](/docs/ssh-keys/).
