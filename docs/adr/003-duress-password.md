# ADR-003: duress password

Status: accepted; section "Backups on this device" accepted 2026-10-17; amendment 1 accepted by the owner 2026-12-01; amendment 2 accepted by the owner 2026-12-01. Date: 2026-10-15. Русская версия: [003-duress-password.ru.md](003-duress-password.ru.md).

## Context

A user's device is seized and a password is demanded. We want a second password
that irreversibly destroys the data, after which the app looks freshly
installed.

## Decision

### File format: a data key and two slots

```
Header {
    version: u16,
    argon2: { m_kib: u32, t: u32, p: u32 },  // shared by both slots
    slots: [Slot; 2],          // always two, in random order
}
Slot {
    salt: [u8; 16],            // for Argon2id
    nonce: [u8; 24],
    wrapped: [u8; 48],         // XChaCha20Poly1305(KEK, 32 bytes) + 16-byte tag
}
Body: XChaCha20Poly1305(DEK, data)
```

- Data is encrypted with a random key, the **DEK**, not with the password key.
- **Main password slot:** `wrapped` = the DEK encrypted with
  `KEK = Argon2id(password, salt)`.
- **Duress password slot:** `wrapped` = a fixed 32-byte marker
  `termchat-duress-marker-v1`, encrypted with the key from the duress password.
  Duress is recognised only by this marker. (Refined in M4: the first idea, "a
  slot opened but the body did not decrypt, so it is duress", would have erased
  the data of a corrupted file opened with the right main password. That case is
  now `CorruptState`, with no erasing.)
- **No duress password set:** the second slot is filled with random bytes. It
  cannot be told apart from a real slot: AEAD ciphertext looks random.
- Changing a password re-encrypts only its slot; the data is not touched.

### Checking a password
- Argon2id is **always computed for both slots**; the decision is made only after
  both.
- The file body is decrypted exactly once on every path; if no slot opened, a
  dummy key is used.
- Remaining difference (found by a test in M4): on success the AEAD also runs the
  ChaCha20 keystream over the body; on failure it stops at the tag check. The
  difference grows with the file size: a few milliseconds per megabyte against
  about a second of Argon2. Accepted: after the duress password erasing starts at
  once, and that is visible from the behaviour anyway.
- The slot order is random, so the position gives nothing away either.
- Cost: unlocking takes twice as long. With 64 MiB and 3 iterations that is a
  fraction of a second.

### Destruction (crypto-erase)
When the duress password is entered, before anything is shown:
1. The whole file is overwritten with random bytes, `fsync`ed and deleted.
2. Leftovers on SSDs: the controller may write the new bytes elsewhere, and old
   copies of the file (from every save) live on until TRIM. They can be read only
   with the **main** password, which the duress password does not reveal. So
   against being forced to give the duress password, erasing works. A lab that
   images the flash chips and later learns the main password could recover the
   data. Protection: the OS's disk encryption (FileVault, BitLocker, LUKS).
3. Keys are wiped from memory (`zeroize`).
4. The interface settings file and the Tor directory (`arti/`, ADR-004) are
   deleted too: the first holds nothing secret, the second shows that termchat
   was used over Tor. Arti may still flush its state while the wipe runs, so
   the client deletes the directory again on the next start that finds no
   state file; a fresh install has nothing there.
5. The client shows the first-run screen, with no "data erased" or "wrong
   password" message.
6. Nothing goes to the network: no goodbye to contacts, no `Unregister`
   (ADR-009). The relay forgets the key once it has been idle for 90 days.

The same works on the auto-lock screen.

### Backups on this device (accepted 2026-10-17)
A backup left on the same disk survives the erase, opens with a password that
can be forced out too, and shows that termchat was used. So:

1. **The client remembers where backups are.** Writing a backup (Ctrl+P, b)
   and restoring from one (Ctrl+B) add a line to `backups` next to the state
   file: the file's path and the salt of its first slot (16 random bytes, in
   the file's header anyway). The duress password does not open the state
   file, so this list has to be readable without the main password: it is a
   plain file, mode 0600.
2. **Every wipe erases them:** duress, `WIPE` and `MOVED` (ADR-009) alike. For
   each line, if the file at that path exists and its header carries the same
   salt, it is overwritten, `fsync`ed and deleted, like the state file; then
   `backups` itself goes the same way. A missing file, a different file at the
   path or an unmounted USB stick is skipped silently. The salt check keeps a
   planted line from erasing an unrelated file.
