# ADR-078: joining a group with a one-time code

Status: **accepted 2026-12-15** (owner: questions 1, 3 and 5 as proposed; question 2 amended — codes live in the encrypted state file, lock and restart do not expire them; question 4 amended — two slices, see "Slices"). Slice B specified by [amendment 1](#amendment-1-2026-12-14-accepted-by-the-owner-slice-b-the-joiners-linked-devices) 2026-12-14. [Русская версия](078-group-join-code.ru.md). PLAN W9, owner clarification of 2026-12-06.

## Scope and current behaviour

One explicit join admits one identity to **one private group**, including all channels (ADR-074/075), not to anyone's contacts. This narrowly amends CONTRIBUTING rule 16 and ADR-027/042. No public link, directory, broadcast or new private messaging route.

- ADR-013 now uses `Invite` v3 (ADR-023). `Engine::invite` keeps 20 unused codes. `add` checks the address and identity, installs a peer, forgets sessions and creates a pending contact. Pre-key Olm `ContactRequestV2` echoes the secret; a stranger spends it on receipt, before acceptance. Do not call `add` for W9.
- `invite_to_group` requires a writable main-profile contact. `send_invite` uses that chat or its device routes. But **reading and sending do not require mutual contacts**. `know_members` registers keys with `core::add_member`, not `Data.contacts`. `RosterMember` carries Ed25519, Curve25519, nickname and reader `send_id`. `share_key` uses a chat if available, otherwise `ClaimKey` on that reader and a pre-key Olm `GroupKey`. `decrypt_on_reader` recognises the Curve key; `group_key_from` checks membership. Core member sessions today are keyed by device, not group.
- `block` deletes our dedicated contact queue. `report` uses its credentials, then blocks. A group reader serves everyone: deleting it would disconnect the reporter.

## 1. Issuing a code

Only the **main admin's primary device** with current authority and queue access may issue. Helpers keep ordinary contact invitations; moderators cannot invite. One live code or admission per group, five across the device, ten issues per rolling 24 hours per device including revocations. Persist bounded local issue times for pacing. No batch, automatic renewal or reusable mode.

`termchat-group:` plus unpadded base64url of exact postcard `(version=1, relay_url, onion_url, issuer Identity, invite_queue send_id, code[16])`. Reuse invite size, URL, Tor, identity signature and canonical decoding checks, but separate prefix, version and code store. No group id, name, reader token or profile. Prefix substitution must fail. Paste only.

Reuse ADR-013 OS randomness and constant-time equality inside authenticated Olm. No new cryptography or relay operation. **Live codes are kept in the encrypted state file**, as unused contact codes (ADR-013) and unopened secrets (ADR-077): never synced to other devices, stripped from backups (next to `strip_conversations`), zeroized when removed. **Lock and restart do not expire a code** (owner's amendment 2026-12-15: a phone locks within minutes, and a memory-only code would never survive until the friend pastes it). Expiry: at most 24 hours, on elapsed or wall deadline, clock rollback, queue replacement, group move, loss of the main-admin role or leaving the group. The UI shows these limits. Revoke immediately; replacing requires explicit revocation. Secrets never reach logs, errors or Debug output.

## 2. Admission

1. On the primary show the issuer fingerprint. Explain that the group name is not yet known and members will see keys and the chosen group nickname. **Join group** is consent. Reject self, blocked identities and key conflicts. Create one temporary reply queue on the issuer's relay, not a caller-selected callback host. Claim an invite prekey. Send `GroupJoinRequest { identity, code, nickname, level, reply_send_id }` over pre-key Olm to that invite queue. Keep the initiating session and expected issuer for this attempt only. One outgoing attempt; delete reply queue and bootstrap state on completion, cancellation or after 24 hours. Local cancellation cannot recall a request.
2. In core branch after authenticated decryption **before** installing or changing any peer, session, nickname or request. Check recipient, signed identity, sender and Olm Curve binding even for known contacts. Only the primary invite queue accepts requests. Check level, nickname, blocks/rejections, current role, live code and non-membership. No public, legacy or contact bypass. Silently acknowledge invalid attempts without retaining sessions, replying or notifying. Only the issuer's local mapping selects the group.
3. Serialize with revoke and roster changes. Remove the first valid match **before** asynchronous work. Never restore on failure. Persist one pending admission (group, applicant, reply route, isolated Olm state, deadline and progress; no code) before acknowledging or allocating a reader. A failed save stops work. Concurrent copies lose even across restart. Check 32 devices including pending readers at issue, redemption and commit. No seat reservation by code. Full on redemption spends the code and returns `Full` over Olm without a roster. Wait out moves and unconfirmed rosters; recheck authority, conflicts and capacity after `AddReader`. Remove unused grants with `RemoveReaderAt`. A lost grant after allocation may require a move.
4. Add verified keys and the chosen nickname to the signed roster. Follow ADR-042 queue echo and rival-roster rules; retry only the same pending addition if still authorised. Return `GroupJoinResult` on the reply queue over **the initiating Olm session**. Success carries existing `GroupInvite` fields with applicable signed admin chain and moderator list, within the frame budget. Validate session, recipient, issuer as main signer, chain, applicant, reader and relay. Join once. No unsolicited invites or Megolm keys in this result.
5. Persist the encrypted result for retry until relay acceptance or deadline. Acceptance is not delivery. If publication succeeded but delivery failed, flag the member for ordinary removal and move, not silent rollback. On timeout say "No confirmation; check with the admin". Revoke after spend cannot undo membership.

## 3. Group-only sessions and devices

- Scope encrypted local reader Olm state by `(group, remote device)` per local device, apart from chat and bootstrap sessions. Preserve ADR-030 key conflict checks. On upgrade rebuild bindings from verified rosters and signed device lists; renew reader-only sessions from fresh prekeys without deleting chat or own-device sessions. No extra pairwise relay queues.
- Use readers both ways for noncontacts. Bind receiving reader, body group and current sender device. Allow only role-checked group control and catch-up bodies. Never private messages, files, queue offers, contact requests or copies. Bound early keys; install only after membership verification. Only the sender supplies its own Megolm key over Olm; file by group, sender and session. Share from join index, never history. Rotate at 100 messages, seven days or removal. Keep ADR-075 pacing.
- **Devices: see "Slices".** Slice A joins the applicant's primary device only; linked devices follow in slice B.
- On leave, exclusion or device removal stop pending writes and claims. Purge scoped Olm and Megolm state, early keys, retries and grants for the removed scope. Reject stale frames. Main admin removes readers and moves the group; survivors rotate, read before writing and retire the old queue per ADR-042 (within 24 hours). Local leave cannot force an offline admin to finish. Preserve unrelated groups and contacts. Read copies cannot be revoked.
- No person row, direct target, contact search result, contact export, status or automatic verification. Group search and transcripts may show authors. Strip pending admissions, reply routes and reader Olm sessions from backups. Keep encrypted membership only as group data. Restore with verified membership and fresh reader sessions (ADR-073), not contact import. Private chat requires a separate ordinary invite, request and explicit acceptance. Rejection or deletion must not destroy group access.

## Slices (owner's amendment to question 4, 2026-12-15)

- **Slice A (phase 2, now):** only the applicant's primary device joins. Its linked devices do not get the group. The applicant's apps show one line: "Only this device joined. Your other devices will follow in a later version." No `GroupMemberDevices`, `GroupDeviceGrant` or `OwnGroupJoin` for this path. Tags 64 and 65 stay reserved for slice B; no unused types are added. A member who joined with a code is otherwise an ordinary member: key exchange, channels, moderation and removal work as for everyone.
- **Slice B (later, separate task):** the applicant's linked devices, as section 3 of this ADR originally drafted: `GroupMemberDevices` from the member primary to the main admin over reader Olm (owner signature, increasing version, disjoint keys, at most four devices; removals processed first), `GroupDeviceGrant` bound to group and target device, forwarded to that own device over own Olm with `OwnGroupJoin`; the roster and `GroupDevices` are published as usual; session keys are never forwarded; no `LinkedContact` is created. A lost primary can delay updates.

## 4. Visibility, abuse and compatibility

Both sides see roster nickname, ADR-067 override and optional icon, signed roles, device keys and reader addresses. Show an identity fingerprint, unverified unless independently checked. No device labels or contact profile exchange. Apply nickname limits and display cleaning. A nickname proves nothing.

**Block in group** remembers an identity locally across its devices, hides its posts and alerts and refuses private requests from it. Keep key and membership control working. No content inspection or shared reader deletion. Blocking does not stop reading. **Report and block** previews exact selected text and destination. On confirmation send `Report` with our reader `recv_id` and token to the group relay; block locally even on failure. No automatic history or identifiers. Relay checks ownership and connection/queue limits; `termchat-reports.log` stores only `at` and `text` subject to its cap. No attribution, ban or guaranteed recording.

ADR-050 charges one token per started 8 KiB on fallback-key invite queues (burst 30, then one per second; 1,000 envelopes or 10 MiB). Keep requests within the 4 KiB bucket. Local limits cannot prevent forwarding, flooding or prekey exhaustion.

Raise `UNDERSTANDS` from 21 (ADR-077) to **22**. Append `GroupJoinRequest` and `GroupJoinResult` before `Unknown` (tags 62 and 63, `KNOWN_KINDS=64`; 64 and 65 reserved for slice B). Exact bounded decoding; reject wrong routes, trailing bytes, noncanonical encodings, nesting, ordinary chats, Megolm, `Copy` and `Note`. No envelope change. Require 22 on issuer and applicant. Old applicants see invalid invite, never contact fallback. Old members still read unchanged rosters and keys. Everyone sees **anna joined the group**; only issuer and applicant know **joined with a code**. Normal removal works for old clients too.

## 5. Apps

| App | Main admin, group members menu | Applicant, existing add field | Members |
|---|---|---|---|
| Terminal | Group code / Copy / Revoke | Paste, nickname, Join group | Join line; member actions |
| Desktop | Group code / Copy / Revoke | Paste, nickname, Join group | Join line; member menu |
| Android | Group code / Copy / Revoke | Paste, nickname, Join group | Join line; tap member |

Dispatch by prefix before contact handling. Show lifetime, scope and fingerprint. Member actions include fingerprint, Block in group and Report and block. No new tab, banner or automatic link opening.

## 6. Threat model changes for phase 2

Update both threat models: strangers can also request admission. Relay sees queue addresses, IP without Tor, prekey claims, size buckets, timing, reply queue, reader count and key bursts. It can correlate admission, delay, reorder, drop or replay traffic. It does not normally see the code, name, roster or nickname. A relay or anyone obtaining the string externally can race as themselves and join first, not impersonate the holder. Share privately and compare fingerprints separately. Whole-code replacement can lead to another issuer. A dishonest admin can admit accomplices, mislabel keys, fork or strand a group and disclose content. Signed membership is not independent verification. No protection against compromised endpoints, stale views or saved copies.

## 7. Phase 2, slice A after approval

1. `feat(proto)`: prefix, `GroupJoinRequest`/`GroupJoinResult`, contexts and level 22. Pin old tags and maximum sizes. Fuzz codes, bodies, lists, malformed lengths, nesting and trailing bytes.
2. `feat(core)`: branch join requests without installing a contact. Test spoofed identity, wrong recipient, replay and chat preservation. Fuzz pre-key dispatch.
3. `feat(engine)`: issue/revoke/redeem, admission recovery, reader cleanup, roster races. Local relay: strangers exchange messages both ways without history or contacts. Test duplicate, concurrent, expired, revoked, foreign, blocked, full group, lost reply, handover, exit, exclusion and stale writes after rotation.
4. `feat(engine)`: block, report, backup/restore, search/export and separate contact consent. Test journal fields, two shared groups, old clients and failed saves.
5. `feat(ffi)` then separate terminal, desktop and Android commits. Exercise all flows, including the slice-A line about linked devices. Build Android Rust then `compileDebugKotlin`.
6. `docs`: bilingual guides, protocol and threat model, rule clarification, Unreleased and W9 report. Before commits run fmt, strict clippy, workspace tests and deny; ponytail-review each code diff. No push.

Slice B (linked devices) is a separate later task: `GroupMemberDevices`/`GroupDeviceGrant` (tags 64/65), tests for the 32nd/33rd device and a lost primary.

## Questions for the owner — answered 2026-12-15

1. Allow this exception to CONTRIBUTING rule 16 and main primary only? **Yes**; helpers keep contact invitations.
2. ~~24 hours maximum, lost on lock or restart~~ **Amended:** codes live in the encrypted state file; lock and restart do not expire them. Limits as proposed: 24 hours maximum, one per group, five live, ten issues per day per device.
3. Join before learning the name, without a second admin approval? **Yes**, after explicit confirmation with interception warning and fingerprint.
4. ~~Admit primary first and linked devices as space permits?~~ **Amended:** two slices — A joins the primary only, B follows later.
5. Tell only the endpoints a code was used? **Yes**, usual join line for everyone else.

## Amendment 1 (2026-12-14, accepted by the owner): slice B, the joiner's linked devices

**Found in 0.84.0.** The main admin lets linked devices into a group only while every member is known to understand them (`devices_welcome`, ADR-028 point 8), and makes the first helper admin only while every member is known to read admin lists (`admins_welcome`). Both read the level from the contact row. A member who joined with a code has no contact row on the issuer. So after the first code join, no member's new linked device enters that group, the admin's own included, and the first helper admin cannot be made. Fix, with no protocol change: the issuer keeps the level each joiner announced in `GroupJoinRequest` (at least 22) in the group's own data, and both checks read it when there is no contact row. It goes into backups with the group, as membership data.

**Decision for slice B.** `UNDERSTANDS` rises from 22 to **23** (`GROUP_DEVICES_LEVEL`). Two bodies take the reserved tags. Both travel one to one over reader Olm (the group-only sessions of section 3), never in a group message, a `Copy` or a `Note`, never through contacts' chat queues:

1. **`GroupMemberDevices { group, list: DeviceList }`, tag 64**, from the joiner's primary to the group's main admin. The admin takes it only if all of these hold: the sender is a member of `group` with no contact row here; `list.identity` is the sender; `list.check()` passes, and the identity's signature and every device proof verify (ADR-030); at most four devices; `list.no` is higher than the last list known for that member in this group. Anything else is dropped without an answer. A taken list goes through the existing path for a contact's device list (`group_devices_changed`): devices gone from it make the group move without them, new ones get readers up to the 32-device limit, and the roster plus `GroupDevices` are published as usual, so every member learns the devices from the member's own signature. The joiner's primary sends the list when it joins (if it has linked devices), whenever its device list changes, and again at most once a day per group while `GroupDevices` for it does not yet list all its devices (a lost frame, or a main admin on 0.84 who drops the unknown body until updated).
2. **`GroupDeviceGrant { group, device, invite: GroupJoinInvite }`, tag 65**, from the main admin to the joiner's primary, one per new device. `invite.reader` is the reader made for `device`; the roster in it lists the joiner, and the published `GroupDevices` binds `device` to the joiner. The primary checks that `device` is in its own current device list and that the invite passes the same checks as a join result (section 2.4: roster signed, issuer is the main signer, chain, relay). Then it forwards the body unchanged to that device over own-device Olm, as `OwnGroupJoin` travels today. The device takes it only from its own primary and only for itself, and joins with the main admin as the inviter. The group is marked as joined with a code there too, so it is never forwarded again. No session keys are forwarded, no `LinkedContact` is created, and the admin never gets a contact row for the joiner or their devices.

**Compatibility.** A joiner on 0.84 sends no list; nothing changes for them. A main admin on 0.84 drops tag 64 as unknown; the joiner resends daily, so the devices come in after the admin updates. Members on 0.84 read `GroupDevices` and rosters as before. The slice A line "Only this device joined…" is no longer written at all: the joiner does not know the admin's level, so it cannot tell who would need it. With a main admin on 0.84, the joiner's devices come in once the admin updates.

**Limits.** A lost or long-offline primary delays the joiner's device changes, as for contacts. A removed device leaves the group only with the move the admin starts. The 32-device limit counts the joiner's devices like anyone's; devices over the limit are left out and the admin is told, as today.

**Tests.** A joiner with a linked device: the device gets the group and reads and writes in it; a device linked later follows; a removed device makes the group move without it; the 32nd device enters and the 33rd does not. Refused: a list signed by someone else, a lower `no`, a sender who is a contact or not a member, a grant for a device not in the primary's list, a grant from anyone but the own primary, tags 64/65 in a group message, a `Copy` or a `Note`. After a code join, a member's new linked device still enters the group (the 0.84.0 regression).
