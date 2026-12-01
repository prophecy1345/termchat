# ADR-058: an offline signature on SHA256SUMS

Status: **postponed** by the owner (2026-12-01), see "Why postponed". Русская версия: [058-release-signature.ru.md](058-release-signature.ru.md). Answers the open item in [review-2026-11-29b](../security/review-2026-11-29b.md): `SHA256SUMS` and the archives come from the same GitHub release. No code until it is taken up again.

## Context

`install.sh` downloads an archive and `SHA256SUMS` from the same release and checks one against the other. This catches a truncated or corrupt download. It does not catch replacement of the release: whoever can replace the archive can replace the checksum file too.

The Sigstore build attestations are a second, independent proof that a file came from this repository's release workflow at a known commit. They still depend on GitHub's release and attestation machinery. A signature made by the owner's offline key adds a root of trust that neither a release-only token nor a mirror or cache can produce. The owner has agreed to keep one more key.

## Decision

### 1. Sign with OpenSSH, not with a tool the user must install

Sign exactly one file, the final `SHA256SUMS`, with an Ed25519 SSH key through OpenSSH's complete signature mechanism:

```sh
ssh-keygen -Y sign -f /path/to/termchat-release-ed25519 \
    -n sha256sums@termchat.app SHA256SUMS
```

This writes `SHA256SUMS.sig`. The signer identity is `release@termchat.app`; the namespace is `sha256sums@termchat.app`, so a signature for another purpose cannot be accepted here. Verification is also done entirely by `ssh-keygen`:

```sh
signers=$(mktemp)
awk '{ print "release@termchat.app " $1 " " $2 }' docs/release-key.pub > "$signers"
ssh-keygen -Y verify -f "$signers" -I release@termchat.app \
    -n sha256sums@termchat.app -s SHA256SUMS.sig < SHA256SUMS
rm -f "$signers"
```

No signature parsing or combination of cryptographic primitives in shell, and no `openssl` command assembly (rule 1). The simplest allowed-signers line is deliberate: `-n` already requires the exact namespace, and older OpenSSH versions do not all parse extra allowed-signers options.

Comparison:

| Tool | Verdict |
|---|---|
| **OpenSSH `ssh-keygen -Y sign/verify`** | **Chosen.** Signature support has been in OpenSSH since 8.1 (2019). macOS includes it, most desktop and server Linux installations include `openssh-client`, and Windows 10+ offers it as a system feature. `allowed_signers` pins one key without a keyserver, web of trust, user IDs or a keyring database. Minimal containers and old systems can lack a new enough copy; section 5 covers that. |
| **minisign** | Small and purpose-built for release files, with simple keys and signatures. It is normally absent on macOS, Linux and Windows. Asking a user to install it first creates another bootstrap step and another package to trust. Rejected for the installer. |
| **signify** | Simple and well suited to OpenBSD releases, but not normally present on macOS, most Linux systems or Windows. Rejected for portability. |
| **GPG** | A complete, established tool, but not installed by default on macOS or Windows and often absent on Linux desktops. Its keyrings, user IDs, expiry, subkeys and trust model are much more machinery than one offline release key needs. Rejected. |

Using two formats at once is rejected too: two verifiers double the test matrix and documentation for no extra security.

### 2. Key custody

- The owner generates the real key personally. Agents never generate it and never touch the secret key. Only the owner-supplied public key may enter the repository.
- Key type: Ed25519. A suggested generation command is:

  ```sh
  ssh-keygen -t ed25519 -a 100 \
      -f /path/to/termchat-release-ed25519 \
      -C release@termchat.app
  ```

  The key gets a strong unique passphrase. `-a 100` increases the work needed to brute-force that passphrase if the encrypted key file is stolen.
- The secret key never enters CI, the repository, release artifacts, logs or shell environment. `release.yml` does not sign.
- Keep the encrypted key file on an encrypted removable volume or another offline store, mounted only while signing. Keep one encrypted backup copy in a separate physical place. Store the passphrase separately from both copies. No unencrypted copy is written anywhere.
- After making the backup, restore it once to a temporary folder and compare the derived public key fingerprint with the original. Repeat that check after every rotation.
- Use the key only for termchat release `SHA256SUMS` files. It signs no git commits, email, documents or other files.

There is no useful revocation mechanism for these signatures. Rotation is therefore mostly communication:

- **Theft or compromise of the key or the signing machine:** generate a new key, replace the public key everywhere, distrust the old key for new releases immediately, and announce the rotation in the release notes and the independent channels in section 3. Keep the rotation notice visible for 30 days. There is no period in which the installer accepts both keys after a compromise: that would keep the compromised key useful.
- **Loss without evidence of compromise:** generate a new key and rotate the same way. Old releases remain verifiable with the old public key recorded in their git tags, but the old key signs nothing new.
- If only the encrypted key file is stolen and the passphrase was not exposed, rotation is still the safe default because the passphrase cannot be proven strong enough forever.

### 3. The public key, and the honest limit of this protection

The active public key lives in `docs/release-key.pub`. The same key is embedded in `scripts/install.sh`, shown in the release verification documentation and README, and shown on the website. Its SHA-256 fingerprint is printed by:

```sh
ssh-keygen -lf docs/release-key.pub
```

Publish the full `SHA256:…` fingerprint outside GitHub as well:

- a pinned post in `r/termchat_app`, updated only for a key rotation;
- a post on the owner's public profile outside GitHub, kept current only for rotations (the owner may choose the existing project Threads profile as that announcement profile);
- the F-Droid store text once the F-Droid listing is live, with the fingerprint in the release verification part of the store description.

These channels are comparisons, not perfect roots of trust. Reddit and Threads depend on their own accounts, and F-Droid initially reads store metadata from this repository. Their value is that an attacker has to change several places, some of them cached or reviewed outside GitHub, instead of editing one release.

The hard limit must stay in the documentation: `install.sh`, the website and the README all normally come from the same GitHub account. Whoever takes over that account can replace the public key in all of them. The signature protects against:

- replacement of files in a release without changing the repository, for example through a token limited to releases;
- a mirror or cache serving different release files;
- users who compare the fingerprint through a channel outside GitHub before installing.

It does not protect against a compromised GitHub account that can change both the installer and the embedded key, against compromise of the owner's key or signing machine, or against a rollback achieved by hiding a newer release. It also does not make a malicious but correctly signed release impossible; it only ties the checksum file to the offline key.

### 4. Release checklist

The CI workflow still creates the release as a draft and never sees the key. For each release the owner:

1. Checks that the release workflow is green, including the reproducible-build comparisons.
2. Downloads the draft assets into an empty folder.
3. Verifies the checksums, the Sigstore build attestations and the Android APK certificate as before.
4. Signs the final `SHA256SUMS` with the offline key using the command in section 1.
5. Verifies the produced `SHA256SUMS.sig` locally before upload.
6. Uploads `SHA256SUMS.sig` to the draft, downloads it back once and verifies the downloaded copy against the downloaded `SHA256SUMS`.
7. Only then publishes the release.

After signing, no release asset may be added, replaced or regenerated. If anything changes, the owner regenerates the final `SHA256SUMS`, repeats the checks and signs again. A mistake noticed after publication means a new patch release, not silent replacement.

`release.yml` does not need a production signature-presence check for trust: the manual checklist is the security gate, and CI has no key. Installer tests use a separate, clearly marked test key in phase 2.

### 5. `install.sh` behavior

The POSIX installer keeps the checksum check and adds the signature check before it:

1. Download the archive, `SHA256SUMS` and `SHA256SUMS.sig`.
2. Detect whether the local `ssh-keygen` actually supports `-Y sign/verify`; merely finding an old `ssh-keygen` is not enough. An absent or too-old tool is the “no verifier” case below. A verification failure is never reinterpreted as an old tool.
3. With a working verifier:
   - valid signature: continue to the checksum check;
   - missing or invalid signature: stop with a clear error and install nothing (the only exception is the deliberate legacy case below).
4. Without a working verifier:
   - with `TERMCHAT_REQUIRE_SIGNATURE=1`, stop and explain that OpenSSH is required;
   - otherwise print a visible warning and continue with the checksum-only installation. This is a usability trade-off: OpenSSH is already present for almost every macOS/Linux user of this installer. People who depend on the signature should set `TERMCHAT_REQUIRE_SIGNATURE=1`.
5. Even a valid signature does not replace the checksum: the archive must still match the signed `SHA256SUMS`.
6. `TERMCHAT_BASE_URL` mirrors must mirror `SHA256SUMS.sig` too; the variable never skips verification.

Releases made before this scheme have no signature. To install one deliberately, the user must explicitly ask for it and acknowledge the weaker check:

```sh
curl -fsSL https://raw.githubusercontent.com/prophecy1345/termchat/main/scripts/install.sh |
    TERMCHAT_VERSION=v0.53.0 TERMCHAT_ALLOW_UNSIGNED=1 sh
```