3. **No default path.** The backup form no longer offers `~/termchat-backup`:
   the user types where it goes.
4. **A warning after writing:** "Move it off this device. A wipe erases it only
   while it stays at this path."

What this does not do, honestly:
- A copy the user moved, renamed or copied elsewhere is not known and not
  touched. That is the point: it is how they get their identity back.
- A backup on a USB stick that is plugged in during the wipe is erased.
- `backups` names where backups live (for example `/Volumes/USB/tc`) to
  anyone who reads the disk before a wipe. It holds no key material.
- On an SSD the overwritten blocks may survive until TRIM (point 2 above);
  they are encrypted with the backup password.

### Settings
- Off by default; turned on in the settings.
- When turning it on, the client shows the warning below and asks for
  confirmation.
- The duress password must differ clearly from the main one: not a prefix, not
  one character apart, or a typo would destroy the data. Checked with Levenshtein
  distance (at least 4) and `zxcvbn`.

## Limitations (stated in the README and in the warning)

1. **No help against a copied disk.** If a copy was made before the password was
   entered, the main password opens the copy. It works only when the password is
   typed on the device itself.
2. **The code is open.** An adversary knows about the feature. An empty app after
   the password can reveal that it was a trap.
3. **Legal risk.** In many countries destroying data after a seizure is
   punishable as destroying evidence or obstruction. Users decide for themselves.
4. **Physical risk.** Having found the deception, the adversary may increase the
   pressure.
5. **Backups elsewhere.** Only backups at the path the client wrote or restored them from are erased (see "Backups on this device"); copies moved elsewhere survive.
6. **The relay and contacts** do not learn about the erasing. Messages that
   arrive later have no one to decrypt them.

## Rejected

- **A decoy profile** (a second password opens a fake profile). Stronger against
  coercion, but three to four times more complex: fixed-size files, real data
  indistinguishable from noise, a "lived-in" fake profile. Possible later; the
  two-slot format allows it.
- **Plain deletion without crypto-erase.** On SSDs the data physically remains.

## Consequences

- Changes the storage format of ADR-002: a DEK with two slots instead of a
  password-derived key. ADR-002's storage sections were updated.
- Implemented in M4. Tests: both passwords take the same time (within noise);
  after the duress password the main password no longer opens the file; a file
  without duress is structurally indistinguishable from one with it.

## Amendment 1 (2026-12-01, accepted by the owner): password on restore

Finding 8 of the [2026-11-25 review](../security/review-2026-11-25.md): restore checked only the header and never asked for the backup's password. A backup whose password was forgotten or mistyped was installed silently, and the mistake appeared only at the next unlock, after the previous state had already been replaced. This amendment decides when the password is checked and what the duress password means in the restore form.

### Decision

1. **Ask before writing.** The restore form takes both the backup file and its password. The file is opened in memory before anything is written; the state on disk is replaced only after the password opens it and it parses as a termchat.app state. A restore that fails the format or password check writes nothing and adds nothing to `backups`.
2. **The main password** installs the backup and opens it unlocked at once. There is no second password prompt: it would repeat the same proof with the same input and cost another two Argon2id computations, without testing anything new or adding a security boundary. The one check is the same full check as at unlock: Argon2id is computed for both slots and the body is decrypted once.
3. **A backup's duress password, when the file has such a slot, acts as at unlock (variant a).** Before anything is shown, the client wipes the state on this device (if any), the files this ADR wipes, every registered backup, and the selected backup itself, whether or not it was registered yet. Before erasing that selected file, its header is read again and the salt of its first slot must match the file that was opened, as for entries in `backups`; on a mismatch the file is left untouched. On Android this covers the picked document's SAF URI and the temporary copy made for reading it. The wipe is best effort, as before: a read-only stick, a cloud copy the OS or provider does not really delete, or a copy made elsewhere survives. Then the first-run screen is shown, with no "wrong password" or "data erased" message. Nothing goes to the network.
4. **A wrong password installs nothing and erases nothing.** Except for the duress password (point 3), every password that does not open the DEK gets the same text as at unlock, `wrong password`. There is no attempt counter: the file is in the user's hands, and a counter is bypassed by copying it. Argon2id and the password strength rules remain the real cost.
5. **Time and memory.** Restore costs one unlock (two Argon2id computations), not two. The password is handled in `Zeroizing` memory where the platform permits, and never goes to logs, errors or panic messages (rule 6).
6. **Compatibility.** The file format does not change, and the protocol and relay are untouched. Old backups open the same way. Clients older than this amendment still restore without checking the password first; the fix needs the update.
7. **CLI.** There is no restore command in the CLI today. If one appears, it takes the password through `--password-file` or `--password-stdin`, like the other commands, never as a command-line argument or an environment variable.

