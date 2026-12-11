# ADR-070: the state key in Android Keystore

Status: **Accepted (owner, 2026-12-10)**. Date: 2026-12-10. Русская версия: [070-android-keystore.ru.md](070-android-keystore.ru.md). PLAN.md T1. Builds on [ADR-002](002-vodozemac-integration.md) and [ADR-003](003-duress-password.md) (the state file), [ADR-011](011-android-client.md) (Android), [ADR-021](021-lock-timeout.md) (locking), and [ADR-028](028-second-device.md) (several devices). Amends ADR-011 for the local state file only.

## Context

A copy of the Android app's private directory can be taken through root access, an exploit, a forensic image, or a lost backup of the device image. Today that copy is enough for an offline password search: the state file carries two key slots, and each slot can be tested without the phone. Argon2id makes every guess expensive, but it does not make a weak password safe against a copy that is attacked offline.

The current format in `crates/core/src/store.rs` is:

```text
version u16 = 1 | m_kib u32 | t u32 | p u32 | slot | slot | nonce 24 | body
slot = salt 16 | nonce 24 | wrapped 48
wrapped = XChaCha20Poly1305(KEK, DEK or DURESS) + tag
KEK = Argon2id(password, salt, params)
body = XChaCha20Poly1305(DEK, plaintext), with the whole header as AAD
```

In version 1 the first slot's salt also serves as `file_id`, the random public identifier used to recognise a registered backup without opening it. The body key is a random 32-byte DEK. `FileKey` keeps the public header, the DEK in `Zeroizing` memory, the index of the real slot and the KDF parameters while the app is unlocked. Saving does not derive the password again. `rekey` re-wraps the same DEK; `set_duress` rewrites only the other slot. `open` always derives keys for both slots, tries both, and decrypts the body once, so the main, duress and wrong passwords take the same path up to the decision (ADR-003).

`Engine::backup` creates a new password-only file with a fresh DEK; it carries no messages and is meant to open on another device. `engine::restore` checks the backup password in memory, writes those bytes as the state file and opens it. On Android the state is `context.filesDir/state`; only `Start.kt` calls `setup`, `unlock` or `restore`. `ConnectionService` only keeps the process alive while an already unlocked account is in memory, and `WakeService` explicitly does not connect while the app is locked. Neither reopens the state in the background.

The Android manifest already has `android:allowBackup="false"`, and `data_extraction_rules.xml` excludes every domain for both cloud backup and device transfer.

## Rule 1 first: what is and is not cryptography here

There is no home-made cryptography in this proposal:

- no XOR, key splitting, key concatenation or new KDF chain;
- no secret AAD, password-derived GCM nonce, or other use of a primitive outside its ordinary contract;
- no change to Olm, Megolm, the relay protocol or the backup format;
- Android Keystore is used only as the platform's AES-256-GCM AEAD, encrypting and decrypting a small opaque byte string.

The byte string is not a newly invented secret share. It is the two existing slot byte strings of ADR-003, already produced by the current format: password-wrapped DEK material and either random bytes or the password-wrapped duress marker. The password layer remains the existing Argon2id plus XChaCha20-Poly1305 layer. The platform layer only encrypts that finished key blob. Authenticity is checked in two independent places:

1. the AES-GCM tag authenticates the device-bound blob and its public AAD under the Keystore key;
2. the existing XChaCha20-Poly1305 tags authenticate the slot contents under the password-derived keys, and then the state body under the DEK.

This is a deliberate deviation from the initial sketch of wrapping one already derived 32-byte key. The raw-DEK and raw-Argon2id-output variants are rejected below because one platform decryption would bypass the password altogether. The smallest existing object that preserves the password layer is the finished pair of password-wrapped slots. Because both slots are moved as opaque bytes, migration also does not need the unknown duress password.

The owner explicitly approved this design under rule 1 on 2026-12-10: platform envelope encryption of the existing password-wrapped key blob is acceptable because no primitive is altered and no new combination of secrets is invented.

A stronger-sounding design in which *every password guess* needs a Keystore operation cannot be built from the narrow AES envelope alone: the password guess would have to change the input of the Keystore decryption itself (for example as secret AAD or as a password-derived nonce), which is not a standard password-based encryption scheme and is rejected under rule 1. Android does not expose Gatekeeper/Weaver or another hardware-backed verifier for an application-chosen password. It does expose hardware-backed HMAC-SHA256, but that is a generic keyed PRF, not a password verifier; using password-dependent HMAC output as a pepper would be a new composition of primitives, while even a static-pepper variant cannot migrate an existing duress slot; both are rejected for this ADR below. The only platform verifier of this kind is lock-screen user authentication, which is a different password and is also rejected below.

