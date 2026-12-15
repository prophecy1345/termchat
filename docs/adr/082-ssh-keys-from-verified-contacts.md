# ADR-082: SSH keys and host keys from verified contacts

Status: **accepted 2026-12-15** (owner: questions 1, 4, 5 as proposed; question 2: an unverified contact gets an entry that opens the safety number; question 3: a changed host key may be replaced after a warning, or the person cancels). [Русская версия](082-ssh-keys-from-verified-contacts.ru.md). PLAN I7.

## Context

SSH trusts on first use. The first `ssh new-server` prints a SHA256 fingerprint and asks "yes/no"; almost everyone types yes without comparing. Giving a colleague access means getting their public key over some channel (mail, a chat, a ticket) and pasting it into `authorized_keys`, again without checking where it came from.

termchat.app already has the check both need: a contact whose safety number was compared in person (by numbers or the QR code of ADR-037) is a key we know belongs to that person. A key they send through that chat is as trustworthy as they are.

What the apps do now: a key pasted into a chat is plain text. Copying it into `~/.ssh` is manual and error-prone (a lost character, a line break in the middle, the wrong file).

## Decision

### 1. No new message type: the line is the card

An OpenSSH public key line already says what it is:

```
ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI... alice@laptop              (a user key: authorized_keys)
build.example.org ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...        (a host key: known_hosts)
```

The engine recognises such lines in an ordinary text message. Nothing changes on the wire, `UNDERSTANDS` stays, old clients show the same text. Sending is just sending text:

```sh
cut -d' ' -f1,2 ~/.ssh/id_ed25519.pub | termchat send alice
printf '%s %s\n' "$(hostname -f)" "$(cut -d' ' -f1,2 /etc/ssh/ssh_host_ed25519_key.pub)" | termchat send alice
```

Not chosen: a typed `Body` card. It needs a protocol amendment, a fallback for old clients and a send button somewhere, and it says nothing the line does not.

### 2. Where the action appears

In the terminal app and the desktop app, a message's menu gets **Add to authorized_keys** or **Add to known_hosts** (one entry per recognised line, up to 8) only when all of these hold:

- it is a 1:1 chat with an **accepted, verified** contact, or the Notes chat (your own devices);
- the message was received, not sent by us (Notes: either);
- the message is not in a group or channel: group members are not necessarily verified contacts.

A 1:1 chat with an accepted contact that is **not verified** gets one entry instead, **Verify this contact to add the key**, which opens the safety number screen (the same as the contact's verify action). After verifying, the message's menu offers the key as above.

The check is the contact's `verified` flag, which linked devices share; unlike `ask` (ADR-032), the action does not require the primary device, so a desktop linked to a phone can use it.

Android shows the text as now: a phone has no `~/.ssh`. Nothing appears in the chat itself: no badge, no button outside the menu (rule 18).

A contact vouches for any key they send, whatever its origin. A forwarded message is not marked as forwarded, so the dialog names the contact, not "the key's owner".

### 3. The confirmation

Before anything is written, a dialog shows:

- who sent it and that the contact is verified;
- the exact line that will be written;
- the key's SHA256 fingerprint in the form `ssh` and `ssh-keygen -l` print (`SHA256:` + unpadded Base64 of the key blob's SHA-256), so it can be compared with an `ssh` prompt;
- the target file, `~/.ssh/authorized_keys` or `~/.ssh/known_hosts`;
- for authorized_keys: "This lets whoever holds the private key log in to this account."

Two buttons: **Add** and **Cancel**. No "always".

### 4. What the parser accepts (engine, no IO)

A pure function in `engine`, with negative tests and a fuzz target (rule 4):

- **Key types:** `ssh-ed25519`, `ecdsa-sha2-nistp256`/`384`/`521`, `sk-ssh-ed25519@openssh.com`, `sk-ecdsa-sha2-nistp256@openssh.com`, `ssh-rsa`. No `ssh-dss`, no certificates (`*-cert-v01@openssh.com`).
- **Blob:** strict Base64, at most 16 KiB decoded; it must start with the SSH string of the same type name (the check `ssh-keygen` does). The key itself is not parsed further: OpenSSH does that.
- **Comment:** optional, at most 256 bytes of printable characters; control characters, including CR and tabs, make the line not a key.
- **authorized_keys lines** start with the key type. A line with options (`command=`, `from=`, `environment=`...) is not offered: options change what the key may do, and the person should write those by hand.
- **known_hosts lines** start with one host field: comma-separated hostnames, IPv4 or IPv6 addresses or `[host]:port`, only letters, digits, `.`, `-`, `:`, `[`, `]`, `,`. Not offered: wildcards (`*`, `?`, `!`), hashed hosts (`|1|`), markers (`@cert-authority`, `@revoked`). A wildcard would trust one key for many hosts; a CA marker would trust everything it signs.
- A line is taken only if the whole line matches; text around it in the message is ignored. At most 8 keys per message.

### 5. Writing (client, the only IO)

- `~/.ssh` is created with mode `0700` if missing, the file with `0600`. Existing modes are not touched.
- The file must be a regular file (a symlink is followed only if it ends at a regular file of the same user; otherwise refused with a message).
- **Append** one line, with a newline first if the file does not end in one. Only Replace (below) removes anything.
- **Already there** (same key blob for authorized_keys; same host and key for known_hosts): nothing is written, the dialog says so.
- **known_hosts already has another key of the same type for that host:** this is exactly the case `ssh` warns about loudly, and the dialog does too. It shows the old and the new fingerprint and says: "The host key changed. If you did not expect this, someone may be in the middle." Buttons: **Replace** and **Cancel**, Cancel focused. Replace removes only the plain lines whose host field and key type are the same, keeps every other line byte for byte, and writes the file through a temporary file in `~/.ssh` and a rename, so a crash leaves the old file or the new one. Hashed lines (`|1|`) cannot be matched without HMAC and are left alone; `ssh` accepts a host when any line for it matches, so the new line still works, and the dialog mentions `ssh-keygen -R HOST` for cleaning up.
- The written line is the parsed one, rebuilt from its parts with single spaces: what the dialog showed is what goes to disk.

## Threat model

- **The contact's device is compromised:** the attacker can send a key that you add to authorized_keys after confirming. The same attacker could send you that key by any other channel; the dialog says plainly what adding it means. The safety-number check proves the key belongs to the person's devices, not that the devices are clean.
- **A forged sender:** a message from an unverified contact, a request, a group member or a stranger never gets the action; an unverified contact gets only the way to verify.
- **Social engineering:** "please add this key" is still possible. The dialog names the contact and the effect; termchat.app never adds a key without a click.
- **Writing in the wrong place:** paths are fixed (`~/.ssh/authorized_keys`, `~/.ssh/known_hosts`); a message cannot name a path.
- **Parser bugs:** the parser decides only whether to offer an action and what line to show; fuzzing and negative tests cover it; the line written is exactly the one shown.
- **Metadata:** none new; it is a text message.

## Not a new cryptographic protocol (rule 1)

The trust comes from the existing safety-number verification. SHA-256 for the displayed fingerprint is a display hash, the one OpenSSH uses; `sha2` is already a dependency of `core`, used through it. No new dependency.

## Slices (after approval)

1. Engine: parser, fingerprint, eligibility check; tests and fuzz target.
2. Terminal app and desktop app: menu entries, dialog, writing; tests for append, dedupe, refusal; docs (`docs/guide/ssh-keys.md` EN/RU, recipe in the scripts guide).
