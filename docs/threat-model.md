# termchat.app threat model

Status: accepted (M0, 2026-10-15). Русская версия: [threat-model.ru.md](threat-model.ru.md).

## What we protect

- **Message contents.** Only the sender and the recipient know them.
- **Identity keys.** Secret keys never leave the device, except in a
  password-encrypted export.
- **The person.** The project collects no personal data: no name, phone number
  or email. The nickname is visible only to contacts; the relay never learns it.
- **Integrity and authenticity.** The recipient knows who sent a message and
  that it was not altered, replayed or reordered.

## Who sees what

| Party | What it sees |
|---|---|
| Internet provider, Wi-Fi, the network | That the client talks to a relay, when, and how much. Not the contents or the recipients: everything is inside TLS. With Tor on, that the client uses Tor; with Tor bridges (ADR-015), the disguised transport (obfs4, webtunnel, snowflake) instead, which a determined censor can sometimes recognise. |
| Someone with the device's files, without the password | Nothing from the encrypted state file. On Android, file-copy protection of the state turns on at the first unlock after the first backup. While Tor bridges are on, the bridge lines in Arti's own folder (ADR-015), which Arti keeps in the clear. |
| Relay operator (or whoever seizes the server) | Queues, not people (ADR-023): random queue IDs, when each is written to and read, message size rounded up to a bucket, and the queue of undelivered ciphertext. No user keys, no senders, no recipients by name. Which queues belong together only by a shared connection, IP address or timing: the client keeps a connection per contact, and with Tor a circuit per contact, so the first two are hidden; timing is not. IP addresses of live connections (not written to disk by default). When someone wipes their account (not with the duress password), that their queues were deleted together (ADR-009). |
| A contact | The conversation with them. |
| The provider of an AI contact you added (optional, ADR-059) | Everything sent in that AI chat, in plain text to it: what you type, a message you forward there, a file you confirm, and with each request up to the last 6 exchanges of that chat. Also your API key, the model, timing and sizes, and your IP address unless Tor is on. Not your other chats, contacts or keys, and not a file's name. The relay is not involved. Clearing memory or deleting the AI contact does not take back what the provider already has. |
| A stranger with an invite | Can send a contact request to that invite's queue, and nowhere else. Can try to spam it or to exhaust its prekeys; the owner can make a new invite queue, which revokes the old invites. Learns nothing from the relay about anyone else's queues. |

## What is on the relay's disk (ADR-005)

Queues: two random IDs each, the SHA-256 of the owner's token, creation and
last-use times, and its UnifiedPush endpoint if set; public prekeys per queue;
undelivered ciphertext per queue and time (at most 14 days old, deleted as soon
as it is acknowledged); the report log (only texts recipients chose to disclose,
with no queue and no sender). No user keys, message contents, nicknames, IP
addresses, senders, history of delivered messages, or "who wrote to whom".
A relay upgraded from version 1 erases its old database, which held all of
that (ADR-023). If the operator turns on metrics (ADR-052, off by default),
their Prometheus keeps relay-wide counts over time; on a relay with few users
that shows when someone was active, for as long as Prometheus keeps it.

## Protected against

1. **Passive interception:** TLS to the relay and end-to-end encryption (Olm)
   between clients.
2. **A compromised relay:** it stores and forwards ciphertext only.
3. **A man in the middle at first contact:** manual comparison of the safety
   number. Until it is compared, the client marks the contact as not verified.
4. **A long-term key leak:** the Double Ratchet gives forward secrecy (old
   messages stay unreadable) and post-compromise security (the session heals).
5. **Forged, replayed or reordered messages:** authenticated encryption and the
   Olm ratchet state; a session is never built twice from the same first
   message (ADR-019).
6. **Reading or deleting someone else's queue:** it takes the queue's random
   token, which the relay keeps only as a hash (ADR-023).
7. **Spam:** strangers reach only an invite queue, and their first message lands
   in "requests". A contact's queue takes only that contact; blocking deletes
   it. The relay rate-limits writes per queue and new queues per IP. A group
   write is paced once per group, then stored for each reader within its
   quota (ADR-075).
8. **Exhausting one-time prekeys:** a fallback key on the invite queue and a
   per-queue limit.