## Decision

### 1. Android protects the local state by default

On Android the local state migrates to device-bound storage automatically when this does not create a new risk of irreversible data loss: for a primary device, only after a backup has already been made (`needs_backup() == false`). Without a backup the state remains version 1, as it is today. There is no switch and no new permanent element in the interface. This is protection of existing data, not a feature the user has to learn (rule 18). The existing backup reminder stays the only visible reminder.

The desktop clients are unchanged. Keychain on macOS, DPAPI on Windows and Secret Service on Linux are later work, not part of this ADR.

### 2. State format version 2: the password slots move into a device-bound blob

A device-bound state has two files:

```text
state:
  version u16 = 2 | m_kib u32 | t u32 | p u32 |
  public slot placeholder | public slot placeholder |
  nonce 24 | body

state.device:
  version u8 = 1 | iv 12 | AES-GCM ciphertext 176 | tag 16
```

Integers in `state` remain little-endian. The `state.device` fields are fixed-width bytes in the order shown.

The key chain is:

```text
Android Keystore device key --AES-GCM open--> the two real slots
entered password + slot salt --Argon2id--> KEK --XChaCha open--> DEK or DURESS
DEK --XChaCha open--> state body and spool records
```

- The two public placeholders are random bytes chosen once at setup or migration and then kept fixed. They keep the shape and length of the file but are never key material. The first placeholder's salt field keeps a random public file identifier at the same offset; in version 2 it is not a password-verification slot, and backups still use their own version-1 identifiers.
- The plaintext of `state.device` is exactly the two real ADR-003 slots, 88 bytes each, 176 bytes in all. Nothing else is added. The main/duress meaning is still learned only by opening them with the password; the plaintext slots are handled as secret because whoever obtains them can attack the password offline.
- The body is still encrypted under the random DEK, with the public version-2 header as AAD. Since the public header does not change when the password changes, ordinary saves touch only `state`; password and duress changes touch only `state.device`. KDF parameter meanings and the existing untrusted-file caps do not change. Using the real slots as body AAD instead is rejected: a password change would then have to replace both files atomically, and neither write order survives a crash in the middle.
- The AAD of the Keystore AES-GCM encryption is the ASCII bytes of `termchat-state-device-v1` followed by the 16-byte public `file_id`. It binds the blob to this state file and is not secret.
- The AES-GCM IV is generated by the platform for every encryption. The randomized-encryption requirement is left at its default (`setRandomizedEncryptionRequired` is not disabled), so caller-supplied encryption IVs are rejected. The tag length is 128 bits.

Why a side file rather than a new header field:

- the state keeps its fixed layout and the body can still be written as one atomic file;
- password changes rewrite only the small side file;
- a backup can remain exactly the portable version-1 format, with no device-bound bytes inside it;
- an old client rejects version 2 instead of silently treating the file as password-only.

Version 2 is only for local state. It is **not** a backup format and is never accepted as a portable backup.

### 3. The Keystore key

The Android implementation uses only platform APIs (`java.security.KeyStore`, `javax.crypto`), no new dependency:

- provider `AndroidKeyStore`, one fixed application-private alias `termchat.state.v1`;
- AES-256, `PURPOSE_ENCRYPT | PURPOSE_DECRYPT`;
- block mode GCM, no padding;
- `setUserAuthenticationRequired(false)`;
- no biometric-enrolment invalidation setting (it applies only to user-authenticated keys);
- `setUnlockedDeviceRequired` is left at its default false (the implementation does not call the API-28 setter on older devices). Requiring an unlocked device would not break the background design in theory, because the key is used only in foreground account operations, but on Android 12-14 these keys have documented lock-screen bugs and can disappear when the lock screen is removed. minSdk is 26, so this availability risk is not worth the small extra protection;
- try `setIsStrongBoxBacked(true)` only on API 28+ when `FEATURE_STRONGBOX_KEYSTORE` is present; on `StrongBoxUnavailableException`, generate the key again without the StrongBox flag. On API 26-27 and on devices without StrongBox the key uses the ordinary hardware-backed Keystore where available. On an emulator or very old device it may be software-backed; nothing is shown to the user, because there is nothing useful for them to choose.

