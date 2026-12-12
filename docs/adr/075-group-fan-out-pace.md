# ADR-075: one pace for a group write and all its readers

Status: **proposed**. Date: 2026-12-12. Русская версия: [075-group-fan-out-pace.ru.md](075-group-fan-out-pace.ru.md). PLAN.md W1b. Follows [ADR-074](074-group-channels.md) and the audit of 2026-12-12 ([report](../security/review-2026-12-12.md), finding 1). Builds on [ADR-027](027-small-private-groups.md) and [ADR-050](050-invite-queue-pace.md). Relay change only. No change to the wire format or the clients.

## Context

ADR-074 sends a post to a channel other than `#general` as two group writes: the `ChannelOf` tag, then the content. A receiver files the content under the channel only when the tag arrived first. A content frame without its tag shows in `#general`.

The audit sent 51 posts to `#dev` through a local relay. The first cause was on the sender: it put out every tag at once, and a receiver keeps 50 per device. Since 8a5516a at most 8 tags are out before their content. The burst test still failed: one reader of three got `burst-18` in `#general`. Its client never received that tag frame. The other reader did, and the sender heard `Accepted`.

The cause is in `crates/relay/src/lib.rs`. A group write passes two rate checks:

1. The group's own bucket `g.sends` (`sends_per_queue`: burst 30, then 1 per second). A refusal goes to the sender, whose transport retries the same frame ([ADR-020](020-send-retry.md)).
2. Then, in `admit`, each reader queue's own bucket, `q.sends` (or `q.parts` above 8 KiB), with the same rate. A refusal here only skips that reader. The write is `Accepted` if any reader took it, and the sender never learns about the skip.

A group reader is its own queue, created by `AddReader` for that group. Only the group's fan-out writes to it in practice. The two buckets count the same frames, but they are created and refilled at different times, so the reader's bucket can be empty while the group's is not. Then exactly one frame of a burst is lost for exactly one reader. When that frame is a tag, its content lands in `#general` on that device only. When it is content, the post is lost for that reader without any trace.

An experiment confirmed this. With the reader check off, the 51-post burst arrived in `#dev` for both readers in full.

## Decision

1. **Fan-out does not pace each reader.** In the group branch of `ClientFrame::Send`, `admit` skips the reader's rate check (`q.sends`, `q.parts`) and does not take from that bucket. Everything else stays: the group's own rate check before fan-out, each reader's quota (`queue_envelopes` 1,000, `queue_bytes` 10 MiB), the relay-wide byte limit with fair share, and the young-queue pool of [ADR-055](055-relay-fill.md).
2. **Direct writes are unchanged.** A write by a queue's own `send_id`, including an invite queue under ADR-050, keeps its per-queue pacing. That covers a reader queue written directly too.
3. **The sender cap stays.** At most 8 tags out before their content (`MAX_TAGS_IN_FLIGHT`, under the receiver's 50).
4. **The burst test runs.** `a_channel_burst_keeps_every_row_in_its_channel` in `crates/engine/tests/groups.rs` loses its `#[ignore]`. A relay unit test checks that a group write with an empty reader bucket still reaches every reader, and that a direct write to that queue is still refused.

## Why it is safe

- The rate a group can push into one reader stays the group's rate, as before: whoever writes is paced by `g.sends` before any fan-out. The reader check only repeated it.
- A device in many groups gets each group's rate, as it already could. Each group needs the device's own acceptance of an invitation. Its quota still bounds what waits, and the relay-wide limits still bound the disk.
- No new data is stored, logged or sent. The relay learns nothing new.

## What stays

- Quota refusals still skip a single reader. A reader whose queue is full (offline long enough to fill 1,000 envelopes or 10 MiB) can still lose one frame of a pair and keep the other. This needs a long-absent, nearly full reader and is already a loss under ADR-030. It is not solved here.
- A relay that runs an older version keeps the old behaviour. termchat.app's relay is deployed with every release.
- The pair is still two frames. Content in the same frame as its channel id would end this class of problem. Older apps cannot read that frame, and a group cannot yet tell which versions its devices run. ADR-074 leaves it for later, when versions without W1 are gone.

## Rejected alternatives

- **Refuse the whole write when one reader refuses.** One slow or full reader would then stop the group for everyone. ADR-027 chose "one full reader does not hold up the others" for this reason.
- **A single-frame wrapper now.** Apps up to 0.73.0 would skip the content. It needs a record of each device's level inside the group, which does not exist.
- **Send the tag twice, or after the content too.** One more frame per post and one more receive rule. It lowers the chance of a loss but does not remove the cause.
- **Exempt only small frames from the reader check.** The relay cannot tell a tag from a short message, and content frames are lost the same way.

## Implementation estimate

About 40 lines in `crates/relay/src/lib.rs` with a unit test, plus removing one `#[ignore]`. No client, FFI or guide changes. `docs/threat-model.md` (en+ru) item 7 gets one sentence: a group write is paced per group, then stored for each reader within its quota.

## Questions for the owner

1. Remove the per-reader rate check from group fan-out only, and keep quotas and the group's own rate?
2. Accept that a long-absent reader with a full queue can still lose one frame of a pair?