9. **Queue flooding:** a quota and a TTL per queue; an invite queue paces large envelopes by size, so a flood fills it no faster than with small ones (ADR-050). A relay can still be filled by someone with many addresses or with patience: text keeps working, documents wait, group messages to a reader holding over 1 MiB can be lost. Fresh queues fill a 2 GiB pool of their own first (ADR-055), and one person over Tor can use up the shared budget for new queues over Tor; past it, everyone over Tor pays for a queue with an Equi-X puzzle, about a second on a mid-range phone, so a flood costs CPU time per queue but is not stopped (ADR-056).
10. **Forwarding someone else's ciphertext** (misattribution): the encrypted
    message carries the sender's and recipient's keys and the client checks them.
11. **Revealing the user's IP to the relay and the provider** (optional,
    ADR-004): the client reaches the relay's onion address through built-in Arti
    and never falls back to a direct connection, even if Tor fails to start.
    Without Tor the relay sees the IP.
12. **A tampered release or dependency** (supply chain): attested releases,
    reproducible builds (anyone can rebuild and compare hashes), `cargo vet` and
    `cargo deny` for dependencies.

## Partly protected

- **Message formatting and links.** After decryption, one Rust Markdown
  parser handles up to 16,000 bytes per message in linear time without
  recursion. Display text is cleaned of control characters and bidi overrides.
  Clients draw text and styles locally. HTML tags and remote-image markup
  appear as text. Rendering sends no requests to links, images or preview
  providers. A link shows its full address and copying puts that address
  on the system clipboard, outside encrypted state. A sender can still use a misleading label or
  lookalike characters in an address. A label can itself look like an
  address, as in `[https://bank.example](https://evil.example)`: the real
  address is the one shown after the label, and that is what copying takes. Opening the copied address elsewhere
  can reveal your IP and bypass the app's Tor connection. The relay carries
  the same encrypted message text. [ADR-048](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/048-markdown.md)

- **Metadata.** The relay knows queues, not people (ADR-023), but it still sees:
  - **timing**: when a queue is written to and when it is read, so a message
    into one queue followed by a read from another can link them. Only a
    mixnet with cover traffic hides this (see "Not protected"). When the two
    people use different relays, each relay holds one side only, and linking
    the two takes both operators;
  - **links by connection or IP**: each contact has its own connection and,
    with Tor, its own circuit. Without Tor, the shared IP address shows which
    queues are one person's, and so does the "one connection for all
    contacts" setting, which is off by default;
  - **size** rounded up to a bucket; a document (ADR-017) goes as a run of full
    16 KB messages, so its size shows to about 16 KB; a document over 1 MiB
    (ADR-043) goes as 64 KB parts, a bucket used for nothing else, so the
    relay knows a large document is moving, its size to about 64 KB, and
    when the receiver asked for it;
  - the number of contacts, roughly, from the number of connections that
    come and go together at unlock;
  - **a contact's own relay**: a contact may give an address on a relay they
    run (ADR-023, decision 4). Without Tor, that relay learns your IP address
    and when you are online. With Tor it sees a Tor exit, as ours does.
  **Incognito contacts** (ADR-014) still give one contact an identity of its
  own, so contacts cannot link you to each other by key or fingerprint.
- **Server liveness monitoring** (ADR-031). Regular `watch` heartbeats can
  reveal when a server is active or goes quiet through traffic timing. The
  relay sees encrypted messages and can delay or drop both heartbeats and
  alerts. The watcher needs a separate awake host and synchronized clocks.
- **Delivery and read receipts** (ADR-041). A receipt is an encrypted
  message like any other, but its timing has a shape: a small message
  goes back a few seconds to half a minute after one arrives. Over time
  this lets the relay link two queues as one conversation and see when the
  contact's device is online. Read receipts, off by default, also show
  roughly when they opened the chat. Turning delivery receipts off takes
  this away for the messages you receive. No receipts in groups.