Key material never enters the application process. Plaintext slots do enter it as the result of a decryption operation; they are byte arrays, never `String`, never logged and never put into exception messages. Kotlin overwrites its `ByteArray` after use. This wiping is best effort because UniFFI/JNI and the JVM can make copies the project cannot control; the existing Android memory limitation in the threat model remains honest.

### 4. Unlocking a version-2 state

Unlocking keeps the ADR-003 password logic unchanged after one platform decryption:

1. read `state` and `state.device`;
2. decrypt `state.device` with the Keystore key, obtaining the two real slots;
3. derive Argon2id for both slots, exactly as before;
4. try both slot ciphertexts, exactly as before;
5. decrypt the body once under the DEK, or under a dummy key on failure paths, exactly as before.

The platform decryption is independent of the entered password, so it adds the same time to every attempt and does not by itself distinguish the main, duress or wrong password. The visible behaviour after the decision is unchanged. A missing or malformed `state.device`, a missing Keystore key or an AES-GCM authentication failure is a **corrupt/unavailable device key** error, never `wrong password` and never duress. It erases nothing. The error may say that the state cannot be opened on this device and that a backup is needed; it must not include key bytes or platform exception text that contains them.

### 5. Migration and rollback

A version-1 file still opens exactly as before. Migration on Android depends on where the state came from:

- a primary device migrates only when `needs_backup() == false`, meaning a backup has already been made; without one the file remains version 1 after unlock;
- if a backup is written successfully, migration happens immediately after `backup` while the key is already in memory; otherwise it happens at the next successful unlock;
- a linked ADR-028 device does not require a backup and migrates immediately, because its way back is to remove the device and link it again;
- a new installation starts as version 1 and remains so until its first backup;
- restore from a backup migrates immediately: a successful restore itself means the owner has the portable copy;
- there is no transition back to version 1, even if the backed-up flag is ever reset.

Once the condition is met, migration does the following once:

1. decrypt and parse the old file with the password;
2. choose random public placeholder slots, build the version-2 header and re-encrypt the body once under that public header with the unchanged DEK;
3. encrypt the real slots with Keystore;
4. write `state.device` atomically and sync it;
5. only then write the version-2 `state` atomically and sync it.

This order leaves a usable state after a crash: before the last rename the old version-1 state still opens and the unused side file is harmless; after it, the side file was already written. If migration cannot be completed, the state remains version 1 and migration is tried again on a later unlock.

If platform encryption or the write fails, the state remains version 1 and migration is retried at a later suitable opportunity. A crash may also leave a restored file in version 1 until the next successful unlock; the restore itself has already made migration eligible.

Rollback is one-way: an old app does not open version 2. There is deliberately no automatic conversion back, because that would recreate the offline-copy exposure. The way back is a backup restored by an old or new client, or reinstalling the newer app. A backup made before or after migration opens on any device as before.

Migration cannot erase the past. A forensic image may contain older version-1 blocks from before migration until the flash controller reuses or discards them. For an existing installation the guarantee therefore applies to copies made after migration, not to remnants of copies that were already written. New installations become device-bound only after their first backup; before that their state remains a portable version-1 file.

### 6. Backup, restore and a second device

The backup format does not change:

- `Engine::backup` writes a portable version-1 file protected by the backup password only;
- `state.device` is never part of a backup;
- successfully writing a backup on a primary device is also the trigger for immediate migration of the local state;
- restore on a new phone opens the password-only backup and immediately creates that phone's own Keystore key and `state.device`;
- the relay, the wire protocol and ADR-028 device linking are unchanged.

This is a deliberate availability/confidentiality trade-off. A backup remains usable everywhere, and therefore also remains offline-brute-forceable wherever it is copied. The user must still keep it off the phone and on storage they control. The existing “No backup yet” reminder is sufficient; migration adds no new banner. If the Keystore key is lost, the backup is the only way back for a primary device. A linked device can instead be removed and linked again, as ADR-028 already says.

Android's own cloud backup and device transfer do not carry the state or the side file: `allowBackup` is false and the data-extraction rules exclude all domains.

### 7. Duress, password change and wipe

The duress password keeps the same semantics:

- a version-2 unlock still derives keys for both slots from the entered password and chooses the outcome only after both;
- the duress slot remains indistinguishable from random bytes inside the encrypted side file;
- once duress is recognised, the wipe erases `state`, `state.device`, ordinary temporary files, known backups, settings and Tor state as before;
- Android also deletes the Keystore alias with `KeyStore.deleteEntry`. The engine calls the platform deletion hook before shredding files where possible, without letting a failure stop the shred, and the Android model deletes the same alias defensively when it processes the wipe. Deletion is best effort: even if it fails, the erased side file makes the orphan key useless;
- a corrupt or unavailable device blob is never treated as a duress password. Otherwise deleting or corrupting the side file would itself become an unauthenticated erase trigger.

