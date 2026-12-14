# ADR-075: channel posts in one frame, one pace for group fan-out

Status: **accepted 2026-12-12** (owner: yes to both questions). Date: 2026-12-12. Русская версия: [075-group-fan-out-pace.ru.md](075-group-fan-out-pace.ru.md). PLAN.md W1b. Amends section 3 of [ADR-074](074-group-channels.md). Follows the audit of 2026-12-12 ([report](../security/review-2026-12-12.md), finding 1). Builds on [ADR-027](027-small-private-groups.md) and [ADR-050](050-invite-queue-pace.md).

## Context

ADR-074 sends a post to a channel other than `#general` as two group writes: the `ChannelOf` tag, then the unchanged content. It chose the pair so that apps up to 0.73.0 still read the content. A receiver files the content under the channel only when the tag came first.

The audit sent 51 posts to `#dev` through a local relay. Some landed in `#general`. Two causes were found:

1. **The sender put out every tag at once.** A receiver keeps 50 tags per device. Since 8a5516a at most 8 tags are out before their content.
2. **The relay can drop one frame for one reader.** A group write passes the group's own rate check (`g.sends`: burst 30, then 1 per second), then, in `admit`, each reader queue's own check with the same rate. A refusal at the second check skips only that reader. The write is still `Accepted`, and the sender never learns about the skip. A group reader is its own queue, written only by the group's fan-out, so the second check repeats the first. Its bucket is created and refilled at other times, so it can be empty while the group's is not. Then one frame of a burst is lost for one reader. A lost tag puts its content in `#general` on that device. A lost content frame disappears for that reader without a trace.

An experiment confirmed cause 2. With the reader check off, all 51 posts reached `#dev` for both readers.

The owner decided on 2026-12-12 that the app has very few users. Keeping old apps reading channel posts is not worth a second frame. W1 is not released yet, so its wire format can still change.

## Decision

### 1. One frame per channel post

Replace `ChannelOf` (kind 58, never released) with a wrapper under the same kind:

```rust
InChannel { channel: [u8; 16], body: Vec<u8> }
```

- `body` is the exact postcard encoding of one `Body`, decoded separately with `decode_exact`. The type is not recursive, so no nesting depth reaches the decoder.
- The inner body may only be `Message`, `Poll`, `Event`, or `File` with `index == 0`. Anything else, an inner `InChannel`, a zero or unknown-format `channel`, trailing bytes or a noncanonical encoding rejects the frame.
- Only inside Megolm. Rejected one to one, inside `Copy` and inside `Note`, as `ChannelOf` was.
- A post to `#general` stays a plain body, as before. The later chunks of a file stay plain `File` bodies and join the row that chunk zero opened.
- Replies, edits, deletes, reactions, votes and changes follow their target as in ADR-074 section 5. A reply to a channel post is wrapped in the same channel.
- Size: the wrapper adds 16 bytes plus the length prefix. The largest text (16,000 bytes) and the largest file chunk (16,000 bytes and a 255-byte name) still fit the 16,384-byte bucket. A test pins both at the maximum.

The receiver decodes the inner body and handles it exactly as today, with the channel known at once. No pending state, no wait for `Accepted` before the content, no second frame.

**Removed:** `ChannelOf`, `ChannelTarget`, pending tags and their limits (`MAX_PENDING_CHANNEL_TAGS`, `CHANNEL_TAG_TTL`), the sender's tag state (`channel_tag_waiting`, `channel_tag_ready`, `MAX_TAGS_IN_FLIGHT`), and the tag paths in `flush_group`, `send_group_chunks`, `Accepted`, `Error` and `Disconnected`. The early-frame cap returns to 50 frames, as before ADR-074, since no pair needs room.

**Old apps.** Up to 0.73.0 an app skips `InChannel` as an unknown kind without a gap ([ADR-030](030-keys-by-someones-word.md) amendment 1). Its user sees `#general` and nothing from other channels. The guide says so. Level 18 now means this format.

### 2. Group fan-out does not pace each reader

In the group branch of `ClientFrame::Send`, `admit` skips the reader's rate check (`q.sends`, `q.parts`) and takes nothing from that bucket. The group's own rate check before fan-out stays, and so do each reader's quota (`queue_envelopes` 1,000, `queue_bytes` 10 MiB), the relay-wide byte limit with fair share, and the young-queue pool of [ADR-055](055-relay-fill.md). A direct write by a queue's own `send_id`, including an invite queue under ADR-050, keeps its per-queue pacing.

This keeps every group message, in any channel, from being dropped for one reader by a rate check that only repeated the group's.