- **Own status** (ADR-068). The line and the do-not-disturb mark are
  end-to-end encrypted content, sent one-to-one only to the contacts who
  know your main identity and read level 15: never to groups, Notes, AI
  contacts or incognito contacts, and the relay cannot read them. Your
  other devices get the write at once. But a change has a shape: within
  about ten minutes of it one small message goes into each contact's
  queue, or rides just before whatever you send them next, so an operator
  watching many queues over time can guess they share a sender and when a
  change happened, as with receipts. Off by default; with the setting off
  nothing is sent or kept. The "Notify during do not disturb" mark never
  leaves the device.
- **Script approvals** (ADR-032). A response must come from the verified
  contact's primary device on its direct queue and match the current
  request's code. Anyone who can send as that device can approve a pending
  request. The script acts on the exit status and defines the step in
  advance. Questions and answers appear as ordinary chat messages. The
  question may also appear in the calling shell or CI logs.
- **Groups** (ADR-027). The relay sees a group queue, how many readers it
  has, and when each message is written and read by each reader: a group's
  size is visible to its operator. Key shares come in bursts when someone
  joins or leaves, which shows membership changes. It cannot read the name,
  the member list or the messages, and does not know who the admin is.
  The main admin assigns mention labels visible within the group (ADR-072),
  and changes travel as ordinary encrypted group messages whose timing,
  padded size and queue fan-out are all the relay sees.
  Channels (ADR-074) sort a group's messages but do not limit who reads
  them: every member reads every channel. The channel id travels inside
  the encryption, in the same group message as the post (ADR-075), so the
  relay sees one write per post whatever its channel.
  Slow mode and stage speakers (ADR-074, I16) are rules the apps keep,
  inside the encryption: the relay sees neither, and a modified client can
  post faster than slow mode allows. The relay refuses a group write over
  20 KiB, a size no app sends (ADR-075 amendment 1).
  A nickname and icon a member chooses inside a group (ADR-067) are visible
  to every member of that group; roles come only from the signed admin and
  moderator lists, never from display names. The main admin can attach one
  emoji pack to a group (ADR-069): it is drawn without a tap, inside that
  group only, and the main admin chooses which pixels the group's
  `:pack/name:` references show. A change is one group message of up to
  16 KiB, so the relay sees a size burst, the same as for a document chunk.
  Members who are not each other's contacts trust the admin's signed list
  for who the others are, until they compare safety numbers. A new member
  reads nothing from before they joined; a removed one nothing after.
  With linked devices, a reader is a device, so the operator sees how many
  devices the members have. A document sent to a group is a run of
  full-size envelopes from one member, stored once per reader until read.
  The admin gets every reader's token from the relay before handing it on,
  so the admin could read (as ciphertext) and delete what waits for a
  member. A reader past its quota or its rate limit loses group messages;
  as in a chat, the gap shows as "messages missing" (ADR-030). "Sent" in a
  group means the relay stored the message for at least one reader, not
  that every member got it. Answers, votes and event changes from two
  devices of one member with the same number keep one of the two: the
  other is lost without a word until the next change.
- **Joining a group with a one-time code** (ADR-078). A stranger may not only
  ask for a contact but request entry into a group. The relay sees queue
  addresses, IPs without Tor, prekey requests, padded sizes, timing, the
  answer queue, reader counts and the key-handout bursts; it can correlate
  join events, delay, reorder, drop or replay traffic, but ordinarily sees
  neither the code nor the group's name, roster or nickname. The relay, or
  anyone else who intercepts the string outside the channel it was sent in,
  can enter first under their own name but cannot impersonate the intended
  joiner: hand the code over privately and compare fingerprints separately.
  Replacing the whole string can lead to a different admin. A malicious
  admin can add accomplices, sign key names wrongly, split or abandon the
  group and disclose its content: the roster's signature is no substitute
  for independent verification. The joiner's linked devices come in
  through the main admin: the joiner's primary sends it their signed device
  list, so the admin learns those device keys, as with a contact's devices,
  and the relay sees one more reader for each. Blocking a member and reporting one are
  local to the device, as with contacts; the relay receives exactly the
  written text, without names or history.
- **Group events** (ADR-066). Titles, places, times, answers and the
  author's time changes are end-to-end encrypted group content, visible to
  every member and to anyone who later reads these devices. Only the author
  writes the time; admins and moderators can remove a whole event through
  ordinary moderation but cannot change it. Reminders are local, but while
  the state is unlocked they disclose the chosen event time on this device.
  On the wire an event time is Unix UTC; the local time zone never leaves
  the device.