`rekey` (change the main password) and `set_duress` write new real slots into a newly encrypted `state.device` before the change is committed. Because the public state is unchanged, that side-file write is the commit point; the implementation must treat a rename that landed before a later sync error as success, with the same write-consistency discipline as today's `save_under`. The DEK does not change, so the body and large-document spool records remain readable, as they are today. If writing the new blob fails before the rename, the old password or old duress setting remains the on-disk state and the operation reports an error.

### 8. Rust/Kotlin boundary

`core` remains sans-IO and never calls Android APIs. The necessary change there is representational, not IO: a version-2 `FileKey` must distinguish the public header used as body AAD from the two real slots supplied as bytes. Parsing the fixed-size side file is strict, returns `Result`, and gets negative tests and a fuzz target in the implementation phase.

`engine` still owns state-file IO and atomic writes. Android Keystore is reachable only from Kotlin, so new FFI surface is unavoidable. A smaller-looking `unlock_with_key`, where Kotlin first decrypts the blob and passes plaintext slots to Rust, could open the file in memory but is not enough by itself:

- `rekey` and `set_duress` create new real slots inside `core`/`engine`; handing plaintext slots back for Kotlin to write later separates the Keystore rewrap from the engine's commit step and keeps them exposed longer;
- setup, restore and migration need the same controlled write ordering;
- reconstructing a legacy version-1 file on disk “just for the existing `unlock`” would recreate the exposure this ADR removes.

The proposed narrow interface is therefore a callback object supplied by Kotlin for Android operations such as setup, unlock and restore:

```text
wrap(plaintext slots)   -> device-bound blob
unwrap(device-bound blob) -> plaintext slots
delete()
```

The engine uses it only for the small slot payload. Kotlin implements it in a small `StateKeyStore` class. The exact FFI names are implementation detail, but they must not take key material as `String` and must not expose the plaintext slots to logs or errors. Ordinary non-Android engine use does not need the callback.

### 9. Loss of the Keystore key

With `setUserAuthenticationRequired(false)`, changing the PIN, pattern, password or biometric enrolment is not meant to invalidate the key. The known availability risks are instead:

- factory reset or uninstalling the app (the state is gone with them anyway);
- restoring or moving app data outside termchat's own backup path (the manifest excludes it);
- a Secure Element/TEE failure, a bootloader/root-of-trust change, an operating-system rollback or a vendor bug;
- rare loss or corruption of Keystore state during a system update.

If the key or `state.device` is lost, the correct termchat password is not enough. This is the price of the protection. The state is not erased in that situation; it simply cannot be opened. Recovery is the portable backup, or linking a fresh secondary device when the identity's primary still exists elsewhere. The guide and threat model must say this plainly in the implementation phase.

### 10. Background work

The checked code confirms that the device key is not needed in the background:

- after unlock the DEK is already in `FileKey` memory, and saves use it directly;
- `ConnectionService` contains no engine or file logic; it only keeps the process alive while `Model.account` exists;
- `WakeService` does not connect when the account is locked, precisely because no keys are in memory;
- no Android code outside the start/restore flow calls `unlock`, `setup` or `restore`.

Therefore user authentication is not needed for key use. It would add a lock-screen prompt and availability failure modes without protecting the app password, which is a different secret.

### 11. Brute force on the phone itself, honestly

This design protects a copied version-2 state and side file when the attacker does **not** control the original phone. Without the Keystore key they cannot recover the real slots, so there is no password oracle to attack offline.

It does not make a weak password safe on the phone itself. It also does not provide the stronger per-guess hardware binding that T1 ideally suggests:

- whoever can use the app's Keystore key on the device (root, a compromised app process, or a compromised OS) can decrypt `state.device`;
- because the plaintext is the password-wrapped slots, one such decryption is enough to move those slots elsewhere and then attack the password offline. The attacker does not need one Keystore operation per guess;
- if the attacker can already read the unlocked process memory or the typed password, the additional layer is irrelevant;
- a compromised TEE/StrongBox or device hardware is outside the model.

Thus the accurate statement is narrower than “guessing is possible only on the phone”: guessing is impossible from a post-migration file copy alone, but a one-time privileged Keystore oracle on the phone can turn it back into an offline password search. This limitation is not hidden in the implementation documentation.