## Why it is safe

- The new body is decoded with the same exact, bounded decoder, one level deep. No new cryptography, key or dependency.
- The rate a group can push into one reader stays the group's rate. A device in many groups gets each group's rate, as it could before; each group needs its own accepted invitation. Quotas still bound what waits, relay-wide limits still bound the disk.
- The relay sees one frame per post instead of two, so a channel post no longer stands out as a small frame followed by content.

## What stays

- A reader whose queue is full (offline long enough for 1,000 envelopes or 10 MiB) can still miss frames, as under ADR-030. A whole post is then missing, never moved to another channel.
- A relay running an older version keeps the per-reader check. termchat.app's relay is deployed with every release.

## Rejected alternatives

- **Keep the pair and fix only the relay.** It leaves the extra frame, the pending state and the quota case where a tag and its content part ways.
- **A channel field in `Message`, `Poll`, `Event` and `File`.** Exact decoding would make old apps lose every group message, `#general` included.
- **A recursive `Box<Body>` wrapper.** Postcard would recurse into nested wrappers before any check; the depth crash of 2026-11-29 came from that pattern.
- **Refuse the whole group write when one reader refuses.** One full reader would stop the group for everyone (ADR-027).

## Required tests

1. Round-trip `InChannel` with each allowed inner kind. Reject every other inner kind, a nested wrapper, zero channel, trailing bytes, truncation, noncanonical bytes and use outside Megolm. Pin kind 58. Fuzz the decoder with the inner decode.
2. Largest text and largest file chunk zero in a channel fit the bucket.
3. A channel post, reply, poll, event and document reach another device in their channel; later chunks join the file. An old decoder skips the wrapper and reads the next message.
4. `a_channel_burst_keeps_every_row_in_its_channel` runs without `#[ignore]` and passes.
5. Relay: a group write with an empty reader bucket reaches every reader; a direct write to that queue is still refused.

## Implementation estimate

About 300–500 lines changed, most of them removed: proto 80–120, engine send and receive minus the tag machinery, relay about 40, tests. No change in FFI or the three interfaces. Guides: `docs/guide/messages*.md` loses the sentence on the extra send and says that apps older than 0.74.0 see only `#general`. Threat model (en+ru): the channel paragraph loses the extra write; item 7 says a group write is paced per group, then stored for each reader within its quota.

## Questions for the owner

1. One frame per channel post now, with apps up to 0.73.0 seeing only `#general`?
2. Remove the per-reader rate check from group fan-out only, keeping quotas and the group's own rate?

## Amendment 1 (2026-12-14, accepted by the owner): a size cap on group writes

Audit 2026-12-14, finding 5 ([report](../security/review-2026-12-14.md)). A group write is paced once, by the group: one token from `g.sends` (burst 30, then 1 per second), whatever its size. The relay then stores it once per reader, up to 32. The relay accepts any envelope up to `MAX_BODY_BYTES` (68 KiB), although no valid group write is that large. A member with a modified client, or anyone holding a group's `send_id`, can send a burst of 30 frames of 68 KiB: 2 MiB in, about 65 MiB written to SQLite. Each reader's quota (10 MiB) and the relay-wide limit still bound the disk, but the amplification costs I/O and pushes honest queues against the relay-wide limit sooner.

**Decision.** `proto` gets `MAX_GROUP_BODY_BYTES = 20 * 1024`. A group write is a Megolm message of a `GroupInner` padded to at most 16 KiB (`SMALL_BUCKET`), plus the session id, the Megolm header, the MAC and the signature: about 16.5 KiB. The relay refuses a group-branch `Send` whose body is larger with `ErrorCode::TooLarge`, before taking a token or touching a reader. Direct writes to a queue keep `MAX_BODY_BYTES`. The cap applies to bytes, not to readers, so the group's rate stays as ADR-075 section 2 sets it.

**Why it is safe.** No valid client sends a larger group write: `GroupInner::to_padded` and `from_padded` already refuse anything over 16 KiB. No format, key or dependency changes. A relay without the cap behaves as before.

**Tests.** The largest valid group write (the biggest `GroupInner` padded to 16 KiB, encrypted and encoded) fits under the cap, so the constant cannot drift below the format. The relay refuses a group write of `MAX_GROUP_BODY_BYTES + 1` with `TooLarge`, stores nothing for any reader and takes no token. A direct write of the same size is still accepted.

**Owner, 2026-12-14:** yes, 20 KiB. Tests: `the_largest_group_write_fits_the_relay_cap` (core), `an_oversized_group_write_is_refused_before_fan_out` (relay).