- **Several admins** (ADR-042). A group has a main admin and up to three
  more. Every member checks each change against the admin list in force, not
  on the signer's word: another admin can only invite their own contacts and
  step down; only the main admin removes people, names the group, sets its
  timer and makes or removes admins, and nobody can remove the main admin,
  who only leaves or hands over. Every admin holds the queue's token, so each
  can do at the relay what the admin above could: read (as ciphertext) and
  delete what waits for a member, or drop a member's reader and cut them off
  without touching the member list. Cryptography cannot stop that; the member
  is told when the relay no longer knows their reader. A removed admin still
  knows the old queue's token: the group moves to a new queue, and the old one
  lives until every member told of the move through it has shown up on the
  new one, a day at most. Meanwhile that admin could add a reader there and
  read what a member who has not moved yet writes with the old session; a
  client reads what waits for it before it writes, which keeps this narrow.
  To the relay, making an admin looks like nothing, removing one like any
  move. A relay too old for `RemoveReaderAt` makes the old queue go at once,
  and members only another admin knows can then drop out of the group.
  After any member leaves, the others stop writing until the main admin
  moves the group; if the main admin's device is lost, the group then stops
  for good. Only the main admin or whoever invited a member can drop that
  member's devices, and a main admin's token comes only from the main admin
  before them (ADR-042, amendment 4). The main admin also picks the group's pinned message (ADR-064): every member checks the writer against the admin list in force, but a dishonest admin can date a pin up to a day ahead, holding it against pins other devices write meanwhile. A moderation timeout is cooperative rather than cryptographic: honest clients stop offering input and hide what the muted member writes during it, but a modified client can still write. Every device keeps a bounded local record of the moderation actions it verified in a group; the record is never sent and follows the erasure rules of ADR-065.
- **Several devices** (ADR-028). Every device has keys of its own and reads
  everything sent to you, so each one is a way in: a stolen unlocked laptop
  reads like your phone would. Remove a lost device from the main one; it then
  gets nothing new, but keeps what it had. Contacts see how many devices you
  have and their keys. The relay sees a message to you as one write per
  device, and can tie those queues together as yours; without Tor, so can
  your IP addresses. Linking is checked by eye: both screens show the
  identity's fingerprint, and a copied link code shows another one. Each
  device signs that it joins the identity, so a list cannot name a key whose
  holder did not agree (ADR-030). Only the
  main device adds or removes devices; if it is lost, restore it from its
  backup.
- **An identity on a server** (scriptable mode, ADR-024). Its password sits
  next to its state file, so whoever gets root there reads that identity's
  messages and can write as it. It is a separate key with separate queues,
  so it is no way into your main identity; give each server its own. A
  daemon (ADR-029) keeps the password and keys in memory while it runs, and
  any process of its user can send through its socket; other users cannot.
- **Group scripts** (ADR-033). The server has access to the private groups
  its device joins. Same-user processes can read pending group texts through
  the daemon. Scripts can retain plaintext and author fingerprints in logs.
  Known departures and device revocations stop queued old-session group
  sends. The relay can still accept bytes already in transit, and a device
  only acts on membership changes it has learned. A successful send
  confirms relay acceptance. Read markers are saved before output, so a
  crash, broken pipe or slow subscriber can lose script output.
- **Safety-number QR codes** (ADR-037). A scan verifies the contact only on
  the scanning phone and only on an exact match; a mismatch changes nothing.
  It proves as much as comparing the digits by eye, and only for a code shown
  on the other screen in front of you, never one sent over a chat.
- **CI notifications** (ADR-036). CI keeps no identity: it reaches a
  server's CI identity over SSH with a key bound to one forced command and
  recipient. A leaked key sends texts to that recipient, or starts the
  fixed `ask`, but reads nothing. An identity restored from CI secrets on
  every run would reuse Olm message keys, so the guide rules it out.
- **Command reports** (ADR-035). `run` sends the last lines of a command's
  output, so a token or password the command prints ends up in the chat
  history, notifications and, for a group, on every member's device. The
  report leaves out arguments and the environment; it does not look for
  secrets in the output. Use `--lines 0` or `--failures-only` for such
  commands.