A software wrong-attempt counter is not part of this proposal. Android Keystore does not provide a hardware counter for arbitrary application passwords. A counter in app files can be reset or deleted by the same privileged attacker and, if tied to erasing, becomes an easy denial-of-service against the owner. ADR-003 already rejects such a counter for copies. If the owner still wants a visible unlock-delay or an optional wipe-after-N mechanism, it needs a separate explicit decision; nothing of the kind is implemented under this ADR.

### 12. What this protects, in one place

Protects against:

- a post-migration copy of the app's state files without the phone, even when the attacker knows the password is weak;
- accidental inclusion of the local state in Android cloud backup or device transfer (already excluded, and now additionally unusable without the original key);
- casual extraction of the password-verification slots from a forensic image made after migration.

Does not protect against:

- copies, backups or flash remnants written before migration;
- the portable backup file, which remains password-only by design;
- malware or a debugger in the app's process, root use of the Keystore oracle, a compromised OS/TEE, or a physically unlocked app;
- a weak password attacked through the app or after one privileged unwrap;
- loss of the Keystore key, which is an availability risk rather than a confidentiality failure.

## Rejected alternatives

### Keystore encrypts the raw DEK

One privileged decryption would yield the DEK and open the state without any password search at all. Even a copy-protection-only design would then depend entirely on app logic for the password. Rejected.

### Keystore encrypts the Argon2id output

This looks closer to the words “encrypt the derived key”, but it is circular or weaker. If the state still can be opened by deriving the same key from the password, the encrypted copy is not a mandatory part of an offline attack and adds nothing. If the format is rearranged so that the copy is mandatory, a single platform decryption yields that key (or the DEK it protects) without knowing the password. If the derived key is instead used as secret AAD or as a nonce input, every guess can be made to hit Keystore, but that is a non-standard password-verification construction and violates rule 1. Rejected; it is also not simpler than encrypting the existing wrapped slots.

### Hardware-backed HMAC as an Argon2 pepper

A static device pepper looks attractive: Argon2 has a pepper input, and a non-exportable HMAC-SHA256 key in Android Keystore could reproduce that pepper for every unlock. It is not a viable migration format here. Rewrapping a version-1 file for peppered Argon2 means rewrapping both slots. The main slot can be rewrapped after unlock, but the duress slot cannot, because the app never knows the duress password. Leaving that slot unpeppered would create an offline oracle specifically for the duress password and destroy slot indistinguishability; dropping or changing it silently is forbidden.

A password-dependent variant such as HMAC(password) is sometimes suggested to make every guess hit the hardware. That is outside rule 1 for this ADR. If the HMAC output merely becomes the outer encryption key for the slots, wrong guesses fail at that fast outer layer before Argon2, so the memory-hard cost no longer protects the oracle. If the output is instead fed into Argon2's pepper input, using a password-dependent PRF output in that role is a new password-hashing construction, not a finished library protocol. The HMAC result also enters application memory, and Android offers no wrong-attempt counter or guaranteed throttling for `Mac`. Rejected here; a separate owner-approved cryptographic design would be required to reconsider it.

### Keystore encrypts the whole version-1 state file

This is the purest envelope shape and would avoid a version-2 state header, but Android Keystore, especially StrongBox, is a small-secret service rather than a bulk file cipher. It would need a platform round trip for every routine save, while the state can grow large and saves are frequent. It would also pass the whole password-verification ciphertext through the Kotlin/FFI boundary on every save instead of a 176-byte slot payload only when the key slots change. Rejected as the worse availability and memory trade-off.

### Require lock-screen authentication for every key use

This is the only hardware-backed verifier Android exposes, but it verifies the device credential, not the termchat password. It can invalidate keys when the lock screen is removed, requires a secure lock screen, adds a second prompt at unlock, and does not solve brute force by someone who knows the device PIN. The app password remains necessary anyway. Rejected.

### A header field instead of a side file

A field inside the state header would couple every password operation to rewriting the whole state body and would make the portable backup format harder to keep unchanged. The side file is smaller, independently atomic and cleanly absent from backups.

### An opt-in setting

The confidentiality benefit depends on migrating existing state, not on a user discovering a setting. A visible switch would also invite the wrong mental model (“encryption is off” when the password layer is always on). Automatic migration with no new screen is chosen under rule 18, but only after a backup already exists (or the state is known to come from one, or belongs to a linked device). The cost is the availability risk described above, which the backup flow already covers.

## Owner decision