### Why variant (a) for the duress password

- **(a) Erase as at unlock.** This is the only variant that still does the job when someone is forced to restore a backup from a USB stick on a foreign device: the selected copy is destroyed too, so it cannot simply be tried again with the main password. The answer and the time differ from a wrong password because the wipe itself is visible, but this ADR already accepts that: the empty first-run screen may reveal that the trap was used. The slot check still costs the same before the decision because both Argon2id computations always run.
- **(b) The same error as a wrong password.** This keeps the wrong and duress passwords indistinguishable in answer and time, as a non-erasing variant must, but it protects nothing: the backup file survives, and whoever controls the device can copy it before or during the restore or force another attempt. It makes the duress password useless in exactly the situation it is meant for.
- **(c) Install now, erase at the next unlock.** The weakest of the three: it leaves a working copy on the device for a while, its behavior depends on what is typed next, and an observer can use that window to copy the state or stop the erase.

None of the variants helps if the backup or the disk was copied before the password was typed, or if malware records the password itself. That limitation of this ADR is unchanged.

### Acceptance

- The main password installs the backup and opens it without a second prompt.
- A wrong password leaves the state file byte for byte as it was, writes no `backups` entry and answers exactly as a wrong password at unlock.
- For a backup written with a duress password, that password wipes the state, the selected backup and the registered backups before the first-run screen is shown; the selected backup is erased only if its first-slot salt still matches after being read again.
- A file that is not a termchat.app backup is still rejected before any write.
- For the main, duress and wrong passwords alike, both Argon2id computations finish before the outcome is chosen.

## Amendment 2 (2026-12-01, accepted by the owner): duress password in a backup

Amendment 1 made the duress branch of restore depend on the backup's second slot, but the backup writer always generated that slot at random. As a result no backup written by the client could actually carry a duress password. This amendment gives a backup its own optional duress slot without changing the file format.

### Decision

1. **The backup form** gets optional hidden fields `Duress password` and `Repeat duress password`; the repeat is required only when the first is filled. Empty means the second slot is random, as before. When filled, the slot is set with the existing `core::store::set_duress`; there are no new primitives and no format change. A file with a duress slot is indistinguishable from one without it, which is already a property of the format. The repeat is a deliberate addition to the one-field sketch: a typo cannot be detected later without erasing the copy, so it needs the same confirmation as the backup password and the device's duress password.
2. **Checks.** The backup's duress password must not be the backup's password and must satisfy the same rules as the device's duress password: a Levenshtein distance of at least 4 from the backup password and the same strength check (`password::weakness`, with the backup password and the nickname as user inputs). Reuse the same checking functions rather than copying their rules.
3. **The device password is not carried over.** The engine does not store it and must not start storing it. The backup's duress password is typed separately and may be the same as the device's duress password: the owner can choose one input that erases both the device and this copy, or different ones. Nothing in the file says which choice was made. Because the engine never has the device password when writing the copy, it cannot check the copy's passwords against it. Restore, however, installs the backup file as the state file: both slots move with it, so after a restore the backup password unlocks the device and the backup's duress password, if set, wipes it at the unlock screen until they are changed in settings.
4. **Warning after writing.** Beside the existing advice to move the copy away, the client says: `The backup's duress password erases it on restore.` The warning is shown only when such a password was set; an empty field needs no warning.
5. **CLI.** There is no backup command in the CLI today. If one appears, both the backup password and its optional duress password come from files or stdin, like the other passwords, never as command-line arguments or environment variables.
6. **Honest limits.** The duress password cannot protect a copy that was copied beforehand. Old backups without the slot stay without it; to gain one, a backup has to be written again. Writing a backup with such a slot does not prove the user has a duress password, because the second slot is indistinguishable from random bytes.

### Acceptance

- A backup written with an empty duress field behaves as before; a mismatched repeat is rejected before anything is written.
- A backup written with a duress password restores with its main password; typing the backup's duress password on restore wipes the state and the selected backup under the rules of amendment 1.
- After a restore, the backup password unlocks the device and the backup's duress password, if set, wipes it at the unlock screen until they are changed in settings.
- A duress password equal to the backup's password is rejected before anything is written, as are weak passwords and passwords too close to the backup's password.
- The file format, protocol and relay do not change.