- **Monitoring webhooks** (ADR-039). `hook` listens on a local TCP port.
  Its token is a send-only key to the configured routes: a leak lets someone
  post text as the server identity there, nothing more. Another local user
  can connect but gets `401` without the token. Off loopback the token
  crosses the network in the clear unless a TLS proxy stands in front.
  Alert annotations land in the chat history in full.
- **Paging** (ADR-040). Whoever holds a paged contact's unlocked main
  device can acknowledge a page; that only stops the reminders and
  authorizes nothing on the server. The relay sees the rhythm of reminders,
  not their text. Pages live in the daemon's memory and a restart drops them.
- **The start of a new session.** An Olm pre-key message is longer than a normal
  one; the relay can notice. The relay also chooses whether a new session
  starts on a one-time key or on the fallback key. On the fallback key, the
  messages sent before the first reply depend on a key that lives about 30
  days (ADR-019), so a leak of that key within that time exposes them.
- **Physical access to an unlocked device.** Auto-lock after idle time (1 to
  30 minutes, 5 by default, ADR-021) and a lock key: keys and message text are wiped from
  memory and the password is needed. This is best effort: the copies termchat.app
  holds itself are wiped, but libraries (JSON, vodozemac's serialization, the
  interface toolkit, the terminal) make short-lived copies of their own that
  are freed without being wiped. Disappearing messages and "no history" chats
  limit what can be read. No help if the device is taken within those minutes.
- **A relay that drops messages.** It cannot be prevented, but in a chat it is
  noticed: messages carry a sequence number inside the ciphertext, and a gap
  shows as "messages missing", in a chat and in a group (ADR-030). Moving to another relay takes a new invite.
- **A lost device.** Encrypted identity export; the client reminds you on first
  run. Without it the identity cannot be recovered. After a restore, contacts
  see a new-session warning. The backup and its password are the identity:
  whoever restores them reads the chats from then on and, once members' apps
  answer the new sessions, the groups too (ADR-073). The real device sees
  "they restarted the conversation" in each chat.
- **Being forced to give a password.** The duress password (ADR-003)
  irreversibly destroys the data key and shows the first-run screen. A backup's
  password is checked before a restore replaces the state; if the backup was
  written with a duress password and that password is typed, the state, the
  registered backups and the selected file are wiped the same way. Backups
  written without one have no such password. No help if the disk was copied
  before. The code is open, so an adversary knows about the feature. Destroying
  data after a seizure can be a crime and can increase the pressure.
- **Someone glancing at an Android phone (ADR-079).** Opt-in: the launcher icon
  can be `Calculator` or `Notes`, and notifications take that name as their
  title. Android's app list, app info, the store and the header of every
  notification still show termchat.app; opening the icon shows the termchat.app
  unlock screen. An opt-in panic wipe (hold the chat list title for 3 seconds)
  erases the phone like `MOVED`, without telling anyone; the same limits as the
  duress password apply.
- **Interface traces outside encryption (ADR-008).** The settings file (theme,
  sound, mouse) is plain and says that termchat.app is installed; when a custom
  notification sound is chosen, it also contains that file's path, which may
  include the operating-system user name. The path is not in backups and is wiped
  with the data. The window title shows only the unread count. The system
  notification is off by default and always carries one fixed text, because the
  operating system keeps a notification history outside termchat. The card in
  the corner shows the sender's name to whoever sees the screen.
- **A weak storage password.** The client rates strength (`zxcvbn`), rejects weak
  passwords and offers a generated six-word phrase. Argon2id slows brute force.
  No help against a password written next to the computer.

## Not protected

- **Google, for installs from Google Play.** Play App Signing holds a copy of
  the release key (ADR-016), so Google could sign an update, or an APK that
  installs from elsewhere would accept. Install from F-Droid or GitHub and
  compare the fingerprint if that trust is too much.
- **Malware on the device**, a keylogger, a compromised terminal or OS. A program
  running as the user can read memory and keystrokes. We limit the damage: on
  disk everything is encrypted while the client is closed; core dumps are off;
  the TUI uses the alternate screen and leaves no conversation in scrollback.
  But terminal logging (`script`, tmux logs) and screen recording capture text.