1. Envelope encryption of the existing password-wrapped slots by the platform AEAD is accepted under rule 1.
2. The narrower brute-force guarantee is accepted as honestly stated in sections 11 and 12.
3. Automatic migration is accepted only with the backup restriction described in sections 1 and 5. There are no new screens or banners.
4. There is no wrong-attempt counter; wipe-after-N is not implemented.

## Implementation consequences

- `core`: state format version 2, external-slot parsing, no IO, no `unsafe`, negative tests and fuzz for the fixed-size side-file parser.
- `engine`: migration, atomic write ordering, duress/rekey handling, backup/restore behaviour, tests for legacy files, missing/foreign/truncated side files, password change, duress, backup and restore.
- `ffi`: a byte-oriented device-wrap callback or equivalent narrow calls; no secrets in strings, logs or errors.
- Android: a small `StateKeyStore` class, StrongBox fallback, alias deletion on every wipe, instrumentation/emulator checks.
- Documents: threat model and Android guide in both languages, `CHANGELOG.md` under `## Unreleased` in the implementation phase.
- No relay change and no new dependency.

## Amendment 1: a fresh DEK where a copy could know the old one (accepted, 2026-12-11)

Status: **Accepted (owner, 2026-12-11)**. Source: security audit 2026-12-11, finding 1 ([review-2026-12-11.md](../security/review-2026-12-11.md)).

### Problem

The DEK of a state file never changes today. Three paths hand it to a copy that the platform key does not protect:

1. **Restore.** `restore` writes the backup's own bytes as the state, so the restored state keeps the backup's DEK. Migration (section 5, step 2) keeps that DEK too. Anyone with the backup file and its password can therefore read every later snapshot of `state`, version 2 included, without Keystore.
2. **Migration.** A copy of the version-1 file taken before migration can still be brute-forced offline (that is the gap ADR-070 closes only from migration on). Its password gives the DEK, and the DEK opens every later version-2 body.
3. **Password change in version 1** (desktop, terminal, and Android before its first backup). `rekey` re-wraps the same DEK. An old copy plus the old password still opens the current file, so changing a leaked password does not protect what is written after the change.

Section 7 keeps the DEK in version 2 on purpose, and that stays: an old version-2 snapshot already needs the platform key, so it gives no offline path.

### Decision

1. **New core operation, no new cryptography.** `store::fresh_dek(key, password)`: a new random 32-byte DEK, the real slot re-wrapped under the password exactly as `rekey` does, the duress slot copied unchanged (it wraps the duress marker, not the DEK, so the unknown duress password is not needed). The caller then seals the body under the new key as for any save. Same primitives and layout as ADR-003; only the moment a DEK is created changes.
2. **Restore** (all platforms): the restored state is written under a fresh DEK, not as the backup's bytes. The backup file itself is unchanged and still opens with its password. The duress slot of the backup carries over, so its duress password keeps working on the restored state, as today.
3. **Migration to version 2** takes a fresh DEK in step 2. It needs the password, so migration runs only where the password is in hand: at unlock and at restore. "Migration happens immediately after `backup`" (section 5) becomes "at the next unlock after the first backup". Until then the file stays version 1, as it does today before a backup.
4. **Password change in version 1** also takes a fresh DEK; the body is rewritten anyway in version 1, so the commit is still the one atomic state write. Version 2 is unchanged (section 7).
5. **Spool records keep opening.** Large-document spools (ADR-047) are sealed per record under the DEK of their time. They are not re-sealed: that would mean rewriting up to gigabytes with a crash window. Instead the state body keeps the replaced DEKs in a list, encrypted under the current DEK like everything else in the body. `open_record` tries the current DEK, then the listed ones. The list starts empty on a restore (a backup holds no documents) and otherwise only grows by one 32-byte key per migration or version-1 password change, so it is kept rather than pruned. This adds nothing an attacker could use: whoever can read the body already reads the documents' references and the state, and the old DEK only opens records that the old copy could open anyway.
6. **Not changed:** backup format, version-2 format, duress semantics, the relay and the protocol.

### Tests

- Restore: the restored state does not open with the backup's DEK; a later snapshot of `state` (version 1 and version 2) does not open with it; the backup's duress password still wipes.
- Migration: the version-2 body does not open with the version-1 DEK; a document received before migration still opens after it, also after a restart.
- Version-1 password change: the file after the change does not open with the old DEK; a held document still opens.
- Crash windows: a failure before the state rename leaves the old file opening with the old password.

### Cost

Small: one core function, the key list in the state body, three call sites. No new dependency and no format version.
