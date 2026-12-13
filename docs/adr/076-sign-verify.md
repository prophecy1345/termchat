# ADR-076 · External signatures with the termchat identity

**Accepted by the owner 2026-12-13** · PLAN.md I13 · [По-русски](076-sign-verify.ru.md)

A release announcement or file can travel outside chat. Anyone can check its bytes offline. Attributing the key to a person requires a separate trust decision.

## 1. Signed bytes

```
text = ASCII("termchat-sign-v1") || 0x00 || UTF8
file = ASCII("termchat-sign-v1") || 0x01 || bytes
```

Use vodozemac `Account::sign` / `Ed25519PublicKey::verify` on the whole concatenation (ordinary Ed25519). The last prefix byte is a mandatory binary mode tag. Version and mode come from the grammar and command below. No filename, armor, prehash or Ed25519ph.

The eight pre-existing signing calls in [core](../../crates/core/src/lib.rs) (`DEVICE_PROOF_CONTEXT` from [proto](../../crates/proto/src/lib.rs))

| Method | Constant | ASCII | Following bytes |
|---|---|---|---|
| `identity` | ID_CONTEXT | `termchat-id-v1` | Curve25519 |
| `signed` | OTK_CONTEXT | `termchat-otk-v1` | OTK / fallback |
| `sign_roster` | ROSTER_CONTEXT | `termchat-roster-v1` | roster |
| `sign_admins` | ADMINS_CONTEXT | `termchat-admins-v1` | AdminList.signed_bytes |
| `sign_moderators` | MODERATORS_CONTEXT | `termchat-moderators-v1` | ModeratorList.signed_bytes |
| `sign_resign` | RESIGN_CONTEXT | `termchat-resign-v1` | Resign.signed_bytes(group) |
| `device_proof` | DEVICE_PROOF_CONTEXT | `termchat-device-v1` | identity + Curve25519 |
| `sign_devices` | DEVICES_CONTEXT | `termchat-devices-v1` | DeviceList.signed_bytes |

Each old prefix is a constant of its own length, immediately followed by data. There is no common width or separator. After `termchat-` the next byte is one of `i,o,r,a,m,d`, never `s`. Neither side can prefix the other. Even attacker-chosen data cannot make the signed inputs identical in either direction. The mode byte also prevents rewrapping text as a file or vice versa. This rules out direct reuse within this set under Ed25519 security assumptions. An unrelated verifier accepting arbitrary raw messages under the same key would lack this protection. Check both prefix directions for future domains.

## 2. Exact format v1

```text
-----BEGIN TERMCHAT SIGNED MESSAGE-----
<body>
-----BEGIN TERMCHAT SIGNATURE-----
Version: 1
Key: <key>
Fingerprint: <fp>
Signature: <sig>
-----END TERMCHAT SIGNATURE-----
```

- Every displayed line ends in one LF, including the last. Detached output is exactly the last six lines. Replace `<body>` with the original UTF-8 bytes. Always add one framing LF before the signature and remove exactly that LF on input. Thus `x` and `x\n` remain distinct. Preserve spaces, tabs and Unicode without normalization. Silent edits must fail. Reject CR (including CRLF), NUL and any body line starting with ASCII `-----` to avoid nested delimiters. Use detached mode for arbitrary bytes.
- Only the exact ASCII literals, order, case and spaces shown. Reject missing, duplicate or unknown fields, other versions, extra bytes on either side and multiple blocks. Use vodozemac's standard unpadded Base64, exact decode and identical re-encoding. Key is 43 characters (32 bytes), signature 86 (64 bytes). Require the exact 35 ASCII bytes of [`fingerprint(Key)`](../../crates/core/src/fingerprint.rs) (six groups of five digits separated by single spaces). Print only the recomputed value.
- Allow 0 through 1 MiB of payload in either mode. Limit each body line to 64 KiB and each framing line to 128 bytes excluding LF. Cap the signature block at 512 bytes and the whole clear message at 1 MiB + 1 KiB. Read at most limit + 1 before rejecting, even on pipes. Enforce bounds again in core. This bounds in-memory copies and leaves room for Base64 plus JSON under the daemon's 2 MiB line cap.

## 3. CLI

```
termchat sign [FILE]
termchat sign --detached FILE
termchat verify [--contacts] [FILE]
termchat verify [--contacts] FILE FILE.tcsig
```

Zero or one operand selects clear text from stdin or FILE. Write signed text to stdout. Detached signing appends `.tcsig` to the path and uses exclusive creation. Verification with two operands reads data then a standalone signature. Never retry in another mode.

Signing requires an unlocked identity via password or daemon. Keep password input separate from payload stdin. Require [`Engine::is_primary()`](../../crates/engine/src/devices.rs) and sign only through the main [`core()`](../../crates/engine/src/engine.rs). A linked device has its own `me()`, while `identity_key()` returns the primary public key. Refuse there, with no forwarding. Exclude per-contact profiles (`me_for`, ADR-014) to avoid exposing a private alias.

Verify locally before any contact lookup. Default to offline verification without unlocking or contacting a daemon. Use `verify --contacts` for explicit local trust lookup via password or daemon. Check the full 32-byte `Contact.key` against current accepted human contacts only. Exclude blocked, pending, own devices, notes, AI and group-only entries. Never infer trust from a name, device membership or fingerprint. Use local verification state even on linked devices. Escape names for terminal output. Never echo payloads.

| Exit | Result |
|---|---|
| 0 | Signed successfully or `good signature from "alice" (verified)` |
| 6 | Valid signature, `not verified` / `not a contact` / `contacts not checked` |
| 7 | Bad signature, fingerprint mismatch or malformed signed input including limit violations |
| 1 / 2 | I/O, unlock, state or signing input error / bad arguments |

Print the fingerprint on every valid signature. Exit 0 for verification means any verified contact. Scripts expecting a specific author must also pin that key.

## 4. Exposure and implementation boundary

From the [threat model](../threat-model.md)

> A public signature permanently links the signed bytes to your main public key. Anyone with its fingerprint or invite can recognize it and correlate posts. Anyone can copy and replay a signature. It cannot be revoked, proves no signing time and does not identify the person holding the key. Compare the fingerprint through an independent trusted channel.

Core handles format, signing and verification without I/O or new dependencies. Use fallible parsing without panic, `unwrap` or `expect`. Engine selects identity and contacts. CLI handles files and help ([`help.rs`](../../crates/client/src/cli/help.rs)). The local [daemon](../../crates/client/src/cli/daemon.rs) accepts only mode and bounded Base64 data for signing, or a public key for lookup. It enforces the same restrictions and constructs the prefix itself. By default the daemon refuses signing and suggests restarting with `termchat daemon --allow-sign`. The daemon holds the identity lock, so a refusal is final. With that flag any process running as the same user can request public signatures over the mode 0600 socket without a password. Lookup needs no such flag. Never log secrets or input in errors. No relay or app UI changes (rule 18).

Stage 2 tests

- Round trips including empty input and final LF, changed bytes, spaces, signature, key and fingerprint, both modes and cross-domain rejection both ways including OTK. Check prefix pairs.
- Fuzz the parser. Cover truncation, extra headers, delimiters, CRLF, malformed Base64 and limit boundaries. Test cryptographic failures outside fuzz builds. Cover trust codes, linked devices, daemon parity and refusal to overwrite.