- **A global observer** correlating traffic timing. Tor does not stop that; it
  needs a mixnet with cover traffic.
- **Keys in swap and hibernation files.** Locking memory (`mlock`) needs
  `unsafe`, which the project forbids. Use the OS's disk encryption (FileVault,
  BitLocker, LUKS).
- **Windows.** Core-dump suppression and `0600` permissions on the state file
  exist only on Unix. On Windows the file is protected by the password but is
  readable by other processes of the same user, like any file in the profile.
- **Android memory.** Passwords, message text and invites pass through Kotlin
  strings and Compose state, which the JVM does not let the app wipe; Rust
  wipes its own copies. Debug builds allow screenshots (`FLAG_SECURE` is on in
  release builds only). "Stay connected in the background" turns off the
  auto-lock, as the setting says.
- **Copies on someone else's servers.** A backup saved through the Android file
  picker to a cloud folder is erased by a wipe only while the app still has
  access to it, and the provider may keep its own copies. Keep backups on
  storage you control.
- **Android state on a rooted or compromised phone** (ADR-070). From the
  first unlock after the first backup the state's password slots are
  encrypted by an Android Keystore key, so a copy of the files alone is no
  password oracle. Someone who can run code as the app on the phone itself
  (root, an exploit) can ask Keystore once for those slots and then guess the
  password offline. Copies made before that, and the backup file itself, rest
  on the password alone; they open what they held then, not what is written
  later: the state takes a fresh data key at that step and on a restore
  (amendment 1). If the phone loses the Keystore key, only a backup brings
  the account back. Use a long password.
- **Viewing an image** (ADR-044). On the desktop and Android a received image
  is decoded when you click View, by the engine's Rust decoder with limits
  (25 MiB in, 8192 pixels a side, 40 megapixels, or 16/24 on Android phones
  with less memory, 256 MiB of memory), never
  by a system decoder and never without that click. On Android the decoder
  runs in a separate isolated process without access to the account state,
  keys or network; if that process crashes, viewing fails without taking the
  app process down with it. A hostile image still reaches the decoder if you
  view it: memory-safe Rust rules out the buffer overflows behind known
  attacks, but a bug in it cannot be excluded. On Android the pixels may stay
  in memory after the viewer closes, until it is reused.
- **Saved documents and what opens them** (ADR-017). termchat.app never opens
  a received file, but the program that later opens it may have holes, and
  the file may be harmful. A saved file lives outside the encrypted state, so
  a wipe or the duress password does not erase it.
- **A custom notification sound** (ADR-008, amendment 1). termchat treats the
  file as opaque bytes and never decodes it; the external OS player and its
  system libraries decode it in their own process. A malformed file can attack
  that player or decoder, not termchat's process directly; the process boundary
  is the only isolation promised. A contact cannot choose or change the file
  through termchat, but an accepted contact can trigger playback with a message.
- **What a report contains.** The reporter chooses the text it sends (ADR-006);
  the relay cannot prove the reported key wrote it. Operators should treat a
  report as a claim.

## Public signatures (ADR-076)

A public signature permanently links the signed bytes to your main public key. Anyone with its fingerprint or invite can recognize it and correlate posts. Anyone can copy and replay a signature. It cannot be revoked, proves no signing time and does not identify the person holding the key. Compare the fingerprint through an independent trusted channel.

With `termchat daemon --allow-sign`, any process running as you can request these signatures without a password. The daemon refuses by default.

## Secrets shown once (ADR-077)

Show once keeps a secret out of the sender's history, its other devices, search, exports and backups, and wipes it on the receiver's side when it is opened. It does not stop the person who opens it: they can read it aloud, photograph the screen (Android blocks screenshots in release builds; the desktop and the terminal cannot) or run a modified app that keeps it. Until it is opened, it sits in the receiver's encrypted state file like any message, so an unlocked stolen device opens it. Each of the receiver's devices opens its own copy once. To the relay it is an ordinary message.

## Assumptions

- The cryptography of vodozemac and RustCrypto is correct. vodozemac had an
  external audit; our code has not.
- Users compare the safety number over an independent channel (in person, by
  phone).
- The OS's disk encryption is on (otherwise keys may end up in swap).
- The system's random number generator is sound.