`TERMCHAT_ALLOW_UNSIGNED=1` is accepted only together with an explicit `TERMCHAT_VERSION` and only when the server clearly says the signature file is absent (HTTP 404), not when its download merely fails. It never accepts an invalid signature. This is preferable to silently treating every unsigned release as old, because an attacker could otherwise strip a new signature and downgrade the verification to a warning.

After a key rotation, an older but signed release is outside this legacy path: the current installer deliberately trusts only the current key. Verify such a release manually with the public key recorded at that release's git tag, or use the installer from that tag. Only the latest release is supported.

`install.ps1` is outside this ADR. Windows users can verify the same `SHA256SUMS.sig` manually with a new enough OpenSSH client, but changing the PowerShell installer is a separate step.

### 6. What does not change, and the Homebrew formulas

- Android keeps its own RSA release key and certificate checks (ADR-016). This signature covers distribution of the APK file; it does not replace the APK signature Android uses for installation and updates.
- The F-Droid recipe and its `AllowedAPKSigningKeys` do not change.
- The Homebrew formulas' contents and the protocol, relay and cryptographic code do not change.
- `termchat.rb` and `termchat-gui.rb` are included in `SHA256SUMS` before signing. They are executable installation instructions, not only redundant hashes. There is no circular dependency: the formulas embed the archives' hashes, not their own. The cost is two lines in the checksum file.
- Homebrew itself still installs the copy in `prophecy1345/homebrew-tap` and does not verify `SHA256SUMS.sig`. Signing the release copies therefore does not make Homebrew end-to-end independent of GitHub; it only lets the owner and users compare the tap files with the signed release copies and protects anyone who uses those release copies directly.

### 7. Documents and tests after approval

After approval, implementation updates:

- README.md and README.ru.md;
- `docs/guide/install.md` and `.ru.md`, including manual verification, the fingerprint channels and the unsigned-old-release command;
- `SECURITY.md` with the release-key compromise process;
- `docs/self-host.md` and `.ru.md` where they tell operators to verify a downloaded relay;
- the website's installation/verification text in both languages;
- the release checklist used by the owner.

Tests use only a test key generated into a temporary directory or a clearly marked test fixture. They cover at least: the key embedded in the installer matches `docs/release-key.pub`, a valid signature passes, a changed archive is rejected despite a validly signed checksum file, a checksum file signed by the wrong key is rejected, an invalid signature is never bypassed, a missing signature stops when a verifier exists, the default no-verifier path warns and continues by checksum, and both `TERMCHAT_REQUIRE_SIGNATURE=1` and the legacy unsigned path behave as decided here.

## Why postponed

The design above stands, but the owner postponed it on 2026-12-01: today it protects little and costs something on every release.

- **Release-only access hardly exists.** On GitHub the right to change releases is the same `contents: write` that changes code, for a personal token and for the CI token alike. Whoever can swap an archive can also swap `install.sh` and the key in it.
- **No mirrors or caches yet.** `TERMCHAT_BASE_URL` is almost unused, and few people would check a fingerprint outside GitHub.
- **Other checks already exist.** A hand-swapped archive fails `gh attestation verify`, since only our workflow issues attestations (the check is opt-in). Android is signed with its own key (ADR-016), F-Droid compares a reproducible build, and Homebrew takes its hashes from the tap, which this signature would not cover anyway.
- **The cost is real.** The owner would act on every release, sometimes several a day, and keep, back up and one day rotate one more key, and `install.sh` would gain several paths.

Take it up again when any of these happens: mirrors or third-party packagers ship our files; an independent audit before 1.0 asks for it; or the user base grows enough to be worth attacking. Then decide where the key lives and who signs (the owner by hand, or through ssh-agent for a few minutes per release) before writing code.

## Consequences

- A release-only attacker can no longer change both an archive and its checksum without the offline key.
- Users get a verification path without installing another tool on nearly every macOS/Linux system.
- The owner gains key custody work: backup, passphrase management, rotation and signing every release.
- Systems without a new enough OpenSSH keep today's checksum-only behavior unless the user opts into strict verification. That fallback must be visible and honestly documented.
- Old releases stay unsigned. New installers need the explicit legacy path above to install them.

## Rejected

- **Putting the signing key in CI.** It would make the signature only as strong as the CI secrets and remove the reason for an offline key.
- **Signing every archive separately.** It multiplies files and release work. The signed `SHA256SUMS` already binds every listed artifact to the key, and the checksum then binds the archive to that file.
- **A homemade verification path in shell or openssl.** Rule 1 allows only a complete existing tool.
- **Silent acceptance of unsigned new releases.** It would make stripping the signature an easy downgrade attack.
