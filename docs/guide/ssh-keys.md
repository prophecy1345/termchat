---
title: "termchat.app and SSH: add a key or a host key from a verified contact"
description: "Send an SSH public key or a server's host key through termchat.app and add it to authorized_keys or known_hosts with one confirmation, only from a contact whose safety number you compared."
---

# SSH keys

The first `ssh` to a new server asks you to trust a fingerprint, and most people type yes without checking it. Giving someone access means getting their public key from somewhere and pasting it into `authorized_keys`. termchat.app can carry both, from a contact you have verified, and put the line in the right file for you.

It works in the terminal app and the desktop app. Android shows the key as ordinary text: a phone has no `~/.ssh`.

## Sending a key

A key is ordinary text. Send the line as it is:

```sh
# your public key, for someone who will let you log in
cut -d' ' -f1,2 ~/.ssh/id_ed25519.pub | termchat send alice

# a server's host key, for someone who will connect to it
printf '%s %s\n' "$(hostname -f)" "$(cut -d' ' -f1,2 /etc/ssh/ssh_host_ed25519_key.pub)" | termchat send alice
```

You can also paste it into a chat. Each key must be on a line of its own. One message offers up to 8 keys.

The first form is a line for `authorized_keys`: `ssh-ed25519 AAAA… comment`. The second is a line for `known_hosts`: `host ssh-ed25519 AAAA…`, where the host may be several names or addresses separated by commas, or `[host]:port`.

## Adding a key you received

1. Pick the message: in the terminal app select it, in the desktop app right-click it.
2. Terminal: press **K**. Desktop: **Add SSH key**.
3. Read the window. It shows who sent the key, the exact line, the key's `SHA256:` fingerprint (the same one `ssh` and `ssh-keygen -l` print) and the file it goes to.
4. Terminal: **y** adds it, **Tab** shows the next key, **Esc** cancels. Desktop: **Add** or **Cancel**.

The line is added at the end of `~/.ssh/authorized_keys` or `~/.ssh/known_hosts`. If `~/.ssh` or the file is missing, it is created so that only you can read it (`0700` and `0600`). If the key is already there, nothing is written.

Adding a key to `authorized_keys` lets whoever holds its private key log in to your account. Add only keys you asked for.

## Only from verified contacts

The entry appears only for a message from a contact you have verified by comparing safety numbers ([Contacts](contacts.md)), or in your Notes, where only your own devices write. For an accepted contact you have not verified yet, the entry is **Verify this contact to add the key** and opens the safety number. Group messages, requests from strangers and your own messages never offer it.

Verifying proves the key came from that person's devices. It does not prove the devices are clean, and it does not stop someone from asking you to add a key you did not expect.

## When a host key changed

If `known_hosts` already has a different key of the same type for that host, the window says so in red and shows the old fingerprint next to the new one. This is the case `ssh` warns about: a reinstalled server, or someone in the middle. **Cancel** is the default. **Replace** (terminal: **r**) removes the old line and writes the new one; every other line stays as it was. Hashed lines (`|1|…`) cannot be matched by name and stay; remove them with `ssh-keygen -R HOST`.

## What is never offered

- Lines with options such as `command=`, `from=`, `restrict` or `no-pty`: write those by hand.
- Host fields with wildcards (`*`, `?`, `!`), hashed hosts and the markers `@cert-authority` and `@revoked`.
- DSA keys and SSH certificates.

Supported key types: `ssh-ed25519`, `ecdsa-sha2-nistp256`, `-nistp384`, `-nistp521`, `sk-ssh-ed25519@openssh.com`, `sk-ecdsa-sha2-nistp256@openssh.com` and `ssh-rsa`.
