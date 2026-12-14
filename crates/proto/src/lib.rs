//! Wire format: envelopes, inner messages, padding, size limits.
//!
//! See `docs/protocol.md`. Everything here parses untrusted input, so every
//! decoder checks sizes and rejects trailing bytes.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};

/// Anonymous queues (ADR-023). Version 1 had accounts and is not supported.
pub const VERSION: u16 = 2;
/// Padded plaintext sizes (protocol.md, section 8). The last one carries
/// `Body::FilePart` only (ADR-043).
pub const BUCKETS: [usize; 4] = [512, 4096, 16384, LARGE_BUCKET];
/// The largest bucket for everything but `Body::FilePart`.
const SMALL_BUCKET: usize = 16384;
const LARGE_BUCKET: usize = 65536;
pub const MAX_TEXT_BYTES: usize = 16_000;
/// Self-chosen display name, only ever sent inside E2EE.
pub const MAX_NICKNAME_BYTES: usize = 64;
/// Free text attached to a contact request.
pub const MAX_NOTE_BYTES: usize = 256;
/// A document sent in chunks (ADR-017).
pub const MAX_FILE_BYTES: u32 = 1 << 20;
/// Data per `Body::File` chunk: fits the largest bucket with a full header.
pub const FILE_CHUNK: usize = 16_000;
pub const MAX_FILE_NAME_BYTES: usize = 255;
/// A document offered and sent on request (ADR-043).
pub const MAX_LARGE_FILE_BYTES: u32 = 25 << 20;
/// Data per `Body::FilePart`: fits the large bucket with its header.
pub const LARGE_CHUNK: usize = 64_000;
/// Parts the sender may have out before the receiver's `FileAck` (ADR-043).
pub const LARGE_WINDOW: u16 = 64;
/// Above the Olm ciphertext of the 4096 bucket plus pre-key overhead: a body
/// over this is in the 16 KiB or 64 KiB bucket, mostly document chunks, and
/// the relay paces it with the parts (ADR-047).
pub const MEDIUM_BODY_BYTES: usize = 8 * 1024;
/// Olm ciphertext of the largest bucket plus pre-key overhead.
pub const MAX_BODY_BYTES: usize = 68 * 1024;
/// A group write: Megolm of a `GroupInner` padded to at most `SMALL_BUCKET`,
/// about 16.5 KiB on the wire. The relay refuses a larger one (ADR-075
/// amendment 1), which it would otherwise store for each reader.
pub const MAX_GROUP_BODY_BYTES: usize = 20 * 1024;
/// One WebSocket frame (protocol.md, section 11).
pub const MAX_FRAME_BYTES: usize = 72 * 1024;
/// A UnifiedPush endpoint URL (ADR-012).
pub const MAX_PUSH_URL_BYTES: usize = 512;
/// HTTP header on the relay's upgrade response: its version (ADR-010).
pub const VERSION_HEADER: &str = "x-termchat-version";
/// One-time keys per `PublishKeys`: vodozemac keeps 50 on the server.
pub const MAX_KEYS_PER_PUBLISH: usize = 100;
/// How long the relay keeps an undelivered envelope (ADR-005). Clients keep an
/// old fallback key one day longer (ADR-002).
pub const QUEUE_TTL_DAYS: u64 = 14;
/// ADR-056: Equi-X solutions in one `CreateQueueSolved`; the relay's effort
/// is never above it.
pub const MAX_PUZZLE_SOLUTIONS: usize = 64;
/// ADR-056: the most a relay asks. A challenge without a solution means a
/// new nonce, so the cost grows faster than `effort`: at 16, about 60 challenges.
pub const MAX_PUZZLE_EFFORT: u8 = 16;
/// One Equi-X solution (`equix::Solution::NUM_BYTES`).
pub type PuzzleSolution = [u8; 16];

/// ADR-056: the bytes the `i`-th solution of a puzzle answers.
pub fn puzzle_challenge(seed: &[u8; 32], nonce: &[u8; 16], i: u8) -> Vec<u8> {
    [b"termchat-queue-v1".as_slice(), seed, nonce, &[i]].concat()
}

pub type Ed25519Key = [u8; 32];
pub type Curve25519Key = [u8; 32];
pub type Signature = [u8; 64];
/// A queue address (ADR-023): `recv_id` to read it, `send_id` to write to it.
pub type QueueId = [u8; 16];
/// The queue owner's secret; the relay keeps only its SHA-256.
pub type QueueToken = [u8; 32];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("malformed message")]
    Malformed,
    #[error("message too large")]
    TooLarge,
    #[error("unsupported protocol version")]
    UnsupportedVersion,
}

/// What the relay forwards from client to client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope {
    pub version: u16,
    /// 0 = pre-key, 1 = normal (vodozemac `OlmMessage::to_parts`).
    pub olm_type: u8,
    pub body: Vec<u8>,
}

impl Envelope {
    pub fn encode(&self) -> Vec<u8> {
        // Serializing an owned struct into a Vec cannot fail.
        postcard::to_allocvec(self).unwrap_or_default()
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        // Bound the input before postcard allocates for `body`.
        if bytes.len() > MAX_BODY_BYTES + 64 {
            return Err(Error::TooLarge);
        }
        let env: Self = decode_exact(bytes)?;
        env.check()?;
        Ok(env)
    }

    fn check(&self) -> Result<(), Error> {
        if self.version != VERSION {
            return Err(Error::UnsupportedVersion);
        }
        if self.body.len() > MAX_BODY_BYTES {
            return Err(Error::TooLarge);
        }
        Ok(())
    }
}

/// Client to relay (protocol.md, sections 3-5). Nothing here names a person:
/// the relay knows queues only (ADR-023).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClientFrame {
    /// First frame on every connection. Stays variant 0, so a version 1
    /// client still gets a readable `UnsupportedVersion`.
    Hello {
        version: u16,
    },
    CreateQueue,
    DeleteQueue {
        recv_id: QueueId,
        token: QueueToken,
    },
    Subscribe {
        recv_id: QueueId,
        token: QueueToken,
    },
    /// Prekeys of the queue; a contact queue carries one-time keys only.
    PublishKeys {
        recv_id: QueueId,
        token: QueueToken,
        one_time: Vec<SignedKey>,
        fallback: Option<SignedKey>,
    },
    ClaimKey {
        send_id: QueueId,
    },
    /// No authentication: knowing `send_id` is the right to write.
    Send {
        client_id: u64,
        send_id: QueueId,
        envelope: Envelope,
    },
    Ack {
        recv_id: QueueId,
        relay_id: u64,
    },
    /// The queue owner chose to disclose `text` to the relay operator (ADR-006).
    Report {
        recv_id: QueueId,
        token: QueueToken,
        text: String,
    },
    /// Where to wake the owner when a message waits in the queue; `None` forgets it (ADR-012).
    SetPush {
        recv_id: QueueId,
        token: QueueToken,
        endpoint: Option<String>,
    },
    /// A group queue (ADR-027): what is sent to its `send_id` reaches every reader.
    CreateGroup,
    /// The group's admin adds a reader: a queue of its own for one member.
    AddReader {
        group_id: QueueId,
        token: QueueToken,
    },
    RemoveReader {
        group_id: QueueId,
        token: QueueToken,
        recv_id: QueueId,
    },
    DeleteGroup {
        group_id: QueueId,
        token: QueueToken,
    },
    /// ADR-042: `RemoveReader` for a reader named by its `send_id`, which the
    /// roster gives for every reader, those another admin made included.
    RemoveReaderAt {
        group_id: QueueId,
        token: QueueToken,
        send_id: QueueId,
    },
    /// ADR-056: after `CreateQueue` was refused over Tor, on a relay of 0.50.0 or later.
    GetPuzzle,
    /// ADR-056: a queue paid for with work instead of the shared budget.
    CreateQueueSolved {
        seed: [u8; 32],
        nonce: [u8; 16],
        solutions: Vec<PuzzleSolution>,
    },
}

/// Relay to client. `Error` stays variant 7, as in version 1, so an old
/// client can read why it was turned away.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServerFrame {
    QueueCreated {
        recv_id: QueueId,
        send_id: QueueId,
        token: QueueToken,
    },
    Subscribed {
        recv_id: QueueId,
    },
    ClaimedKey {
        send_id: QueueId,
        key: SignedKey,
    },
    /// Sent to the queue's subscriber. `fallback_used`: the relay handed out
    /// the fallback key; rotate it (ADR-002).
    KeyCount {
        recv_id: QueueId,
        one_time_left: u32,
        fallback_used: bool,
    },
    Accepted {
        client_id: u64,
    },
    /// Same answer whatever the relay did.
    Reported,
    Deliver {
        recv_id: QueueId,
        relay_id: u64,
        envelope: Envelope,
    },
    Error {
        client_id: Option<u64>,
        code: ErrorCode,
    },
    QueueDeleted {
        recv_id: QueueId,
    },
    /// `SetPush` was stored (ADR-012).
    PushSet,
    /// ADR-027. `group_id` and `token` are the admin's; `send_id` is for members.
    GroupCreated {
        group_id: QueueId,
        send_id: QueueId,
        token: QueueToken,
    },
    /// A reader's queue, for the admin to hand to one member: `recv_id` and
    /// `token` to read, `send_id` to write to that member alone.
    ReaderAdded {
        group_id: QueueId,
        recv_id: QueueId,
        send_id: QueueId,
        token: QueueToken,
    },
    ReaderRemoved {
        recv_id: QueueId,
    },
    GroupDeleted {
        group_id: QueueId,
    },
    /// ADR-056: the answer to `GetPuzzle`.
    Puzzle {
        seed: [u8; 32],
        effort: u8,
    },
}

/// protocol.md, section 12.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ErrorCode {
    /// Variant 0, as in version 1 (see `ServerFrame`).
    UnsupportedVersion,
    Malformed,
    TooLarge,
    RateLimited,
    NoKeys,
    /// No such queue, or a wrong token: one answer, so a token cannot probe
    /// which queues exist.
    UnknownQueue,
    QueueFull,
    Internal,
}

impl From<Error> for ErrorCode {
    fn from(e: Error) -> Self {
        match e {
            Error::Malformed => Self::Malformed,
            Error::TooLarge => Self::TooLarge,
            Error::UnsupportedVersion => Self::UnsupportedVersion,
        }
    }
}

impl ClientFrame {
    pub fn encode(&self) -> Vec<u8> {
        postcard::to_allocvec(self).unwrap_or_default()
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_FRAME_BYTES {
            return Err(Error::TooLarge);
        }
        let frame: Self = decode_exact(bytes)?;
        match &frame {
            Self::Send { envelope, .. } => envelope.check()?,
            Self::PublishKeys { one_time, .. } if one_time.len() > MAX_KEYS_PER_PUBLISH => {
                return Err(Error::TooLarge);
            }
            Self::Report { text, .. } if text.len() > MAX_TEXT_BYTES => {
                return Err(Error::TooLarge);
            }
            Self::SetPush {
                endpoint: Some(url),
                ..
            } if url.len() > MAX_PUSH_URL_BYTES => return Err(Error::TooLarge),
            Self::CreateQueueSolved { solutions, .. }
                if solutions.is_empty() || solutions.len() > MAX_PUZZLE_SOLUTIONS =>
            {
                return Err(Error::Malformed);
            }
            _ => {}
        }
        Ok(frame)
    }
}

impl ServerFrame {
    pub fn encode(&self) -> Vec<u8> {
        postcard::to_allocvec(self).unwrap_or_default()
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_FRAME_BYTES {
            return Err(Error::TooLarge);
        }
        let frame: Self = decode_exact(bytes)?;
        if let Self::Deliver { envelope, .. } = &frame {
            envelope.check()?;
        }
        Ok(frame)
    }
}

/// Self-certifying identity: the Ed25519 key signs the Curve25519 key
/// (`"termchat-id-v1" || curve25519`). Sent in invites and contact requests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    pub ed25519: Ed25519Key,
    pub curve25519: Curve25519Key,
    #[serde(with = "serde_big_array")]
    pub signature: Signature,
}

/// What a user hands out to be added: `termchat:<base64url(postcard)>` (protocol.md, section 9).
/// Versions 1 and 2 named only the identity; they are refused (ADR-023).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invite {
    pub version: u16,
    pub relay_url: String,
    /// The same relay as a Tor onion service, if it has one (ADR-004).
    pub onion_url: Option<String>,
    pub identity: Identity,
    /// `send_id` of the invite queue, where strangers write.
    pub queue: QueueId,
    /// Echoed in `ContactRequestV2` (ADR-013).
    pub code: InviteCode,
}

pub type InviteCode = [u8; 16];

pub const INVITE_VERSION: u16 = 3;
const INVITE_PREFIX: &str = "termchat:";
/// A new device's link code (ADR-028): the same fields as an invite, under
/// a prefix of its own, so neither can be taken for the other.
const LINK_PREFIX: &str = "termchat-link:";
const MAX_RELAY_URL: usize = 256;

fn check_urls(relay_url: &str, onion_url: Option<&str>) -> Result<(), Error> {
    if relay_url.len() > MAX_RELAY_URL || onion_url.is_some_and(|u| u.len() > MAX_RELAY_URL) {
        return Err(Error::TooLarge);
    }
    Ok(())
}

impl Invite {
    pub fn encode(&self) -> String {
        self.encode_with(INVITE_PREFIX)
    }

    /// Tolerates surrounding whitespace from copy-paste.
    pub fn decode(s: &str) -> Result<Self, Error> {
        Self::decode_with(s, INVITE_PREFIX)
    }

    /// A new device's link code (ADR-028).
    pub fn encode_link(&self) -> String {
        self.encode_with(LINK_PREFIX)
    }

    pub fn decode_link(s: &str) -> Result<Self, Error> {
        Self::decode_with(s, LINK_PREFIX)
    }

    fn encode_with(&self, prefix: &str) -> String {
        format!(
            "{prefix}{}",
            URL_SAFE_NO_PAD.encode(postcard::to_allocvec(self).unwrap_or_default())
        )
    }

    fn decode_with(s: &str, prefix: &str) -> Result<Self, Error> {
        let b64 = s.trim().strip_prefix(prefix).ok_or(Error::Malformed)?;
        if b64.len() > 8 * MAX_RELAY_URL {
            return Err(Error::TooLarge);
        }
        let bytes = URL_SAFE_NO_PAD.decode(b64).map_err(|_| Error::Malformed)?;
        let (version, _): (u16, _) =
            postcard::take_from_bytes(&bytes).map_err(|_| Error::Malformed)?;
        if version != INVITE_VERSION {
            return Err(Error::UnsupportedVersion);
        }
        let invite: Self = decode_exact(&bytes)?;
        invite.check()?;
        Ok(invite)
    }

    /// What an invite inside a message must pass too (ADR-045).
    pub fn check(&self) -> Result<(), Error> {
        if self.version != INVITE_VERSION {
            return Err(Error::UnsupportedVersion);
        }
        check_urls(&self.relay_url, self.onion_url.as_deref())
    }
}

/// ADR-078: what a group's main admin hands out for one join into the group
/// alone: `termchat-group:<base64url(postcard)>`. A prefix of its own, so it
/// is never taken for a contact invite or a link code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupCode {
    pub version: u16,
    pub relay_url: String,
    pub onion_url: Option<String>,
    pub identity: Identity,
    /// `send_id` of the issuer's invite queue, where join requests go.
    pub queue: QueueId,
    /// Echoed in `GroupJoinRequest`, inside Olm; the relay never sees it.
    pub code: InviteCode,
}

pub const GROUP_CODE_VERSION: u16 = 1;
const GROUP_PREFIX: &str = "termchat-group:";

impl GroupCode {
    pub fn encode(&self) -> String {
        format!(
            "{GROUP_PREFIX}{}",
            URL_SAFE_NO_PAD.encode(postcard::to_allocvec(self).unwrap_or_default())
        )
    }

    /// Tolerates surrounding whitespace from copy-paste.
    pub fn decode(s: &str) -> Result<Self, Error> {
        let b64 = s
            .trim()
            .strip_prefix(GROUP_PREFIX)
            .ok_or(Error::Malformed)?;
        if b64.len() > 8 * MAX_RELAY_URL {
            return Err(Error::TooLarge);
        }
        let bytes = URL_SAFE_NO_PAD.decode(b64).map_err(|_| Error::Malformed)?;
        let (version, _): (u16, _) =
            postcard::take_from_bytes(&bytes).map_err(|_| Error::Malformed)?;
        if version != GROUP_CODE_VERSION {
            return Err(Error::UnsupportedVersion);
        }
        let code: Self = decode_exact(&bytes)?;
        code.check()?;
        Ok(code)
    }

    pub fn check(&self) -> Result<(), Error> {
        if self.version != GROUP_CODE_VERSION {
            return Err(Error::UnsupportedVersion);
        }
        if self.queue == [0; 16] {
            return Err(Error::Malformed);
        }
        check_urls(&self.relay_url, self.onion_url.as_deref())
    }
}

/// One-time or fallback key, signed over `"termchat-otk-v1" || key`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedKey {
    pub key: Curve25519Key,
    #[serde(with = "serde_big_array")]
    pub signature: Signature,
}

/// Plaintext inside the Olm ciphertext.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Inner {
    pub sender: Ed25519Key,
    pub recipient: Ed25519Key,
    /// Per session and direction, starts at 1.
    pub seq: u64,
    pub body: Body,
}

/// ADR-066: one write in the author's event-time register.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EventUpdate {
    Time {
        starts_at: u64,
        duration: Option<u32>,
    },
    Cancel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Body {
    /// First message to someone who does not know us yet.
    /// The nickname is the only thing we learn about a person; no real names,
    /// phones or emails exist anywhere in the protocol.
    ContactRequest {
        identity: Identity,
        nickname: String,
        note: String,
    },
    ContactAccept {
        nickname: String,
    },
    Text {
        sent_at: u64,
        expires_in: Option<u32>,
        text: String,
    },
    /// The sender wiped their account and will not read anything (ADR-009).
    Goodbye,
    /// `ContactRequest` sent from a version 2 invite, echoing its code (ADR-013).
    ContactRequestV2 {
        identity: Identity,
        nickname: String,
        note: String,
        code: InviteCode,
    },
    /// One chunk of a document, opaque bytes (ADR-017). Name and size repeat
    /// in every chunk; chunk `index` holds bytes from `index * FILE_CHUNK`.
    File {
        id: u32,
        name: String,
        size: u32,
        index: u16,
        expires_in: Option<u32>,
        data: Vec<u8>,
    },
    /// Write to me here from now on (ADR-023). Sent only inside Olm, so only
    /// the contact learns the address.
    QueueOffer {
        relay_url: String,
        onion_url: Option<String>,
        send_id: QueueId,
    },
    /// A text that can be replied to, edited, deleted and reacted to
    /// (ADR-025). `id` is random and names the message among the sender's own.
    Message {
        id: u64,
        sent_at: u64,
        expires_in: Option<u32>,
        reply_to: Option<Ref>,
        text: String,
    },
    /// New text for the sender's own `Message` `id` (ADR-025).
    Edit {
        id: u64,
        text: String,
    },
    /// The sender's own `Message` `id` is to be wiped (ADR-025).
    Delete {
        id: u64,
    },
    /// One of `REACTIONS`, or `None` to take one's reaction back (ADR-025).
    React {
        target: Ref,
        reaction: Option<u8>,
    },
    /// The kinds of message the sender reads: `UNDERSTANDS` (ADR-025).
    Understands {
        level: u16,
    },
    /// The admin asks a contact into a group (ADR-027), one to one: the roster
    /// and the contact's own reader of the group queue.
    GroupInvite {
        roster: Roster,
        relay_url: String,
        onion_url: Option<String>,
        send_id: QueueId,
        reader: ReaderGrant,
    },
    /// The contact took the invite; the admin puts them on the roster.
    GroupJoin {
        group: GroupId,
    },
    /// A member's Megolm session key, sent to one member over Olm.
    GroupKey {
        group: GroupId,
        key: SecretBytes,
    },
    /// A new roster, from the admin, inside the group.
    GroupRoster {
        roster: Roster,
    },
    /// The sender leaves the group, inside the group; from the admin over a
    /// chat, the receiver was removed.
    GroupLeave {
        group: GroupId,
    },
    /// The admin moved the group to a new queue (someone was removed), over a
    /// chat: the new roster and the receiver's reader of the new queue.
    GroupMove {
        roster: Roster,
        send_id: QueueId,
        reader: ReaderGrant,
    },
    /// ADR-028. The primary answers a new device's link code, before anything
    /// secret: the code, and the identity whose fingerprint both screens show.
    DeviceLink {
        code: InviteCode,
        identity: Identity,
    },
    /// The new device: the person saw the same fingerprint on both screens,
    /// and its proof for the list (ADR-030).
    DeviceLinked {
        #[serde(with = "serde_big_array")]
        proof: Signature,
    },
    /// The primary to a new device: one contact, to talk to from there.
    LinkedContact {
        contact: LinkedContact,
    },
    /// To one's own devices only: the device list, each device's label, and
    /// the nickname contacts know.
    OwnDevices {
        list: DeviceList,
        labels: Vec<(Ed25519Key, String)>,
        nickname: String,
    },
    /// To a contact: the device list, and where each device reads this contact.
    Devices {
        list: DeviceList,
        queues: Vec<DeviceQueue>,
    },
    /// To one's own other devices: our queue for `contact`, where copies of
    /// what we all send them go (ADR-028).
    OwnQueue {
        contact: Ed25519Key,
        queue: DeviceQueue,
    },
    /// Between linked devices, through the primary (ADR-028): "`queue` is
    /// where its device reads `device`". The primary passes it on to `device`.
    SiblingQueue {
        device: Ed25519Key,
        queue: DeviceQueue,
    },
    /// From the admin, inside the group (ADR-028): a member's device list,
    /// as they signed it, and the reader made for each linked device.
    GroupDevices {
        group: GroupId,
        member: Ed25519Key,
        list: DeviceList,
        readers: Vec<(Ed25519Key, QueueId)>,
    },
    /// To one's own devices: we joined `group`; take your own invite to it.
    OwnGroupJoin {
        group: GroupId,
    },
    /// ADR-030: to one's own devices, what we sent to `contact`. Filed under
    /// that chat only if it came in our queue for that contact.
    Copy {
        contact: Ed25519Key,
        #[serde(deserialize_with = "one_level")]
        body: Box<Body>,
    },
    /// ADR-031: a liveness pulse for a contact's direct queue.
    Heartbeat {
        sent_at: u64,
    },
    /// ADR-041: our `Message` ids and whole `File` ids the contact got
    /// (`read`: also saw on screen). At most `MAX_RECEIPT_IDS` of each.
    Receipt {
        messages: Vec<u64>,
        files: Vec<u32>,
        read: bool,
    },
    /// ADR-042: the group's admin lists, oldest first, each signed by an
    /// admin of the list before it; the last one is current. Sent just before
    /// the roster it came with, in the same channel.
    GroupAdmins {
        group: GroupId,
        chain: Vec<AdminList>,
    },
    /// ADR-042: the main admin leaves the role, inside the group, before
    /// their `GroupLeave`; the next admin puts it into their list.
    GroupResign {
        group: GroupId,
        resign: Resign,
    },
    /// ADR-042: the group queue's admin token, over Olm to one admin's
    /// primary device only; never inside the group, never in a `Copy`.
    GroupAdminKeys {
        group: GroupId,
        roster_no: u64,
        grant: AdminGrant,
    },
    /// ADR-043: a document of more than 1 MiB, sent only after `FileWant`.
    FileOffer {
        id: u32,
        name: String,
        size: u32,
        expires_in: Option<u32>,
    },
    /// ADR-043: the receiver asks for offer `id`.
    FileWant {
        id: u32,
    },
    /// ADR-043: every part of `id` below `next` arrived.
    FileAck {
        id: u32,
        next: u16,
    },
    /// ADR-043: either side drops transfer `id`.
    FileStop {
        id: u32,
    },
    /// ADR-043: part `index` of offer `id`, bytes from `index * LARGE_CHUNK`.
    FilePart {
        id: u32,
        index: u16,
        data: Vec<u8>,
    },
    /// ADR-045: the introducer asks the receiver to meet contact `key`.
    IntroAsk {
        intro: u64,
        nickname: String,
        key: Ed25519Key,
    },
    /// ADR-045: yes, with a one-time invite made for this introduction.
    IntroGrant {
        intro: u64,
        invite: Invite,
    },
    /// ADR-045: no.
    IntroDecline {
        intro: u64,
    },
    /// ADR-045: the introducer passes the invite on to the other contact.
    IntroOffer {
        intro: u64,
        nickname: String,
        invite: Invite,
    },
    /// ADR-046: a note to self, from one of our devices to another: a
    /// `Message`, `Edit`, `Delete`, `File` chunk or `React` (a star).
    Note {
        #[serde(deserialize_with = "one_level")]
        body: Box<Body>,
    },
    /// ADR-057: a group poll in the author's message ID space.
    Poll {
        id: u64,
        sent_at: u64,
        expires_in: Option<u32>,
        question: String,
        options: Vec<String>,
        multi: bool,
    },
    /// ADR-057: a member's latest choices, or empty to withdraw.
    Vote {
        target: Ref,
        author: Ed25519Key,
        choices: Vec<u8>,
        seq: u64,
    },
    /// ADR-057: the author closes their poll.
    PollClose {
        id: u64,
    },
    /// ADR-064: pin `target` (`author` its author, in a group only), or
    /// unpin with `None`. `at` is the sender's clock and orders pins.
    Pin {
        target: Option<Ref>,
        author: Option<Ed25519Key>,
        at: u64,
    },
    /// ADR-042, amendment 5: the moderator list bound to one exact admin
    /// list. It may travel wherever the admin chain travels.
    GroupModerators {
        group: GroupId,
        list: ModeratorList,
    },
    /// ADR-042, amendment 5: remove `(author, target.id)` for those who
    /// accept the removal. Group traffic only.
    ModDelete {
        target: Ref,
        author: Ed25519Key,
        list_no: u64,
    },
    /// ADR-042, amendment 5: write `member`'s mute register; `None` unmutes.
    /// Group traffic only.
    ModMute {
        member: Ed25519Key,
        list_no: u64,
        at: u64,
        until: Option<u64>,
    },
    /// ADR-066: a group event in the author's message ID space.
    Event {
        id: u64,
        sent_at: u64,
        expires_in: Option<u32>,
        title: String,
        starts_at: u64,
        duration: Option<u32>,
        place: Option<String>,
    },
    /// ADR-066: a member's latest answer, or 0 to withdraw.
    Rsvp {
        target: Ref,
        author: Ed25519Key,
        answer: u8,
        seq: u64,
    },
    /// ADR-066: the author's latest time write or cancellation.
    EventChange {
        id: u64,
        seq: u64,
        change: EventUpdate,
    },
    /// ADR-067: a member's own nickname and icon in one group. Inside Megolm
    /// it is the write itself, and `device` must be the sender; one to one it
    /// is only the catch-up copy of the winning write, byte for byte.
    GroupProfile {
        group: GroupId,
        seq: u64,
        device: Ed25519Key,
        nickname: Option<String>,
        icon: Option<u8>,
    },
    /// ADR-068: the sender's own status, one to one only. `device` is the
    /// writer in the `(seq, device)` order, never whose status it is; all
    /// empty with `dnd == false` is the reset.
    Status {
        seq: u64,
        device: Ed25519Key,
        dnd: bool,
        text: Option<String>,
        until: Option<u64>,
    },
    /// ADR-069: the main admin attaches `pack`, the canonical file, to the
    /// group, or detaches it with `None`. Inside Megolm it is the write
    /// itself, and `device` must be the sender; one to one it is only the
    /// catch-up copy of the winning write, byte for byte.
    GroupPack {
        group: GroupId,
        seq: u64,
        device: Ed25519Key,
        pack: Option<Vec<u8>>,
    },
    /// ADR-072: full replacement, including an empty reset.
    GroupLabels {
        group: GroupId,
        seq: u64,
        device: Ed25519Key,
        labels: Vec<GroupLabel>,
    },
    /// ADR-074: full replacement of a group's channel list, including an
    /// empty reset. Inside Megolm it is the write itself; one to one it is
    /// only the catch-up copy of the winning write, byte for byte.
    GroupChannels {
        group: GroupId,
        seq: u64,
        device: Ed25519Key,
        #[serde(
            serialize_with = "legacy_channels",
            deserialize_with = "read_legacy_channels"
        )]
        channels: Vec<Channel>,
    },
    /// ADR-075: one post in `channel`. `body` is the exact encoding of one
    /// `Message`, `Poll`, `Event` or first `File` chunk, read by
    /// `channel_post`. Group traffic only.
    InChannel {
        channel: [u8; 16],
        body: Vec<u8>,
    },
    /// ADR-074 I17. At least one channel restricts posting.
    GroupChannelsV2 {
        group: GroupId,
        seq: u64,
        device: Ed25519Key,
        #[serde(
            serialize_with = "announcement_channels",
            deserialize_with = "channels_bounded"
        )]
        channels: Vec<Channel>,
    },
    /// ADR-074 I16: one channel's slow mode and stage speakers, a register
    /// of its own written by the main admin. Group traffic and catch-up only.
    ChannelRules {
        group: GroupId,
        channel: [u8; 16],
        seq: u64,
        device: Ed25519Key,
        slow: u16,
        #[serde(deserialize_with = "speakers_bounded")]
        speakers: Vec<Ed25519Key>,
    },
    /// ADR-077: a secret the contact opens once. Direct only, never copied
    /// to our own devices, never in a group or a note.
    Once {
        id: u64,
        sent_at: u64,
        expires_in: Option<u32>,
        text: String,
    },
    /// ADR-078: a stranger asks to join one group with a one-time code, as a
    /// pre-key message on the issuer's invite queue only. `reply_send_id` is
    /// a fresh queue of theirs on the same relay, for the answer. Never in a
    /// group message, a copy or a note.
    GroupJoinRequest {
        identity: Identity,
        code: InviteCode,
        nickname: String,
        level: u16,
        reply_send_id: QueueId,
    },
    /// ADR-078: the issuer's answer on the reply queue, over the session the
    /// request opened. `full` spends the code without a roster; otherwise the
    /// roster already names the applicant. Boxed: a roster is large.
    GroupJoinResult {
        full: bool,
        invite: Option<Box<GroupJoinInvite>>,
    },
    /// ADR-078, amendment 1: a code joiner's primary to the group's main
    /// admin over the reader: its own signed device list, for this group.
    GroupMemberDevices {
        group: GroupId,
        list: DeviceList,
    },
    /// ADR-078, amendment 1: the main admin to a code joiner's primary, one
    /// per new linked device; the primary forwards it, unchanged, to `device`.
    GroupDeviceGrant {
        group: GroupId,
        device: Ed25519Key,
        invite: Box<GroupJoinInvite>,
    },
    /// A kind this version does not know, from a newer client (ADR-025): its
    /// `seq` counts, nothing is shown. Never on the wire; keep it last, and
    /// put new kinds above it.
    #[serde(skip)]
    Unknown,
}

/// ADR-078: what a successful `GroupJoinResult` carries: the same as a
/// `GroupInvite`, plus the admin chain and the moderator list that travel
/// with an invite (ADR-042, amendment 5). The roster already names the
/// applicant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupJoinInvite {
    #[serde(deserialize_with = "admin_chain_bounded")]
    pub admins: Vec<AdminList>,
    pub moderators: Option<ModeratorList>,
    pub roster: Roster,
    pub relay_url: String,
    pub onion_url: Option<String>,
    pub send_id: QueueId,
    pub reader: ReaderGrant,
}

/// Readers of a group queue, the admin included (ADR-027).
pub const MAX_GROUP_MEMBERS: usize = 32;

/// ADR-067: icons a group profile may name, indexes into the client's own
/// drawings. `proto` cannot see the engine's `contact_icons::ALL`; the engine
/// tests that the two counts agree. The order of the drawings is wire-stable.
pub const GROUP_ICON_COUNT: u8 = 15;

/// Kinds of `Body` on the wire: every variant but `Unknown`.
const KNOWN_KINDS: u32 = 66;

pub const GROUP_LABELS_LEVEL: u16 = 17;
pub const MAX_GROUP_LABELS: usize = 16;
pub const MAX_GROUP_LABEL_NAME_CHARS: usize = 24;
pub const MAX_GROUP_LABEL_NAME_BYTES: usize = 64;
pub const MAX_GROUP_LABEL_LINKS: usize = 64;

/// ADR-074: the level from which a member takes a group's channel register.
pub const GROUP_CHANNELS_LEVEL: u16 = 18;
pub const ANNOUNCEMENTS_LEVEL: u16 = 19;
/// ADR-074 I16: slow mode and stage speakers.
pub const CHANNEL_RULES_LEVEL: u16 = 20;
/// The slow-mode intervals a channel may have, in seconds; 0 is off.
pub const SLOW_MODE_SECS: [u16; 7] = [0, 10, 30, 60, 300, 900, 3600];
/// ADR-077: the level from which a contact takes a secret shown once.
pub const ONCE_LEVEL: u16 = 21;
/// ADR-078: the level from which group join codes are issued and taken.
pub const GROUP_JOIN_LEVEL: u16 = 22;
/// ADR-078, amendment 1: the level from which a code joiner's linked
/// devices follow it into the group.
pub const GROUP_DEVICES_LEVEL: u16 = 23;
/// ADR-077: the longest secret shown once, in bytes.
pub const MAX_ONCE_BYTES: usize = 1024;
/// The implicit `#general` channel's reserved id.
pub const GENERAL_CHANNEL: [u8; 16] = [0; 16];
/// Channels in one group, the implicit `#general` included.
pub const MAX_GROUP_CHANNELS: usize = 16;
/// Entries in the wire vector: `#general` is implicit and never appears there.
pub const MAX_GROUP_CHANNEL_ENTRIES: usize = MAX_GROUP_CHANNELS - 1;
pub const MAX_GROUP_CHANNEL_NAME_CHARS: usize = 24;
pub const MAX_GROUP_CHANNEL_NAME_BYTES: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    pub id: [u8; 16],
    #[serde(deserialize_with = "channel_name_bounded")]
    pub name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub admins_only: bool,
}

// Kind 57 has no flag byte, even between two adjacent entries.
#[derive(Deserialize)]
struct LegacyChannel {
    id: [u8; 16],
    #[serde(deserialize_with = "channel_name_bounded")]
    name: String,
}

fn legacy_channels<S: serde::Serializer>(channels: &[Channel], s: S) -> Result<S::Ok, S::Error> {
    if s.is_human_readable() {
        return channels.serialize(s);
    }
    s.collect_seq(channels.iter().map(|c| (c.id, &c.name)))
}

// Preserve old JSON when the flag is off. Postcard always needs the byte.
fn announcement_channels<S: serde::Serializer>(
    channels: &[Channel],
    s: S,
) -> Result<S::Ok, S::Error> {
    if s.is_human_readable() {
        return channels.serialize(s);
    }
    s.collect_seq(channels.iter().map(|c| (c.id, &c.name, c.admins_only)))
}

fn read_legacy_channels<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Channel>, D::Error> {
    let entries: Vec<LegacyChannel> = channels_bounded(d)?;
    Ok(entries
        .into_iter()
        .map(|c| Channel {
            id: c.id,
            name: c.name,
            admins_only: false,
        })
        .collect())
}

/// ADR-074 I16: a known interval and at most a group's worth of distinct
/// speakers. Whether a speaker may be one is the engine's call.
pub fn check_channel_rules(seq: u64, slow: u16, speakers: &[Ed25519Key]) -> Result<(), Error> {
    if seq == 0
        || !SLOW_MODE_SECS.contains(&slow)
        || speakers.len() > MAX_GROUP_MEMBERS
        || speakers
            .iter()
            .enumerate()
            .any(|(i, k)| speakers[..i].contains(k))
    {
        return Err(Error::Malformed);
    }
    Ok(())
}

pub fn check_group_channels(seq: u64, channels: &[Channel]) -> Result<(), Error> {
    if seq == 0 || channels.len() > MAX_GROUP_CHANNEL_ENTRIES {
        return Err(Error::Malformed);
    }
    let mut names = std::collections::BTreeSet::new();
    for channel in channels {
        let name = channel.name.as_str();
        if channel.id == [0; 16]
            || channels.iter().filter(|c| c.id == channel.id).count() != 1
            || name.len() > MAX_GROUP_CHANNEL_NAME_BYTES
            || name.chars().count() > MAX_GROUP_CHANNEL_NAME_CHARS
            || !name.starts_with(char::is_alphanumeric)
            || !name
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
            || name
                .chars()
                .any(|c| is_unsafe_char(c) || c.is_whitespace() || c == '#')
        {
            return Err(Error::Malformed);
        }
        let folded = name.to_lowercase();
        if matches!(folded.as_str(), "general" | "all" | "here") || !names.insert(folded) {
            return Err(Error::Malformed);
        }
    }
    Ok(())
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupLabel {
    pub name: String,
    pub members: Vec<Ed25519Key>,
}

impl std::fmt::Debug for GroupLabel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GroupLabel")
    }
}

pub fn check_group_labels(seq: u64, labels: &[GroupLabel]) -> Result<(), Error> {
    if seq == 0 || labels.len() > MAX_GROUP_LABELS {
        return Err(Error::Malformed);
    }
    let mut names = std::collections::BTreeSet::new();
    let mut links = 0;
    for GroupLabel { name, members } in labels {
        links += members.len();
        if links > MAX_GROUP_LABEL_LINKS
            || !(1..=MAX_GROUP_MEMBERS).contains(&members.len())
            || members
                .iter()
                .enumerate()
                .any(|(i, k)| members[..i].contains(k))
            || name.len() > MAX_GROUP_LABEL_NAME_BYTES
            || name.chars().count() > MAX_GROUP_LABEL_NAME_CHARS
            || !name.starts_with(char::is_alphanumeric)
            || !name
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
        {
            return Err(Error::Malformed);
        }
        let folded = name.to_lowercase();
        if matches!(folded.as_str(), "all" | "here") || !names.insert(folded) {
            return Err(Error::Malformed);
        }
    }
    Ok(())
}

/// What `Understands` says this version reads: 1 = ADR-025, 2 = groups
/// (ADR-027), 3 = devices (ADR-028), 4 = devices that prove themselves and
/// copies that name their chat (ADR-030), 5 = receipts (ADR-041), 6 = several
/// group admins (ADR-042), 7 = documents on request (ADR-043), 8 =
/// introductions (ADR-045), 9 = notes to self (ADR-046), 10 = polls (ADR-057),
/// 11 = pinned messages (ADR-064), 12 = group moderators (ADR-042,
/// amendment 5), 13 = group events (ADR-066), 14 = group profiles (ADR-067),
/// 15 = own status (ADR-068), 16 = a group's emoji pack (ADR-069),
/// 17 = group mention labels (ADR-072), 18 = group channels,
/// 19 = announcement channels (ADR-074 I17), 20 = slow mode and stage
/// speakers (ADR-074 I16), 21 = secrets shown once (ADR-077),
/// 22 = joining a group with a one-time code (ADR-078), 23 = a code
/// joiner's linked devices (ADR-078, amendment 1).
pub const UNDERSTANDS: u16 = GROUP_DEVICES_LEVEL;

/// The level from which a contact and our own devices take a status (ADR-068).
pub const STATUS_LEVEL: u16 = 15;

/// ADR-068: a status text is one short line.
pub const MAX_STATUS_CHARS: usize = 80;
pub const MAX_STATUS_BYTES: usize = 320;

/// ADR-069: the canonical file of a group's emoji pack. One group message
/// is 16,384 bytes with its header; this is the round number below that.
pub const MAX_GROUP_PACK_BYTES: usize = 16_000;

/// The level from which a member takes a group's emoji pack (ADR-069).
pub const GROUP_PACK_LEVEL: u16 = 16;

/// The level from which a member takes group profile writes (ADR-067).
pub const GROUP_PROFILE_LEVEL: u16 = 14;

/// The level from which a member takes group events (ADR-066).
pub const EVENTS_LEVEL: u16 = 13;

/// The level from which a member takes moderator state and actions (ADR-042).
pub const MODERATION_LEVEL: u16 = 12;

/// The level from which a contact takes a pinned message (ADR-064).
pub const PINS_LEVEL: u16 = 11;

pub const POLLS_LEVEL: u16 = 10;
pub const MAX_POLL_OPTIONS: usize = 10;
pub const MAX_POLL_OPTION_CHARS: usize = 100;

pub const MAX_EVENT_TITLE_CHARS: usize = 200;
pub const MAX_EVENT_PLACE_CHARS: usize = 200;
pub const MAX_EVENT_DURATION_SECS: u32 = 30 * 24 * 60 * 60;
pub const EVENT_MAX_PAST_SECS: u64 = 24 * 60 * 60;
pub const EVENT_MAX_AHEAD_SECS: u64 = 365 * 24 * 60 * 60;
pub const RSVP_WITHDRAW: u8 = 0;
pub const RSVP_GOING: u8 = 1;
pub const RSVP_MAYBE: u8 = 2;
pub const RSVP_CANT_GO: u8 = 3;

/// The level from which our own device takes notes (ADR-046).
pub const NOTES_LEVEL: u16 = 9;

/// The level from which a contact takes introductions (ADR-045).
pub const INTRO_LEVEL: u16 = 8;

/// The level from which a contact takes `FileOffer` (ADR-043).
pub const LARGE_FILES_LEVEL: u16 = 7;

/// The level from which a member takes rosters from several admins (ADR-042).
pub const ADMINS_LEVEL: u16 = 6;

/// The level from which a contact reads proven device lists (ADR-030):
/// what linked devices need, whatever later levels add.
pub const DEVICES_LEVEL: u16 = 4;

/// Ids of each kind in one `Receipt` (ADR-041).
pub const MAX_RECEIPT_IDS: usize = 64;

/// Devices of one identity, the primary included (ADR-028).
pub const MAX_DEVICES: usize = 4;

/// A person's devices, numbered and signed by their identity key (ADR-028).
/// The first device is the primary: its key is the identity key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceList {
    pub identity: Ed25519Key,
    pub no: u64,
    pub devices: Vec<Device>,
    #[serde(with = "serde_big_array")]
    pub signature: Signature,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub ed25519: Ed25519Key,
    pub curve25519: Curve25519Key,
    /// ADR-030: the device's own signature that it belongs to this identity
    /// with this Curve25519 key (`DEVICE_PROOF_CONTEXT`). Zero in lists
    /// saved before it, which no longer verify.
    #[serde(with = "serde_big_array", default = "no_signature")]
    pub proof: Signature,
}

/// What a device signs to join an identity (ADR-030): this, the identity
/// key, then its own Curve25519 key.
pub const DEVICE_PROOF_CONTEXT: &[u8] = b"termchat-device-v1";

fn no_signature() -> Signature {
    [0; 64]
}

impl DeviceList {
    /// What the identity key signs: everything but the signature.
    pub fn signed_bytes(&self) -> Vec<u8> {
        postcard::to_allocvec(&(self.identity, self.no, &self.devices)).unwrap_or_default()
    }

    pub fn check(&self) -> Result<(), Error> {
        if self.devices.len() > MAX_DEVICES {
            return Err(Error::TooLarge);
        }
        let first = self.devices.first().ok_or(Error::Malformed)?;
        let doubled = self
            .devices
            .iter()
            .enumerate()
            .any(|(i, d)| self.devices[..i].iter().any(|e| e.ed25519 == d.ed25519));
        if first.ed25519 != self.identity || doubled {
            return Err(Error::Malformed);
        }
        Ok(())
    }
}

/// Where one device reads one contact: write to it at `send_id` (ADR-028).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceQueue {
    pub device: Ed25519Key,
    pub relay_url: String,
    pub onion_url: Option<String>,
    pub send_id: QueueId,
}

/// A contact, as the primary hands it to a new device (ADR-028).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkedContact {
    pub identity: Identity,
    pub nickname: String,
    /// Our own name for them, if we gave one.
    pub petname: Option<String>,
    pub verified: bool,
    pub understands: u16,
    /// Their device list, if they have more than one device.
    pub devices: Option<DeviceList>,
    /// Where each of their devices reads us.
    pub queues: Vec<DeviceQueue>,
}

fn check_queues(queues: &[DeviceQueue]) -> Result<(), Error> {
    if queues.len() > MAX_DEVICES {
        return Err(Error::TooLarge);
    }
    queues
        .iter()
        .try_for_each(|q| check_urls(&q.relay_url, q.onion_url.as_deref()))
}

/// A device's label, "phone" or "laptop": like a nickname, but may be empty.
fn check_label(label: &str) -> Result<(), Error> {
    if label.len() > MAX_NICKNAME_BYTES {
        return Err(Error::TooLarge);
    }
    if label.chars().any(char::is_control) {
        return Err(Error::Malformed);
    }
    Ok(())
}

/// A group's name, like a nickname.
pub const MAX_GROUP_NAME_BYTES: usize = 64;
/// A Megolm session key: 229 bytes; room to spare, no more.
const MAX_GROUP_KEY_BYTES: usize = 512;

/// Bytes that must not show in logs: `Debug` prints their length only.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretBytes(pub Vec<u8>);

impl std::fmt::Debug for SecretBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SecretBytes({} bytes)", self.0.len())
    }
}

/// One member's reader of a group queue (ADR-027): what the relay's
/// `ReaderAdded` gave the admin. `Debug` hides the token.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaderGrant {
    pub recv_id: QueueId,
    pub send_id: QueueId,
    pub token: QueueToken,
}

impl std::fmt::Debug for ReaderGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReaderGrant").finish_non_exhaustive()
    }
}

/// Admins of one group, the main admin included (ADR-042).
pub const MAX_GROUP_ADMINS: usize = 4;

/// How far ahead of ours a roster or admin list may number itself (ADR-042,
/// amendment 4): a member far behind still catches up, and nobody takes the
/// last number.
pub const MAX_ROSTER_STEP: u64 = 1024;

/// Admin lists in one `GroupAdmins` (ADR-042): enough to catch up after a gap.
pub const MAX_ADMIN_CHAIN: usize = 8;

/// Who may change a group (ADR-042): the main admin first, then the helpers
/// in the order they were made. `no` is the roster it came with; `signer`
/// is an admin of the list before, and the receiver checks their right.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminList {
    pub group: GroupId,
    pub no: u64,
    pub signer: Ed25519Key,
    pub admins: Vec<Ed25519Key>,
    /// The main admin's word that they left, when their successor signs.
    pub resign: Option<Resign>,
    #[serde(with = "serde_big_array")]
    pub signature: Signature,
}

impl AdminList {
    /// What the signer signs: everything but the signature.
    pub fn signed_bytes(&self) -> Vec<u8> {
        let fields = (self.group, self.no, self.signer, &self.admins, &self.resign);
        postcard::to_allocvec(&fields).unwrap_or_default()
    }

    pub fn check(&self) -> Result<(), Error> {
        if self.admins.len() > MAX_GROUP_ADMINS {
            return Err(Error::TooLarge);
        }
        let doubled = self
            .admins
            .iter()
            .enumerate()
            .any(|(i, a)| self.admins[..i].contains(a));
        if self.admins.is_empty() || doubled {
            return Err(Error::Malformed);
        }
        Ok(())
    }
}

/// The complete moderator set bound to one exact admin list (ADR-042,
/// amendment 5). The object is a companion to that list, never a delta.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModeratorList {
    pub group: GroupId,
    pub no: u64,
    pub signer: Ed25519Key,
    #[serde(with = "serde_big_array")]
    pub admin_signature: Signature,
    pub moderators: Vec<Ed25519Key>,
    #[serde(with = "serde_big_array")]
    pub signature: Signature,
}

impl ModeratorList {
    /// What the signer signs: everything but the signature.
    pub fn signed_bytes(&self) -> Vec<u8> {
        // `serde_big_array` writes a 64-byte signature as two 32-byte halves;
        // the signed bytes must be exactly the bytes the wire struct means.
        let mut first = [0u8; 32];
        let mut second = [0u8; 32];
        first.copy_from_slice(&self.admin_signature[..32]);
        second.copy_from_slice(&self.admin_signature[32..]);
        let admin_signature = (first, second);
        let fields = (
            self.group,
            self.no,
            self.signer,
            admin_signature,
            &self.moderators,
        );
        postcard::to_allocvec(&fields).unwrap_or_default()
    }

    pub fn check(&self) -> Result<(), Error> {
        if self.moderators.len() > MAX_GROUP_MEMBERS {
            return Err(Error::TooLarge);
        }
        let doubled = self
            .moderators
            .iter()
            .enumerate()
            .any(|(i, m)| self.moderators[..i].contains(m));
        if doubled {
            return Err(Error::Malformed);
        }
        Ok(())
    }
}

/// The three mute durations of ADR-042, amendment 5, in seconds.
pub const MUTE_HOUR: u64 = 60 * 60;
pub const MUTE_DAY: u64 = 24 * MUTE_HOUR;
pub const MUTE_WEEK: u64 = 7 * MUTE_DAY;

/// Whether `until` is one exact permitted duration after `at`.
pub fn check_mute_time(at: u64, until: Option<u64>) -> Result<(), Error> {
    let Some(until) = until else {
        return Ok(());
    };
    match until.checked_sub(at) {
        Some(MUTE_HOUR) | Some(MUTE_DAY) | Some(MUTE_WEEK) => Ok(()),
        _ => Err(Error::Malformed),
    }
}

/// The main admin's word that they leave the role at roster `roster_no`
/// (ADR-042), signed by their identity key. The group is the list's own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resign {
    pub roster_no: u64,
    #[serde(with = "serde_big_array")]
    pub signature: Signature,
}

impl Resign {
    /// What the main admin signs: the group and the roster number.
    pub fn signed_bytes(&self, group: &GroupId) -> Vec<u8> {
        postcard::to_allocvec(&(group, self.roster_no)).unwrap_or_default()
    }
}

fn check_admin_chain(group: &GroupId, chain: &[AdminList]) -> Result<(), Error> {
    if chain.len() > MAX_ADMIN_CHAIN {
        return Err(Error::TooLarge);
    }
    chain.iter().try_for_each(AdminList::check)?;
    let in_order = chain.windows(2).all(|w| w[0].no < w[1].no);
    if chain.is_empty() || !in_order || chain.iter().any(|l| l.group != *group) {
        return Err(Error::Malformed);
    }
    Ok(())
}

/// The admin token of a group queue (ADR-042), for another admin.
/// `Debug` hides the token.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminGrant {
    pub queue: QueueId,
    pub token: QueueToken,
}

impl std::fmt::Debug for AdminGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdminGrant").finish_non_exhaustive()
    }
}

/// Who is in a group, numbered and signed by its admin (ADR-027).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Roster {
    pub group: GroupId,
    pub no: u64,
    pub admin: Ed25519Key,
    pub name: String,
    pub members: Vec<RosterMember>,
    /// The group's disappearing timer, seconds; the admin sets it.
    pub expires_in: Option<u32>,
    #[serde(with = "serde_big_array")]
    pub signature: Signature,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RosterMember {
    pub ed25519: Ed25519Key,
    pub curve25519: Curve25519Key,
    pub nickname: String,
    /// Their reader's `send_id`: to share a session key with them alone.
    pub reader: QueueId,
}

impl Roster {
    /// What the admin signs: everything but the signature.
    pub fn signed_bytes(&self) -> Vec<u8> {
        let fields = (
            self.group,
            self.no,
            self.admin,
            &self.name,
            &self.members,
            self.expires_in,
        );
        postcard::to_allocvec(&fields).unwrap_or_default()
    }

    fn check(&self) -> Result<(), Error> {
        check_group_name(&self.name)?;
        if self.members.len() > MAX_GROUP_MEMBERS {
            return Err(Error::TooLarge);
        }
        // Review 2026-11d, finding 2: one entry per key, as in admin and
        // device lists; a double could never be removed.
        let doubled = self
            .members
            .iter()
            .enumerate()
            .any(|(i, m)| self.members[..i].iter().any(|e| e.ed25519 == m.ed25519));
        if doubled {
            return Err(Error::Malformed);
        }
        self.members
            .iter()
            .try_for_each(|m| check_nickname(&m.nickname))
    }
}

pub fn check_group_name(name: &str) -> Result<(), Error> {
    if name.len() > MAX_GROUP_NAME_BYTES {
        return Err(Error::TooLarge);
    }
    if name.trim().is_empty() || name.chars().any(char::is_control) {
        return Err(Error::Malformed);
    }
    Ok(())
}

/// Reactions are indices into a fixed set the apps draw (ADR-025):
/// like, love, laugh, wow, sad, thanks, dislike.
pub const REACTIONS: u8 = 7;

/// A message in a chat, seen from whoever sends the `Ref`: `theirs` is
/// false for their own message, true for the recipient's (ADR-025).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ref {
    pub id: u64,
    pub theirs: bool,
}

/// The part of `Inner` before the body, to read past a body of unknown kind.
#[derive(Deserialize)]
struct InnerHead {
    sender: Ed25519Key,
    recipient: Ed25519Key,
    seq: u64,
}

/// The part of `GroupInner` before the body, as `InnerHead` is for `Inner`.
#[derive(Deserialize)]
struct GroupInnerHead {
    sender: Ed25519Key,
    group: GroupId,
}

/// Pads to the smallest bucket (ISO/IEC 7816-4: 0x80, then zeros).
fn pad(mut buf: Vec<u8>, largest: usize) -> Result<Vec<u8>, Error> {
    let bucket = *BUCKETS
        .iter()
        .find(|&&b| b > buf.len() && b <= largest)
        .ok_or(Error::TooLarge)?;
    buf.push(0x80);
    buf.resize(bucket, 0);
    Ok(buf)
}

/// The bytes before the padding.
fn unpad(bytes: &[u8]) -> Result<&[u8], Error> {
    if !BUCKETS.contains(&bytes.len()) {
        return Err(Error::Malformed);
    }
    let end = bytes
        .iter()
        .rposition(|&b| b != 0)
        .ok_or(Error::Malformed)?;
    if bytes[end] != 0x80 {
        return Err(Error::Malformed);
    }
    Ok(&bytes[..end])
}

impl Inner {
    /// Serialize and pad to the smallest bucket (ISO/IEC 7816-4: 0x80, then zeros).
    pub fn to_padded(&self) -> Result<Vec<u8>, Error> {
        self.check_limits()?;
        let largest = match self.body {
            Body::FilePart { .. } => LARGE_BUCKET,
            _ => SMALL_BUCKET,
        };
        pad(
            postcard::to_allocvec(self).map_err(|_| Error::Malformed)?,
            largest,
        )
    }

    pub fn from_padded(bytes: &[u8]) -> Result<Self, Error> {
        let large = bytes.len() == LARGE_BUCKET;
        let bytes = unpad(bytes)?;
        let inner: Self = match decode_exact(bytes) {
            Ok(inner) => inner,
            Err(_) if large => return Err(Error::Malformed),
            Err(e) => return Self::unknown_kind(bytes).ok_or(e),
        };
        // ADR-043: the large bucket carries parts and nothing else.
        if large && !matches!(inner.body, Body::FilePart { .. }) {
            return Err(Error::Malformed);
        }
        inner.check_limits()?;
        Ok(inner)
    }

    /// ADR-030 amendment 1: sender, recipient and `seq` of a message this
    /// version cannot read; `None` when not even the head is valid.
    pub fn head(bytes: &[u8]) -> Option<(Ed25519Key, Ed25519Key, u64)> {
        let (head, _) = postcard::take_from_bytes::<InnerHead>(unpad(bytes).ok()?).ok()?;
        Some((head.sender, head.recipient, head.seq))
    }

    /// A body of a kind newer than this version, after a valid head.
    fn unknown_kind(bytes: &[u8]) -> Option<Self> {
        let (head, rest) = postcard::take_from_bytes::<InnerHead>(bytes).ok()?;
        let (kind, _) = postcard::take_from_bytes::<u32>(rest).ok()?;
        (kind >= KNOWN_KINDS).then_some(Self {
            sender: head.sender,
            recipient: head.recipient,
            seq: head.seq,
            body: Body::Unknown,
        })
    }

    fn check_limits(&self) -> Result<(), Error> {
        // ADR-042, amendment 5: moderation actions are group traffic only.
        // ADR-075: a channel post is group traffic only.
        if matches!(
            self.body,
            Body::ModDelete { .. } | Body::ModMute { .. } | Body::InChannel { .. }
        ) {
            return Err(Error::Malformed);
        }
        check_body(&self.body)
    }
}

/// A group's own handle, chosen by its admin (ADR-027).
pub type GroupId = [u8; 16];

/// `Envelope::olm_type` of a group message: Megolm, not Olm (ADR-027).
pub const OLM_TYPE_MEGOLM: u8 = 2;

/// Plaintext inside a group's Megolm message (ADR-027). `sender` must be the
/// member whose session it is; the receiver checks that.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupInner {
    pub sender: Ed25519Key,
    pub group: GroupId,
    pub body: Body,
}

impl GroupInner {
    pub fn to_padded(&self) -> Result<Vec<u8>, Error> {
        self.check_body()?;
        pad(
            postcard::to_allocvec(self).map_err(|_| Error::Malformed)?,
            SMALL_BUCKET,
        )
    }

    pub fn from_padded(bytes: &[u8]) -> Result<Self, Error> {
        // ADR-043: the large bucket is for parts, and parts are never in a group.
        if bytes.len() > SMALL_BUCKET {
            return Err(Error::Malformed);
        }
        let bytes = unpad(bytes)?;
        let inner: Self = match decode_exact(bytes) {
            Ok(inner) => inner,
            // ADR-030 amendment 1: a newer kind is skipped, as in a chat.
            Err(e) => return Self::unknown_kind(bytes).ok_or(e),
        };
        inner.check_body()?;
        Ok(inner)
    }

    /// A body of a kind newer than this version, after a valid head.
    fn unknown_kind(bytes: &[u8]) -> Option<Self> {
        let (head, rest) = postcard::take_from_bytes::<GroupInnerHead>(bytes).ok()?;
        let (kind, _) = postcard::take_from_bytes::<u32>(rest).ok()?;
        (kind >= KNOWN_KINDS).then_some(Self {
            sender: head.sender,
            group: head.group,
            body: Body::Unknown,
        })
    }

    /// ADR-030 amendment 1: who sent a message this version cannot read, and
    /// in which group; `None` when not even the head is valid.
    pub fn head(bytes: &[u8]) -> Option<(Ed25519Key, GroupId)> {
        if bytes.len() > SMALL_BUCKET {
            return None;
        }
        let (head, _) = postcard::take_from_bytes::<GroupInnerHead>(unpad(bytes).ok()?).ok()?;
        Some((head.sender, head.group))
    }

    fn check_body(&self) -> Result<(), Error> {
        match &self.body {
            // ADR-041: receipts are between two people, never in a group.
            // ADR-042: every member would read the admin token.
            // ADR-043: offers are between two people for now.
            body if direct_only(body) => Err(Error::Malformed),
            body => check_body(body),
        }
    }
}

/// A group message on the wire, in `Envelope::body`: which Megolm session,
/// and the message. Megolm messages do not name their session themselves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupCiphertext {
    pub session_id: String,
    pub message: Vec<u8>,
}

/// A Megolm session id: the base64 of an Ed25519 key, 43 characters.
const MAX_SESSION_ID: usize = 64;

impl GroupCiphertext {
    pub fn encode(&self) -> Vec<u8> {
        postcard::to_allocvec(self).unwrap_or_default()
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let c: Self = decode_exact(bytes)?;
        if c.session_id.len() > MAX_SESSION_ID {
            return Err(Error::Malformed);
        }
        Ok(c)
    }
}

/// Kinds that go to one device of one person only: never in a group
/// message, never inside a `Copy`.
fn direct_only(body: &Body) -> bool {
    matches!(
        body,
        // ADR-041: receipts are between two people.
        // ADR-042: the admin token goes to one admin's primary device alone.
        // ADR-043: offers are between two people for now.
        // ADR-046: a note goes to our own devices only.
        Body::Heartbeat { .. }
            | Body::Receipt { .. }
            | Body::GroupAdminKeys { .. }
            | Body::FileOffer { .. }
            | Body::FileWant { .. }
            | Body::FileAck { .. }
            | Body::FileStop { .. }
            | Body::FilePart { .. }
            | Body::IntroAsk { .. }
            | Body::IntroGrant { .. }
            | Body::IntroDecline { .. }
            | Body::IntroOffer { .. }
            | Body::Note { .. }
            | Body::Status { .. }
            // ADR-077: a secret goes to the contact alone.
            | Body::Once { .. }
            // ADR-078: join traffic is one to one over Olm alone.
            | Body::GroupJoinRequest { .. }
            | Body::GroupJoinResult { .. }
            | Body::GroupMemberDevices { .. }
            | Body::GroupDeviceGrant { .. }
    )
}

/// ADR-074: a wire name is rejected before its bytes are copied into a new
/// allocation. Postcard already keeps the whole padded frame in memory; this
/// bound stops a bad length from adding a second, unbounded one.
fn channel_name_bounded<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    struct Visitor;
    impl<'de> serde::de::Visitor<'de> for Visitor {
        type Value = String;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a bounded channel name")
        }

        fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
            if v.len() > MAX_GROUP_CHANNEL_NAME_BYTES {
                return Err(E::custom("channel name too long"));
            }
            Ok(v.to_owned())
        }
    }
    d.deserialize_str(Visitor)
}

/// ADR-074: the wire count is never trusted as an allocation size; entries
/// are counted as they decode and the first one past the limit fails the body.
fn channels_bounded<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Vec<T>, D::Error> {
    bounded::<D, T, MAX_GROUP_CHANNEL_ENTRIES>(d)
}

/// ADR-074 I16: as `channels_bounded`, for a channel's speakers.
fn speakers_bounded<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Ed25519Key>, D::Error> {
    bounded::<D, Ed25519Key, MAX_GROUP_MEMBERS>(d)
}

/// ADR-078: as `channels_bounded`, for the admin chain in a join result.
fn admin_chain_bounded<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<AdminList>, D::Error> {
    bounded::<D, AdminList, MAX_ADMIN_CHAIN>(d)
}

fn bounded<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>, const MAX: usize>(
    d: D,
) -> Result<Vec<T>, D::Error> {
    struct Visitor<T, const MAX: usize>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>, const MAX: usize> serde::de::Visitor<'de> for Visitor<T, MAX> {
        type Value = Vec<T>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a bounded list")
        }

        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> Result<Self::Value, A::Error> {
            let mut channels = Vec::new();
            while let Some(channel) = seq.next_element::<T>()? {
                if channels.len() >= MAX {
                    return Err(serde::de::Error::custom("too many entries"));
                }
                channels.push(channel);
            }
            Ok(channels)
        }
    }
    d.deserialize_seq(Visitor::<T, MAX>(std::marker::PhantomData))
}

thread_local! {
    /// Set while the inner body of a `Note` or `Copy` decodes.
    static NESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// ADR-046 amendment 4: the inner body of a `Note` or `Copy` refuses another
/// `Note` or `Copy` before decoding it, so no input nests deeper than two
/// levels; `postcard` would otherwise recurse as deep as the bytes say.
fn one_level<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Box<Body>, D::Error> {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            NESTED.with(|n| n.set(false));
        }
    }
    if NESTED.with(|n| n.replace(true)) {
        return Err(serde::de::Error::custom("nested body"));
    }
    let _reset = Reset;
    Body::deserialize(d).map(Box::new)
}

pub fn check_poll(question: &str, options: &[String]) -> Result<(), Error> {
    if question.len() > MAX_TEXT_BYTES
        || question.trim().is_empty()
        || !(2..=MAX_POLL_OPTIONS).contains(&options.len())
        || options.iter().any(|option| {
            option.trim().is_empty() || option.chars().count() > MAX_POLL_OPTION_CHARS
        })
        || question.len() + options.iter().map(String::len).sum::<usize>() > MAX_TEXT_BYTES
    {
        return Err(Error::Malformed);
    }
    Ok(())
}

fn check_event_text(text: &str, max_chars: usize) -> Result<(), Error> {
    if text.trim().is_empty()
        || text.chars().count() > max_chars
        || text.chars().any(is_unsafe_char)
    {
        return Err(Error::Malformed);
    }
    Ok(())
}

pub fn check_event(title: &str, duration: Option<u32>, place: Option<&str>) -> Result<(), Error> {
    check_event_text(title, MAX_EVENT_TITLE_CHARS)?;
    if let Some(place) = place {
        check_event_text(place, MAX_EVENT_PLACE_CHARS)?;
    }
    check_event_duration(duration)
}

pub fn check_event_duration(duration: Option<u32>) -> Result<(), Error> {
    if matches!(duration, Some(0)) || duration.is_some_and(|d| d > MAX_EVENT_DURATION_SECS) {
        return Err(Error::Malformed);
    }
    Ok(())
}

pub fn check_rsvp(answer: u8) -> Result<(), Error> {
    (answer <= RSVP_CANT_GO)
        .then_some(())
        .ok_or(Error::Malformed)
}

/// The decoder supplies the wire maxima. The engine supplies the poll's limits.
pub fn check_choices(choices: &[u8], option_count: usize, multi: bool) -> Result<(), Error> {
    if choices.len() > option_count
        || (!multi && choices.len() > 1)
        || choices.iter().enumerate().any(|(i, choice)| {
            usize::from(*choice) >= option_count || choices[..i].contains(choice)
        })
    {
        return Err(Error::Malformed);
    }
    Ok(())
}

fn check_body(body: &Body) -> Result<(), Error> {
    match body {
        Body::Text { text, .. } | Body::Message { text, .. } | Body::Edit { text, .. }
            if text.len() > MAX_TEXT_BYTES =>
        {
            Err(Error::TooLarge)
        }
        Body::Unknown => Err(Error::Malformed),
        Body::Once { text, .. } if text.is_empty() || text.len() > MAX_ONCE_BYTES => {
            Err(Error::TooLarge)
        }
        Body::Poll {
            question, options, ..
        } => check_poll(question, options),
        Body::Vote { choices, .. } => check_choices(choices, MAX_POLL_OPTIONS, true),
        Body::Event {
            title,
            duration,
            place,
            ..
        } => check_event(title, *duration, place.as_deref()),
        Body::Rsvp { answer, .. } => check_rsvp(*answer),
        Body::EventChange { change, .. } => match change {
            EventUpdate::Time { duration, .. } => check_event_duration(*duration),
            EventUpdate::Cancel => Ok(()),
        },
        // One level: a copy of a copy is no message anyone sent.
        // ADR-042: the admin token goes to the admin's primary device alone.
        // ADR-067: a profile write is never chat content in a copy; its only
        // one-to-one use is the bare catch-up copy.
        Body::Copy { body, .. }
            if matches!(**body, Body::Copy { .. })
                || matches!(
                    **body,
                    Body::ModDelete { .. }
                        | Body::ModMute { .. }
                        | Body::GroupProfile { .. }
                        | Body::GroupPack { .. }
                        | Body::GroupLabels { .. }
                        | Body::GroupChannels { .. }
                        | Body::GroupChannelsV2 { .. }
                        | Body::ChannelRules { .. }
                        | Body::InChannel { .. }
                )
                || direct_only(body) =>
        {
            Err(Error::Malformed)
        }
        Body::Copy { body, .. } => check_body(body),
        Body::Receipt {
            messages, files, ..
        } if messages.len() > MAX_RECEIPT_IDS || files.len() > MAX_RECEIPT_IDS => {
            Err(Error::TooLarge)
        }
        Body::GroupInvite {
            roster,
            relay_url,
            onion_url,
            ..
        } => {
            roster.check()?;
            check_urls(relay_url, onion_url.as_deref())
        }
        Body::GroupRoster { roster } | Body::GroupMove { roster, .. } => roster.check(),
        Body::GroupAdmins { group, chain } => check_admin_chain(group, chain),
        Body::GroupModerators { group, list } if list.group == *group => list.check(),
        Body::GroupModerators { .. } => Err(Error::Malformed),
        Body::ModMute { at, until, .. } => check_mute_time(*at, *until),
        Body::GroupProfile { nickname, icon, .. } => {
            if let Some(nickname) = nickname {
                check_nickname(nickname)?;
            }
            if icon.is_some_and(|i| i >= GROUP_ICON_COUNT) {
                return Err(Error::Malformed);
            }
            Ok(())
        }
        Body::GroupLabels { seq, labels, .. } => check_group_labels(*seq, labels),
        Body::GroupChannels { seq, channels, .. } | Body::GroupChannelsV2 { seq, channels, .. } => {
            if channels.iter().any(|c| c.admins_only)
                != matches!(body, Body::GroupChannelsV2 { .. })
            {
                return Err(Error::Malformed);
            }
            check_group_channels(*seq, channels)
        }
        Body::ChannelRules {
            seq,
            slow,
            speakers,
            ..
        } => check_channel_rules(*seq, *slow, speakers),
        Body::InChannel { channel, body } => channel_post(channel, body).map(|_| ()),
        Body::GroupPack { pack, .. } => match pack {
            Some(p) if p.is_empty() => Err(Error::Malformed),
            Some(p) if p.len() > MAX_GROUP_PACK_BYTES => Err(Error::TooLarge),
            _ => Ok(()),
        },
        Body::Status {
            seq,
            dnd,
            text,
            until,
            ..
        } => check_status(*seq, *dnd, text.as_deref(), *until),
        Body::GroupKey { key, .. } if key.0.len() > MAX_GROUP_KEY_BYTES => Err(Error::TooLarge),
        Body::LinkedContact { contact } => {
            check_nickname(&contact.nickname)?;
            contact.petname.as_deref().map_or(Ok(()), check_nickname)?;
            contact.devices.as_ref().map_or(Ok(()), DeviceList::check)?;
            check_queues(&contact.queues)
        }
        Body::OwnDevices {
            list,
            labels,
            nickname,
        } => {
            list.check()?;
            check_nickname(nickname)?;
            if labels.len() > MAX_DEVICES {
                return Err(Error::TooLarge);
            }
            labels.iter().try_for_each(|(_, l)| check_label(l))
        }
        Body::Devices { list, queues } => {
            list.check()?;
            check_queues(queues)
        }
        Body::GroupDevices { list, readers, .. } => {
            list.check()?;
            if readers.len() > MAX_DEVICES {
                return Err(Error::TooLarge);
            }
            Ok(())
        }
        Body::OwnQueue { queue, .. } | Body::SiblingQueue { queue, .. } => {
            check_queues(std::slice::from_ref(queue))
        }
        Body::ContactRequest { note, .. } | Body::ContactRequestV2 { note, .. }
            if note.len() > MAX_NOTE_BYTES =>
        {
            Err(Error::TooLarge)
        }
        Body::ContactRequest { nickname, .. }
        | Body::ContactRequestV2 { nickname, .. }
        | Body::ContactAccept { nickname } => check_nickname(nickname),
        Body::QueueOffer {
            relay_url,
            onion_url,
            ..
        } => check_urls(relay_url, onion_url.as_deref()),
        Body::File {
            name,
            size,
            index,
            data,
            ..
        } => {
            check_file_name(name)?;
            if *size == 0 || *size > MAX_FILE_BYTES {
                return Err(Error::TooLarge);
            }
            if data.len() != chunk_len(*size, *index).ok_or(Error::Malformed)? {
                return Err(Error::Malformed);
            }
            Ok(())
        }
        // ADR-046: what a note can be, one level deep.
        Body::Note { body } => match **body {
            // ADR-046 amendment 1: a reaction stars a note.
            Body::Message { .. }
            | Body::Edit { .. }
            | Body::Delete { .. }
            | Body::File { .. }
            | Body::React { .. } => check_body(body),
            _ => Err(Error::Malformed),
        },
        Body::IntroAsk { nickname, .. } => check_nickname(nickname),
        Body::IntroGrant { invite, .. } => invite.check(),
        Body::IntroOffer {
            nickname, invite, ..
        } => {
            check_nickname(nickname)?;
            invite.check()
        }
        Body::FileOffer { name, size, .. } => {
            check_file_name(name)?;
            if *size == 0 || *size > MAX_LARGE_FILE_BYTES {
                return Err(Error::TooLarge);
            }
            Ok(())
        }
        // The exact length needs the offer's size; the receiver checks it.
        Body::FilePart { index, data, .. }
            if data.is_empty()
                || data.len() > LARGE_CHUNK
                || usize::from(*index) >= large_chunks(MAX_LARGE_FILE_BYTES) =>
        {
            Err(Error::Malformed)
        }
        Body::FileAck { next, .. } if usize::from(*next) > large_chunks(MAX_LARGE_FILE_BYTES) => {
            Err(Error::Malformed)
        }
        // ADR-064: an author without a message it belongs to is nonsense.
        Body::Pin {
            target: None,
            author: Some(_),
            ..
        } => Err(Error::Malformed),
        Body::GroupJoinRequest {
            nickname,
            reply_send_id,
            ..
        } => {
            check_nickname(nickname)?;
            if *reply_send_id == [0; 16] {
                return Err(Error::Malformed);
            }
            Ok(())
        }
        Body::GroupJoinResult { full, invite } => match (full, invite) {
            (true, None) => Ok(()),
            (false, Some(invite)) => check_join_invite(invite),
            _ => Err(Error::Malformed),
        },
        Body::GroupMemberDevices { group, list } => {
            if *group == [0; 16] {
                return Err(Error::Malformed);
            }
            list.check()
        }
        Body::GroupDeviceGrant {
            group,
            device,
            invite,
        } => {
            if invite.roster.group != *group || *device == [0; 32] {
                return Err(Error::Malformed);
            }
            check_join_invite(invite)
        }
        _ => Ok(()),
    }
}

/// ADR-078: what a join result or a device grant carries, checked alike.
fn check_join_invite(invite: &GroupJoinInvite) -> Result<(), Error> {
    if invite.send_id == [0; 16] {
        return Err(Error::Malformed);
    }
    invite.roster.check()?;
    // Empty like an invite's: a single-admin group has no lists yet.
    if !invite.admins.is_empty() {
        check_admin_chain(&invite.roster.group, &invite.admins)?;
    }
    match &invite.moderators {
        Some(list) if list.group == invite.roster.group => list.check(),
        Some(_) => Err(Error::Malformed),
        None => Ok(()),
    }?;
    check_urls(&invite.relay_url, invite.onion_url.as_deref())
}

/// Number of chunks a file of `size` bytes takes.
pub fn file_chunks(size: u32) -> usize {
    (size as usize).div_ceil(FILE_CHUNK)
}

/// Exact data length of chunk `index`, or `None` past the last chunk.
pub fn chunk_len(size: u32, index: u16) -> Option<usize> {
    let start = usize::from(index) * FILE_CHUNK;
    (start < size as usize).then(|| (size as usize - start).min(FILE_CHUNK))
}

/// Number of parts a document of `size` bytes takes (ADR-043).
pub fn large_chunks(size: u32) -> usize {
    (size as usize).div_ceil(LARGE_CHUNK)
}

/// Exact data length of part `index`, or `None` past the last part.
pub fn large_chunk_len(size: u32, index: u16) -> Option<usize> {
    let start = usize::from(index) * LARGE_CHUNK;
    (start < size as usize).then(|| (size as usize - start).min(LARGE_CHUNK))
}

/// Control characters drive a terminal; bidi overrides reorder what is
/// around them. Neither belongs in anything a peer gets shown.
pub fn is_unsafe_char(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// A name only, never a path: the receiver joins it to a folder it picked.
pub fn check_file_name(name: &str) -> Result<(), Error> {
    if name.len() > MAX_FILE_NAME_BYTES {
        return Err(Error::TooLarge);
    }
    if name.trim().is_empty()
        || matches!(name, "." | "..")
        || name
            .chars()
            .any(|c| is_unsafe_char(c) || matches!(c, '/' | '\\'))
    {
        return Err(Error::Malformed);
    }
    Ok(())
}

/// Accepts only the canonical encoding: postcard tolerates overlong varints,
/// so the value must re-encode to exactly the input (found by fuzzing).
/// Control characters would let a peer drive the recipient's terminal.
pub fn check_nickname(nickname: &str) -> Result<(), Error> {
    if nickname.len() > MAX_NICKNAME_BYTES {
        return Err(Error::TooLarge);
    }
    if nickname.trim().is_empty() || nickname.chars().any(char::is_control) {
        return Err(Error::Malformed);
    }
    Ok(())
}

/// ADR-068: a status text, one line of at most 80 characters.
pub fn check_status_text(text: &str) -> Result<(), Error> {
    if text.len() > MAX_STATUS_BYTES || text.chars().count() > MAX_STATUS_CHARS {
        return Err(Error::TooLarge);
    }
    if text.trim().is_empty() || text.chars().any(char::is_control) {
        return Err(Error::Malformed);
    }
    Ok(())
}

/// ADR-068: one meaning per body. An end without anything to end, a zero
/// end or a zero `seq` (the register's "never written") are nonsense.
pub fn check_status(
    seq: u64,
    dnd: bool,
    text: Option<&str>,
    until: Option<u64>,
) -> Result<(), Error> {
    if let Some(text) = text {
        check_status_text(text)?;
    }
    let reset = !dnd && text.is_none();
    if seq == 0 || until == Some(0) || (reset && until.is_some()) {
        return Err(Error::Malformed);
    }
    Ok(())
}

/// ADR-075: `post` wrapped for `channel`; checked as the receiver will.
pub fn in_channel(channel: [u8; 16], post: &Body) -> Result<Body, Error> {
    let body = postcard::to_allocvec(post).map_err(|_| Error::Malformed)?;
    channel_post(&channel, &body)?;
    Ok(Body::InChannel { channel, body })
}

/// ADR-075: the post inside an `InChannel`, decoded on its own, one level
/// deep. Only content that opens a row may be wrapped, never in `#general`.
pub fn channel_post(channel: &[u8; 16], body: &[u8]) -> Result<Body, Error> {
    if *channel == GENERAL_CHANNEL {
        return Err(Error::Malformed);
    }
    let post: Body = decode_exact(body)?;
    match post {
        Body::Message { .. } | Body::Poll { .. } | Body::Event { .. } => {}
        Body::File { index: 0, .. } => {}
        _ => return Err(Error::Malformed),
    }
    check_body(&post)?;
    Ok(post)
}

fn decode_exact<'a, T: Serialize + Deserialize<'a>>(bytes: &'a [u8]) -> Result<T, Error> {
    let value: T = postcard::from_bytes(bytes).map_err(|_| Error::Malformed)?;
    match postcard::to_allocvec(&value) {
        Ok(canonical) if canonical == bytes => Ok(value),
        _ => Err(Error::Malformed),
    }
}

/// serde supports arrays only up to 32 elements; signatures are 64 bytes.
mod serde_big_array {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(v: &[u8; 64], s: S) -> Result<S::Ok, S::Error> {
        let mut halves = ([0u8; 32], [0u8; 32]);
        halves.0.copy_from_slice(&v[..32]);
        halves.1.copy_from_slice(&v[32..]);
        halves.serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; 64], D::Error> {
        let (a, b) = <([u8; 32], [u8; 32])>::deserialize(d)?;
        let mut out = [0; 64];
        out[..32].copy_from_slice(&a);
        out[32..].copy_from_slice(&b);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(len: usize) -> Inner {
        Inner {
            sender: [1; 32],
            recipient: [2; 32],
            seq: 1,
            body: Body::Text {
                sent_at: 0,
                expires_in: None,
                text: "a".repeat(len),
            },
        }
    }

    fn with(body: Body) -> Inner {
        Inner {
            sender: [1; 32],
            recipient: [2; 32],
            seq: 7,
            body,
        }
    }

    /// Pads raw `Inner` bytes the way `to_padded` does.
    fn pad(mut buf: Vec<u8>) -> Vec<u8> {
        let bucket = *BUCKETS.iter().find(|&&b| b > buf.len()).unwrap();
        buf.push(0x80);
        buf.resize(bucket, 0);
        buf
    }

    #[test]
    fn adr_025_kinds_roundtrip() {
        let target = Ref {
            id: u64::MAX,
            theirs: true,
        };
        for body in [
            Body::Message {
                id: u64::MAX,
                sent_at: u64::MAX,
                expires_in: Some(u32::MAX),
                reply_to: Some(target),
                text: "a".repeat(MAX_TEXT_BYTES),
            },
            Body::Edit {
                id: 3,
                text: "fixed".into(),
            },
            Body::Delete { id: 3 },
            Body::React {
                target,
                reaction: Some(REACTIONS - 1),
            },
            Body::React {
                target,
                reaction: None,
            },
            Body::Understands { level: UNDERSTANDS },
        ] {
            let inner = with(body);
            assert_eq!(
                Inner::from_padded(&inner.to_padded().unwrap()).unwrap(),
                inner
            );
        }
    }

    #[test]
    fn adr_025_texts_keep_the_limit() {
        for body in [
            Body::Message {
                id: 1,
                sent_at: 0,
                expires_in: None,
                reply_to: None,
                text: "a".repeat(MAX_TEXT_BYTES + 1),
            },
            Body::Edit {
                id: 1,
                text: "a".repeat(MAX_TEXT_BYTES + 1),
            },
        ] {
            assert!(matches!(with(body).to_padded(), Err(Error::TooLarge)));
        }
    }

    #[test]
    fn known_kinds_counts_every_kind_on_the_wire() {
        // The last kind on the wire is `KNOWN_KINDS - 1`, right after the head.
        let last = Body::IntroDecline { intro: 1 };
        let raw = postcard::to_allocvec(&with(last)).unwrap();
        let head = postcard::to_allocvec(&(&[1u8; 32], &[2u8; 32], 7u64)).unwrap();
        assert_eq!(raw[head.len()], 40);
        let raw = postcard::to_allocvec(&with(Body::IntroOffer {
            intro: 1,
            nickname: "c".into(),
            invite: Invite {
                version: INVITE_VERSION,
                relay_url: "wss://r/".into(),
                onion_url: None,
                identity: Identity {
                    ed25519: [1; 32],
                    curve25519: [2; 32],
                    signature: [3; 64],
                },
                queue: [4; 16],
                code: [5; 16],
            },
        }))
        .unwrap();
        assert_eq!(raw[head.len()], 41);
        let note = Body::Note {
            body: Box::new(Body::Delete { id: 1 }),
        };
        let raw = postcard::to_allocvec(&with(note)).unwrap();
        assert_eq!(raw[head.len()], 42);
        let raw = postcard::to_allocvec(&with(Body::ModMute {
            member: [3; 32],
            list_no: 1,
            at: 1,
            until: None,
        }))
        .unwrap();
        assert_eq!(raw[head.len()], 49);
        let raw = postcard::to_allocvec(&with(Body::EventChange {
            id: 1,
            seq: 1,
            change: EventUpdate::Cancel,
        }))
        .unwrap();
        assert_eq!(raw[head.len()], 52);
        let raw = postcard::to_allocvec(&with(Body::GroupProfile {
            group: [2; 16],
            seq: 1,
            device: [3; 32],
            nickname: None,
            icon: None,
        }))
        .unwrap();
        assert_eq!(raw[head.len()], 53);
        let raw = postcard::to_allocvec(&with(Body::Status {
            seq: 1,
            device: [3; 32],
            dnd: true,
            text: None,
            until: None,
        }))
        .unwrap();
        assert_eq!(raw[head.len()], 54);
        let raw = postcard::to_allocvec(&with(Body::GroupPack {
            group: [2; 16],
            seq: 1,
            device: [3; 32],
            pack: None,
        }))
        .unwrap();
        assert_eq!(raw[head.len()], 55);
        let raw = postcard::to_allocvec(&with(labels_body(1, vec![]))).unwrap();
        assert_eq!(u32::from(raw[head.len()]), 56);
        let raw = postcard::to_allocvec(&with(channels_body(1, vec![]))).unwrap();
        assert_eq!(u32::from(raw[head.len()]), 57);
        let raw = postcard::to_allocvec(&with(in_channel_body(text_post(1)))).unwrap();
        assert_eq!(u32::from(raw[head.len()]), 58);
        let raw = postcard::to_allocvec(&with(announcements())).unwrap();
        assert_eq!(raw[head.len()], 59);
        let raw = postcard::to_allocvec(&with(rules(30, vec![[3; 32]]))).unwrap();
        assert_eq!(raw[head.len()], 60);
        let raw = postcard::to_allocvec(&with(once("x"))).unwrap();
        assert_eq!(raw[head.len()], 61);
        let raw = postcard::to_allocvec(&with(join_request())).unwrap();
        assert_eq!(raw[head.len()], 62);
        let raw = postcard::to_allocvec(&with(join_result(false))).unwrap();
        assert_eq!(raw[head.len()], 63);
        let raw = postcard::to_allocvec(&with(member_devices())).unwrap();
        assert_eq!(raw[head.len()], 64);
        let raw = postcard::to_allocvec(&with(device_grant())).unwrap();
        assert_eq!(raw[head.len()], 65);
        assert_eq!(u32::from(raw[head.len()]), KNOWN_KINDS - 1);
    }

    fn status(dnd: bool, text: Option<String>, until: Option<u64>) -> Body {
        Body::Status {
            seq: 7,
            device: [3; 32],
            dnd,
            text,
            until,
        }
    }

    #[test]
    fn statuses_round_trip_one_to_one() {
        for body in [
            status(true, None, None),
            status(
                false,
                Some("on holiday until Monday".into()),
                Some(u64::MAX),
            ),
            status(true, Some("a".repeat(MAX_STATUS_CHARS)), Some(1)),
            status(false, Some("я".repeat(MAX_STATUS_CHARS)), None),
            status(false, Some("😀".repeat(MAX_STATUS_CHARS)), None),
            // The reset.
            status(false, None, None),
        ] {
            let inner = with(body);
            let padded = inner.to_padded().unwrap();
            assert_eq!(padded.len(), 512);
            assert_eq!(Inner::from_padded(&padded), Ok(inner));
        }
    }

    #[test]
    fn malformed_statuses_are_rejected_when_built_and_decoded() {
        let mut zero_seq = status(true, None, None);
        if let Body::Status { seq, .. } = &mut zero_seq {
            *seq = 0;
        }
        for body in [
            status(false, Some("a".repeat(MAX_STATUS_CHARS + 1)), None),
            status(false, Some("é".repeat(MAX_STATUS_CHARS + 1)), None),
            // 80 characters, but over the byte bound.
            status(
                false,
                Some(format!("{}a", "😀".repeat(MAX_STATUS_BYTES / 4))),
                None,
            ),
            status(false, Some(String::new()), None),
            status(false, Some("   ".into()), None),
            status(false, Some("two\nlines".into()), None),
            status(false, Some("cr\r".into()), None),
            status(false, Some("\u{1b}[31m".into()), None),
            status(true, None, Some(0)),
            // An end with nothing to end.
            status(false, None, Some(5)),
            zero_seq,
        ] {
            let inner = with(body);
            assert!(matches!(
                inner.to_padded(),
                Err(Error::Malformed | Error::TooLarge)
            ));
            let raw = postcard::to_allocvec(&inner).unwrap();
            assert!(matches!(
                Inner::from_padded(&pad(raw)),
                Err(Error::Malformed | Error::TooLarge)
            ));
        }
        assert_eq!(
            check_status_text(&"a".repeat(MAX_STATUS_CHARS + 1)),
            Err(Error::TooLarge)
        );
        // Trailing bytes and a cut input stay malformed.
        let raw = postcard::to_allocvec(&with(status(true, Some("away".into()), None))).unwrap();
        let mut trailed = raw.clone();
        trailed.extend(b"x");
        assert_eq!(Inner::from_padded(&pad(trailed)), Err(Error::Malformed));
        assert!(Inner::from_padded(&pad(raw[..raw.len() - 1].to_vec())).is_err());
    }

    #[test]
    fn a_status_never_goes_in_a_group_a_copy_or_a_note() {
        let body = status(true, Some("away".into()), None);
        let group = GroupInner {
            sender: [1; 32],
            group: [2; 16],
            body: body.clone(),
        };
        assert!(group.to_padded().is_err());
        assert_eq!(
            GroupInner::from_padded(&pad(postcard::to_allocvec(&group).unwrap())),
            Err(Error::Malformed)
        );
        for wrapped in [
            Body::Copy {
                contact: [2; 32],
                body: Box::new(body.clone()),
            },
            Body::Note {
                body: Box::new(body),
            },
        ] {
            let raw = postcard::to_allocvec(&with(wrapped)).unwrap();
            assert_eq!(Inner::from_padded(&pad(raw)), Err(Error::Malformed));
        }
    }

    #[test]
    fn pins_round_trip_in_chats_groups_and_one_level_copies() {
        let target = Ref {
            id: u64::MAX,
            theirs: true,
        };
        for body in [
            Body::Pin {
                target: Some(target),
                author: Some([3; 32]),
                at: u64::MAX,
            },
            Body::Pin {
                target: Some(target),
                author: None,
                at: 0,
            },
            Body::Pin {
                target: None,
                author: None,
                at: 1,
            },
        ] {
            let inner = with(body.clone());
            assert_eq!(Inner::from_padded(&inner.to_padded().unwrap()), Ok(inner));
            let group = GroupInner {
                sender: [1; 32],
                group: [2; 16],
                body: body.clone(),
            };
            assert_eq!(
                GroupInner::from_padded(&group.to_padded().unwrap()),
                Ok(group)
            );
            let copy = with(Body::Copy {
                contact: [2; 32],
                body: Box::new(body.clone()),
            });
            assert_eq!(Inner::from_padded(&copy.to_padded().unwrap()), Ok(copy));
            let note = with(Body::Note {
                body: Box::new(body),
            });
            assert_eq!(
                Inner::from_padded(&pad(postcard::to_allocvec(&note).unwrap())),
                Err(Error::Malformed)
            );
        }
    }

    #[test]
    fn malformed_pins_are_rejected_by_the_wire_decoder() {
        let bad = with(Body::Pin {
            target: None,
            author: Some([3; 32]),
            at: 1,
        });
        assert_eq!(bad.to_padded(), Err(Error::Malformed));
        assert_eq!(
            Inner::from_padded(&pad(postcard::to_allocvec(&bad).unwrap())),
            Err(Error::Malformed)
        );
        let group = GroupInner {
            sender: [1; 32],
            group: [2; 16],
            body: bad.body.clone(),
        };
        assert_eq!(
            GroupInner::from_padded(&pad(postcard::to_allocvec(&group).unwrap())),
            Err(Error::Malformed)
        );
        // Cut short inside the pin's fields, and trailing bytes.
        let good = with(Body::Pin {
            target: Some(Ref {
                id: 1,
                theirs: true,
            }),
            author: Some([3; 32]),
            at: 1,
        });
        let raw = postcard::to_allocvec(&good).unwrap();
        for cut in [raw.len() - 1, raw.len() - 32, raw.len() - 33] {
            assert!(matches!(
                Inner::from_padded(&pad(raw[..cut].to_vec())),
                Err(Error::Malformed)
            ));
        }
        let mut trailed = raw;
        trailed.extend(b"x");
        assert!(matches!(
            Inner::from_padded(&pad(trailed)),
            Err(Error::Malformed)
        ));
    }

    #[test]
    fn polls_round_trip_in_groups_and_one_level_copies() {
        for body in [
            Body::Poll {
                id: 1,
                sent_at: 2,
                expires_in: Some(60),
                question: "When?".into(),
                options: vec!["Today".into(), "Tomorrow".into()],
                multi: true,
            },
            Body::Vote {
                target: Ref {
                    id: 1,
                    theirs: true,
                },
                author: [3; 32],
                choices: vec![0, 1],
                seq: 1,
            },
            Body::PollClose { id: 1 },
        ] {
            let group = GroupInner {
                sender: [1; 32],
                group: [2; 16],
                body: body.clone(),
            };
            assert_eq!(
                GroupInner::from_padded(&group.to_padded().unwrap()),
                Ok(group)
            );
            let copy = with(Body::Copy {
                contact: [2; 32],
                body: Box::new(body.clone()),
            });
            assert_eq!(Inner::from_padded(&copy.to_padded().unwrap()), Ok(copy));
            let note = with(Body::Note {
                body: Box::new(body),
            });
            assert_eq!(
                Inner::from_padded(&pad(postcard::to_allocvec(&note).unwrap())),
                Err(Error::Malformed)
            );
        }
    }

    #[test]
    fn malformed_poll_fields_are_rejected_by_the_wire_decoder() {
        let poll = |question: String, options| Body::Poll {
            id: 1,
            sent_at: 0,
            expires_in: None,
            question,
            options,
            multi: false,
        };
        let options = || vec!["a".into(), "b".into()];
        let vote = |choices| Body::Vote {
            target: Ref {
                id: 1,
                theirs: true,
            },
            author: [3; 32],
            choices,
            seq: 1,
        };
        for body in [
            poll("Q".into(), vec![]),
            poll("Q".into(), vec!["a".into()]),
            poll("Q".into(), vec!["a".into(); 11]),
            poll("Q".into(), vec!["a".into(), " ".into()]),
            poll("Q".into(), vec!["a".into(), "é".repeat(101)]),
            poll(" ".into(), options()),
            poll("a".repeat(MAX_TEXT_BYTES + 1), options()),
            poll("a".repeat(MAX_TEXT_BYTES), options()),
            vote(vec![0, 0]),
            vote(vec![10]),
            vote(vec![0; 11]),
        ] {
            let inner = with(body.clone());
            let group = GroupInner {
                sender: [1; 32],
                group: [2; 16],
                body,
            };
            assert_eq!(inner.to_padded(), Err(Error::Malformed));
            assert_eq!(
                Inner::from_padded(&pad(postcard::to_allocvec(&inner).unwrap())),
                Err(Error::Malformed)
            );
            assert_eq!(
                GroupInner::from_padded(&pad(postcard::to_allocvec(&group).unwrap())),
                Err(Error::Malformed)
            );
        }
        assert_eq!(check_choices(&[2], 2, true), Err(Error::Malformed));
        assert_eq!(check_choices(&[0, 1], 2, false), Err(Error::Malformed));
        assert_eq!(check_choices(&[], 2, false), Ok(()));
        assert_eq!(check_poll("Q", &vec!["é".repeat(100); 10]), Ok(()));
    }

    #[test]
    fn events_round_trip_in_groups_and_one_level_copies() {
        for body in [
            Body::Event {
                id: 1,
                sent_at: 2,
                expires_in: Some(60),
                title: "Picnic".into(),
                starts_at: 1_800_000_000,
                duration: Some(3600),
                place: Some("park".into()),
            },
            Body::Rsvp {
                target: Ref {
                    id: 1,
                    theirs: true,
                },
                author: [3; 32],
                answer: RSVP_GOING,
                seq: 1,
            },
            Body::EventChange {
                id: 1,
                seq: 1,
                change: EventUpdate::Time {
                    starts_at: 1_800_000_100,
                    duration: None,
                },
            },
            Body::EventChange {
                id: 1,
                seq: 2,
                change: EventUpdate::Cancel,
            },
        ] {
            let group = GroupInner {
                sender: [1; 32],
                group: [2; 16],
                body: body.clone(),
            };
            assert_eq!(
                GroupInner::from_padded(&group.to_padded().unwrap()),
                Ok(group)
            );
            let copy = with(Body::Copy {
                contact: [2; 32],
                body: Box::new(body.clone()),
            });
            assert_eq!(Inner::from_padded(&copy.to_padded().unwrap()), Ok(copy));
            let note = with(Body::Note {
                body: Box::new(body),
            });
            assert_eq!(
                Inner::from_padded(&pad(postcard::to_allocvec(&note).unwrap())),
                Err(Error::Malformed)
            );
        }
    }

    #[test]
    fn malformed_event_fields_are_rejected_by_the_wire_decoder() {
        let event = |title: String, duration, place| Body::Event {
            id: 1,
            sent_at: 0,
            expires_in: None,
            title,
            starts_at: 1,
            duration,
            place,
        };
        let change = |duration| Body::EventChange {
            id: 1,
            seq: 1,
            change: EventUpdate::Time {
                starts_at: 1,
                duration,
            },
        };
        for body in [
            event(" ".into(), None, None),
            event("é".repeat(201), None, None),
            event("bad\u{202E}".into(), None, None),
            event("ok".into(), None, Some(" ".into())),
            event("ok".into(), None, Some("é".repeat(201))),
            event("ok".into(), None, Some("bad\nplace".into())),
            event("ok".into(), Some(0), None),
            event("ok".into(), Some(MAX_EVENT_DURATION_SECS + 1), None),
            Body::Rsvp {
                target: Ref {
                    id: 1,
                    theirs: true,
                },
                author: [3; 32],
                answer: 4,
                seq: 1,
            },
            change(Some(0)),
            change(Some(MAX_EVENT_DURATION_SECS + 1)),
        ] {
            let group = GroupInner {
                sender: [1; 32],
                group: [2; 16],
                body: body.clone(),
            };
            assert_eq!(with(body.clone()).to_padded(), Err(Error::Malformed));
            assert_eq!(
                GroupInner::from_padded(&pad(postcard::to_allocvec(&group).unwrap())),
                Err(Error::Malformed)
            );
        }
        assert_eq!(check_rsvp(RSVP_CANT_GO), Ok(()));
        assert_eq!(check_event_duration(Some(MAX_EVENT_DURATION_SECS)), Ok(()));
    }

    #[test]
    fn group_profiles_round_trip_in_groups_and_one_to_one() {
        for body in [
            Body::GroupProfile {
                group: [2; 16],
                seq: 1,
                device: [3; 32],
                nickname: Some("Alice".into()),
                icon: Some(14),
            },
            Body::GroupProfile {
                group: [2; 16],
                seq: u64::MAX,
                device: [3; 32],
                nickname: None,
                icon: None,
            },
            Body::GroupProfile {
                group: [2; 16],
                seq: 2,
                device: [3; 32],
                nickname: Some("é".repeat(16)),
                icon: Some(0),
            },
        ] {
            let inner = with(body.clone());
            assert_eq!(Inner::from_padded(&inner.to_padded().unwrap()), Ok(inner));
            let group = GroupInner {
                sender: [1; 32],
                group: [2; 16],
                body: body.clone(),
            };
            assert_eq!(
                GroupInner::from_padded(&group.to_padded().unwrap()),
                Ok(group)
            );
            // ADR-067: never chat content in a copy, never a note.
            let copy = with(Body::Copy {
                contact: [2; 32],
                body: Box::new(body.clone()),
            });
            assert_eq!(
                Inner::from_padded(&pad(postcard::to_allocvec(&copy).unwrap())),
                Err(Error::Malformed)
            );
            let note = with(Body::Note {
                body: Box::new(body),
            });
            assert_eq!(
                Inner::from_padded(&pad(postcard::to_allocvec(&note).unwrap())),
                Err(Error::Malformed)
            );
        }
    }

    fn labels_body(seq: u64, labels: Vec<GroupLabel>) -> Body {
        Body::GroupLabels {
            group: [2; 16],
            device: [1; 32],
            seq,
            labels,
        }
    }

    #[test]
    fn group_labels_validate_both_directions() {
        let label = |name: &str, n: u8| GroupLabel {
            name: name.into(),
            members: (0..n).map(|i| [i; 32]).collect(),
        };
        let full: Vec<_> = (0..16)
            .map(|i| label(&format!("{}{:04}", "界".repeat(20), i), 4))
            .collect();
        let inner = with(labels_body(u64::MAX, full.clone()));
        let bytes = inner.to_padded().unwrap();
        assert_eq!(bytes.len(), 4096);
        assert_eq!(Inner::from_padded(&bytes), Ok(inner.clone()));
        let group = GroupInner {
            sender: [1; 32],
            group: [2; 16],
            body: inner.body,
        };
        let bytes = group.to_padded().unwrap();
        assert_eq!(bytes.len(), 4096);
        assert_eq!(GroupInner::from_padded(&bytes), Ok(group));
        let bad = |body| {
            let inner = with(body);
            assert!(inner.to_padded().is_err());
            assert_eq!(
                Inner::from_padded(&pad(postcard::to_allocvec(&inner).unwrap())),
                Err(Error::Malformed)
            );
        };
        for name in [
            "",
            "_x",
            "-x",
            "a b",
            "b!",
            "x\n",
            "ALL",
            "Here",
            &"a".repeat(25),
            &"界".repeat(22),
        ] {
            bad(labels_body(1, vec![label(name, 1)]));
        }
        bad(labels_body(0, vec![]));
        bad(labels_body(1, vec![label("Я", 1), label("я", 1)]));
        bad(labels_body(1, vec![label("a", 0)]));
        bad(labels_body(1, vec![label("a", 33)]));
        let mut dup = label("a", 1);
        dup.members.push([0; 32]);
        bad(labels_body(1, vec![dup]));
        bad(labels_body(
            1,
            (0..17).map(|i| label(&i.to_string(), 1)).collect(),
        ));
        let mut over = full;
        over[0].members.push([4; 32]);
        bad(labels_body(1, over));
        let reset = labels_body(1, vec![]);
        bad(Body::Copy {
            contact: [1; 32],
            body: Box::new(reset.clone()),
        });
        bad(Body::Note {
            body: Box::new(reset.clone()),
        });
        let mut raw = postcard::to_allocvec(&with(reset)).unwrap();
        raw.push(0);
        assert_eq!(Inner::from_padded(&pad(raw.clone())), Err(Error::Malformed));
        let n = raw.len();
        raw[n - 2] = 128;
        assert_eq!(Inner::from_padded(&pad(raw)), Err(Error::Malformed));
    }

    fn channel(id: u8, name: &str) -> Channel {
        Channel {
            admins_only: false,
            id: [id; 16],
            name: name.into(),
        }
    }

    fn channels_body(seq: u64, channels: Vec<Channel>) -> Body {
        Body::GroupChannels {
            group: [2; 16],
            device: [1; 32],
            seq,
            channels,
        }
    }

    fn announcements() -> Body {
        Body::GroupChannelsV2 {
            group: [2; 16],
            device: [1; 32],
            seq: 1,
            channels: vec![
                channel(1, "chat"),
                Channel {
                    admins_only: true,
                    ..channel(2, "news")
                },
            ],
        }
    }

    #[test]
    fn announcement_flag_is_required_and_canonical() {
        let mut raw = postcard::to_allocvec(&group_with(announcements())).unwrap();
        assert_eq!(raw.pop(), Some(1));
        for suffix in [&[][..], &[0], &[2], &[1, 0]] {
            let mut bad = raw.clone();
            bad.extend_from_slice(suffix);
            assert!(GroupInner::from_padded(&pad(bad)).is_err());
        }
        let mut old = postcard::to_allocvec(&channels_body(
            1,
            vec![channel(1, "chat"), channel(2, "news")],
        ))
        .unwrap();
        assert_eq!(old.pop(), Some(b's'));
        let mut invalid = announcements();
        if let Body::GroupChannelsV2 { channels, .. } = &mut invalid {
            channels[1].id = channels[0].id;
        }
        assert!(with(invalid).to_padded().is_err());
    }

    fn text_post(id: u64) -> Body {
        Body::Message {
            id,
            sent_at: 1,
            expires_in: None,
            reply_to: None,
            text: "hi".into(),
        }
    }

    fn raw_in_channel(channel: [u8; 16], post: &Body) -> Body {
        Body::InChannel {
            channel,
            body: postcard::to_allocvec(post).unwrap(),
        }
    }

    fn in_channel_body(post: Body) -> Body {
        in_channel([9; 16], &post).unwrap()
    }

    fn file_chunk(name: &str, index: u16, data: Vec<u8>) -> Body {
        Body::File {
            id: u32::MAX,
            name: name.into(),
            size: u32::try_from(FILE_CHUNK * 2).unwrap(),
            index,
            expires_in: Some(u32::MAX),
            data,
        }
    }

    fn group_with(body: Body) -> GroupInner {
        GroupInner {
            sender: [1; 32],
            group: [2; 16],
            body,
        }
    }

    fn once(text: &str) -> Body {
        Body::Once {
            id: 9,
            sent_at: 1,
            expires_in: None,
            text: text.into(),
        }
    }

    /// ADR-077: a secret is 1 to 1024 bytes and goes only one to one: never
    /// in a group, a copy or a note.
    #[test]
    fn a_secret_shown_once_is_direct_and_bounded() {
        let inner = with(once(&"é".repeat(MAX_ONCE_BYTES / 2)));
        assert_eq!(Inner::from_padded(&inner.to_padded().unwrap()), Ok(inner));
        for bad in [once(""), once(&"x".repeat(MAX_ONCE_BYTES + 1))] {
            assert!(with(bad).to_padded().is_err());
        }
        assert!(group_with(once("x")).to_padded().is_err());
        for wrapped in [
            Body::Copy {
                contact: [4; 32],
                body: Box::new(once("x")),
            },
            Body::Note {
                body: Box::new(once("x")),
            },
        ] {
            assert!(with(wrapped).to_padded().is_err());
        }
    }

    fn join_request() -> Body {
        Body::GroupJoinRequest {
            identity: Identity {
                ed25519: [5; 32],
                curve25519: [6; 32],
                signature: [7; 64],
            },
            code: [8; 16],
            nickname: "anna".into(),
            level: GROUP_JOIN_LEVEL,
            reply_send_id: [9; 16],
        }
    }

    fn join_roster() -> Roster {
        Roster {
            group: [7; 16],
            no: 2,
            admin: [1; 32],
            name: "g".into(),
            members: vec![
                RosterMember {
                    ed25519: [1; 32],
                    curve25519: [1; 32],
                    nickname: "a".into(),
                    reader: [1; 16],
                },
                RosterMember {
                    ed25519: [5; 32],
                    curve25519: [6; 32],
                    nickname: "anna".into(),
                    reader: [2; 16],
                },
            ],
            expires_in: None,
            signature: [0; 64],
        }
    }

    fn join_result(full: bool) -> Body {
        Body::GroupJoinResult {
            full,
            invite: (!full).then(|| {
                Box::new(GroupJoinInvite {
                    admins: vec![admin_list(1, &[1])],
                    moderators: None,
                    roster: join_roster(),
                    relay_url: "wss://r/".into(),
                    onion_url: None,
                    send_id: [3; 16],
                    reader: ReaderGrant {
                        recv_id: [4; 16],
                        send_id: [2; 16],
                        token: [5; 32],
                    },
                })
            }),
        }
    }

    /// ADR-078: join traffic is one to one, exact and bounded; a result is
    /// either the bare `full` word or a complete invite, never anything in
    /// between.
    #[test]
    fn group_join_bodies_roundtrip_and_validate() {
        for body in [join_request(), join_result(false), join_result(true)] {
            let inner = with(body);
            assert_eq!(Inner::from_padded(&inner.to_padded().unwrap()), Ok(inner));
        }
        // Never in a group, a copy or a note.
        assert!(group_with(join_request()).to_padded().is_err());
        assert!(group_with(join_result(false)).to_padded().is_err());
        for body in [join_request(), join_result(false)] {
            for wrapped in [
                Body::Copy {
                    contact: [4; 32],
                    body: Box::new(body.clone()),
                },
                Body::Note {
                    body: Box::new(body.clone()),
                },
            ] {
                assert!(with(wrapped).to_padded().is_err());
            }
        }
        // A request needs a nickname within the limits and a reply queue.
        let fields = || match join_request() {
            Body::GroupJoinRequest {
                identity,
                code,
                level,
                ..
            } => (identity, code, level),
            _ => unreachable!(),
        };
        let (identity, code, level) = fields();
        let zero_reply = Body::GroupJoinRequest {
            identity: identity.clone(),
            code,
            nickname: "anna".into(),
            level,
            reply_send_id: [0; 16],
        };
        assert!(with(zero_reply).to_padded().is_err());
        let long_nick = Body::GroupJoinRequest {
            identity,
            code,
            nickname: "x".repeat(MAX_NICKNAME_BYTES + 1),
            level,
            reply_send_id: [9; 16],
        };
        assert!(with(long_nick).to_padded().is_err());
    }

    fn member_devices() -> Body {
        Body::GroupMemberDevices {
            group: [7; 16],
            list: devices(2),
        }
    }

    fn device_grant() -> Body {
        let Body::GroupJoinResult {
            invite: Some(invite),
            ..
        } = join_result(false)
        else {
            unreachable!()
        };
        Body::GroupDeviceGrant {
            group: [7; 16],
            device: [2; 32],
            invite,
        }
    }

    /// ADR-078, amendment 1: the device bodies are one to one, exact and
    /// bounded, and a grant belongs to the group it names.
    #[test]
    fn group_device_bodies_roundtrip_and_validate() {
        for body in [member_devices(), device_grant()] {
            let inner = with(body.clone());
            assert_eq!(Inner::from_padded(&inner.to_padded().unwrap()), Ok(inner));
            assert!(group_with(body.clone()).to_padded().is_err());
            for wrapped in [
                Body::Copy {
                    contact: [4; 32],
                    body: Box::new(body.clone()),
                },
                Body::Note {
                    body: Box::new(body.clone()),
                },
            ] {
                assert!(with(wrapped).to_padded().is_err());
            }
        }
        // A list that fails its own check: too many devices, or no group.
        let too_many = Body::GroupMemberDevices {
            group: [7; 16],
            list: devices(MAX_DEVICES as u8 + 1),
        };
        assert!(with(too_many).to_padded().is_err());
        let no_group = Body::GroupMemberDevices {
            group: [0; 16],
            list: devices(2),
        };
        assert!(with(no_group).to_padded().is_err());
        // A grant for another group, for no device, or with a bad invite.
        let Body::GroupDeviceGrant { invite, .. } = device_grant() else {
            unreachable!()
        };
        let other = Body::GroupDeviceGrant {
            group: [9; 16],
            device: [2; 32],
            invite: invite.clone(),
        };
        assert!(with(other).to_padded().is_err());
        let nobody = Body::GroupDeviceGrant {
            group: [7; 16],
            device: [0; 32],
            invite: invite.clone(),
        };
        assert!(with(nobody).to_padded().is_err());
        let no_queue = Body::GroupDeviceGrant {
            group: [7; 16],
            device: [2; 32],
            invite: Box::new(GroupJoinInvite {
                send_id: [0; 16],
                ..*invite
            }),
        };
        assert!(with(no_queue).to_padded().is_err());
    }

    /// ADR-078: halves of a result are refused, and so is junk in the rest.
    #[test]
    fn group_join_result_negative_tests() {
        let some_invite = || match join_result(false) {
            Body::GroupJoinResult { invite, .. } => invite.unwrap(),
            _ => unreachable!(),
        };
        // `full` carries no invite; success carries one.
        assert!(with(join_result(true)).to_padded().is_ok());
        let full_with_invite = Body::GroupJoinResult {
            full: true,
            invite: Some(some_invite()),
        };
        assert!(with(full_with_invite).to_padded().is_err());
        let success_without = Body::GroupJoinResult {
            full: false,
            invite: None,
        };
        assert!(with(success_without).to_padded().is_err());
        // The invite needs a queue, moderators of its group and its own chain.
        for (send_id, moderators, admins, ok) in [
            ([0; 16], None, vec![admin_list(1, &[1])], false),
            (
                [3; 16],
                Some(ModeratorList {
                    group: [9; 16],
                    ..moderator_list(vec![])
                }),
                vec![admin_list(1, &[1])],
                false,
            ),
            (
                [3; 16],
                Some(moderator_list(vec![])),
                vec![admin_list(1, &[1])],
                true,
            ),
            (
                [3; 16],
                None,
                vec![AdminList {
                    group: [9; 16],
                    ..admin_list(1, &[1])
                }],
                false,
            ),
            // An empty chain is fine: a single-admin group has no lists yet.
            ([3; 16], None, Vec::new(), true),
        ] {
            let invite = Box::new(GroupJoinInvite {
                admins,
                moderators,
                send_id,
                ..*some_invite()
            });
            let result = Body::GroupJoinResult {
                full: false,
                invite: Some(invite),
            };
            assert_eq!(with(result).to_padded().is_ok(), ok, "send_id {send_id:?}");
        }
    }

    /// ADR-078: a group code is exact about its prefix, version and tail,
    /// and never mixes with a contact invite or a link code.
    #[test]
    fn group_code_roundtrip_and_prefixes_never_mix() {
        let code = GroupCode {
            version: GROUP_CODE_VERSION,
            relay_url: "wss://relay.example.org/".into(),
            onion_url: Some(
                "ws://abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrstuv.onion/".into(),
            ),
            identity: Identity {
                ed25519: [1; 32],
                curve25519: [2; 32],
                signature: [3; 64],
            },
            queue: [4; 16],
            code: [9; 16],
        };
        let s = code.encode();
        assert!(s.starts_with("termchat-group:") && s.len() < 420, "{s}");
        assert_eq!(GroupCode::decode(&format!("  {s}\n")).unwrap(), code);
        assert_eq!(
            GroupCode::decode("termchat-group:!!!"),
            Err(Error::Malformed)
        );
        assert_eq!(GroupCode::decode(&s[1..]), Err(Error::Malformed));

        // No prefix takes another's payload.
        let invite = Invite {
            version: INVITE_VERSION,
            relay_url: code.relay_url.clone(),
            onion_url: code.onion_url.clone(),
            identity: code.identity.clone(),
            queue: code.queue,
            code: code.code,
        };
        assert_eq!(GroupCode::decode(&invite.encode()), Err(Error::Malformed));
        assert_eq!(
            GroupCode::decode(&invite.encode_link()),
            Err(Error::Malformed)
        );
        assert_eq!(Invite::decode(&s), Err(Error::Malformed));
        assert_eq!(Invite::decode_link(&s), Err(Error::Malformed));

        let raw = URL_SAFE_NO_PAD
            .decode(&s["termchat-group:".len()..])
            .unwrap();
        let with_prefix = |b: &[u8]| format!("termchat-group:{}", URL_SAFE_NO_PAD.encode(b));
        let mut old = raw.clone();
        old[0] = 0;
        assert_eq!(
            GroupCode::decode(&with_prefix(&old)),
            Err(Error::UnsupportedVersion)
        );
        let mut trailing = raw.clone();
        trailing.push(0);
        assert_eq!(
            GroupCode::decode(&with_prefix(&trailing)),
            Err(Error::Malformed)
        );
        let long = GroupCode {
            relay_url: "x".repeat(MAX_RELAY_URL + 1),
            ..code.clone()
        };
        assert_eq!(GroupCode::decode(&long.encode()), Err(Error::TooLarge));
        let zero = GroupCode {
            queue: [0; 16],
            ..code
        };
        assert_eq!(GroupCode::decode(&zero.encode()), Err(Error::Malformed));
    }

    fn rules(slow: u16, speakers: Vec<Ed25519Key>) -> Body {
        Body::ChannelRules {
            group: [2; 16],
            channel: [5; 16],
            seq: 1,
            device: [1; 32],
            slow,
            speakers,
        }
    }

    /// ADR-074 I16: rules travel in the group and directly for catch-up,
    /// never inside a copy or a note; only known intervals, distinct
    /// speakers, at most a group's worth, and no trailing bytes.
    #[test]
    fn channel_rules_are_bounded_and_canonical() {
        let full: Vec<_> = (0..MAX_GROUP_MEMBERS as u8).map(|k| [k; 32]).collect();
        for body in [rules(0, vec![]), rules(3600, full.clone())] {
            let group = group_with(body.clone());
            assert_eq!(
                GroupInner::from_padded(&group.to_padded().unwrap()),
                Ok(group)
            );
            let inner = with(body);
            assert_eq!(Inner::from_padded(&inner.to_padded().unwrap()), Ok(inner));
        }
        let mut over = full.clone();
        over.push([99; 32]);
        for bad in [
            rules(5, vec![]),
            rules(30, vec![[3; 32], [3; 32]]),
            Body::ChannelRules {
                group: [2; 16],
                channel: [5; 16],
                seq: 0,
                device: [1; 32],
                slow: 30,
                speakers: vec![],
            },
        ] {
            assert!(group_with(bad).to_padded().is_err());
        }
        // A list past the limit is refused.
        let raw = postcard::to_allocvec(&group_with(rules(30, over))).unwrap();
        assert!(GroupInner::from_padded(&pad(raw)).is_err());
        let mut raw = postcard::to_allocvec(&group_with(rules(30, vec![]))).unwrap();
        raw.push(0);
        assert!(GroupInner::from_padded(&pad(raw)).is_err());
        for wrapped in [
            Body::Copy {
                contact: [4; 32],
                body: Box::new(rules(30, vec![])),
            },
            Body::Note {
                body: Box::new(rules(30, vec![])),
            },
        ] {
            assert!(with(wrapped).to_padded().is_err());
        }
    }

    #[test]
    fn group_channels_roundtrip_both_directions_and_direct_copy() {
        let channels = (1..=15).map(|i| channel(i, &format!("dev{i}"))).collect();
        for body in [
            announcements(),
            channels_body(u64::MAX, channels),
            channels_body(1, vec![]),
        ] {
            let inner = with(body.clone());
            assert_eq!(
                Inner::from_padded(&inner.to_padded().unwrap()),
                Ok(inner.clone())
            );
            let group = group_with(body);
            assert_eq!(
                GroupInner::from_padded(&group.to_padded().unwrap()),
                Ok(group)
            );
        }
        let posts = [
            text_post(u64::MAX),
            Body::Poll {
                id: 0,
                sent_at: 1,
                expires_in: None,
                question: "q".into(),
                options: vec!["a".into(), "b".into()],
                multi: false,
            },
            Body::Event {
                id: 42,
                sent_at: 1,
                expires_in: None,
                title: "t".into(),
                starts_at: 2,
                duration: None,
                place: None,
            },
            file_chunk("a.txt", 0, vec![1; FILE_CHUNK]),
        ];
        for post in posts {
            let body = in_channel_body(post.clone());
            let Body::InChannel { channel, body: raw } = &body else {
                unreachable!()
            };
            assert_eq!(channel_post(channel, raw), Ok(post));
            let group = group_with(body.clone());
            assert_eq!(
                GroupInner::from_padded(&group.to_padded().unwrap()),
                Ok(group)
            );
            let direct = with(body);
            assert_eq!(direct.to_padded(), Err(Error::Malformed));
        }
    }

    #[test]
    fn group_channel_limits_match_the_register_format() {
        let entries = |n: usize| {
            (0..n)
                .map(|i| channel((i + 1) as u8, &format!("c{i}")))
                .collect::<Vec<_>>()
        };
        // The wire vector omits the implicit general channel: 14 and 15
        // entries make 15 and 16 working channels; 16 entries would make 17.
        assert!(check_group_channels(1, &entries(14)).is_ok());
        assert!(check_group_channels(1, &entries(15)).is_ok());
        assert!(check_group_channels(1, &entries(16)).is_err());

        let valid = |name: &str| check_group_channels(1, &[channel(1, name)]).is_ok();
        assert!(!valid(""));
        assert!(valid("a"));
        assert!(valid(&"a".repeat(24)));
        assert!(!valid(&"a".repeat(25)));
        let bytes64 = format!("{}éé", "界".repeat(20));
        assert_eq!(bytes64.len(), 64);
        assert!(valid(&bytes64));
        let bytes65 = format!("{bytes64}a");
        assert_eq!(bytes65.len(), 65);
        assert!(!valid(&bytes65));

        let full: Vec<_> = (0..15)
            .map(|i| {
                let id = (i + 1) as u8;
                let name = format!("{}é{:02}", "界".repeat(20), i);
                assert_eq!(name.len(), 64);
                channel(id, &name)
            })
            .collect();
        let inner = with(channels_body(u64::MAX, full.clone()));
        assert_eq!(inner.to_padded().unwrap().len(), 4096);
        let group = group_with(channels_body(u64::MAX, full));
        assert_eq!(group.to_padded().unwrap().len(), 4096);
        assert_eq!(
            with(channels_body(1, vec![])).to_padded().unwrap().len(),
            512
        );
    }

    #[test]
    fn the_largest_channel_posts_fit_the_group_bucket() {
        let mut text = text_post(u64::MAX);
        if let Body::Message {
            sent_at,
            reply_to,
            text,
            ..
        } = &mut text
        {
            *sent_at = u64::MAX;
            *reply_to = Some(Ref {
                id: u64::MAX,
                theirs: true,
            });
            *text = "x".repeat(MAX_TEXT_BYTES);
        }
        let file = file_chunk(&"n".repeat(MAX_FILE_NAME_BYTES), 0, vec![1; FILE_CHUNK]);
        for post in [text, file] {
            let group = group_with(in_channel_body(post));
            assert_eq!(group.to_padded().unwrap().len(), SMALL_BUCKET);
        }
    }

    #[test]
    fn malformed_group_channels_are_rejected() {
        let bad = |body: Body| {
            let inner = with(body.clone());
            assert!(inner.to_padded().is_err());
            assert_eq!(
                Inner::from_padded(&pad(postcard::to_allocvec(&inner).unwrap())),
                Err(Error::Malformed)
            );
            let group = group_with(body);
            assert!(group.to_padded().is_err());
            assert_eq!(
                GroupInner::from_padded(&pad(postcard::to_allocvec(&group).unwrap())),
                Err(Error::Malformed)
            );
        };
        bad(channels_body(0, vec![]));
        bad(channels_body(1, vec![channel(0, "dev")]));
        bad(channels_body(1, vec![channel(1, "dev"), channel(1, "ops")]));
        for name in [
            "general",
            "GENERAL",
            "all",
            "Here",
            "_x",
            "-x",
            "a b",
            "a#",
            "b!",
            "x\n",
            "\u{202E}x",
            &"a".repeat(25),
            &format!("{}ééx", "界".repeat(20)),
        ] {
            bad(channels_body(1, vec![channel(1, name)]));
        }
        bad(channels_body(1, vec![channel(1, "Dev"), channel(2, "dev")]));
        bad(channels_body(
            1,
            (0..16)
                .map(|i| channel((i + 1) as u8, &format!("c{i}")))
                .collect(),
        ));

        let refused = |body: Body| {
            let group = group_with(body);
            assert!(group.to_padded().is_err());
            assert_eq!(
                GroupInner::from_padded(&pad(postcard::to_allocvec(&group).unwrap())),
                Err(Error::Malformed)
            );
        };
        refused(raw_in_channel(GENERAL_CHANNEL, &text_post(1)));
        for post in [
            file_chunk("a.txt", 1, vec![1; FILE_CHUNK]),
            Body::Edit {
                id: 1,
                text: "x".into(),
            },
            Body::React {
                target: Ref {
                    id: 1,
                    theirs: true,
                },
                reaction: Some(1),
            },
            in_channel_body(text_post(1)),
            channels_body(1, vec![channel(1, "dev")]),
        ] {
            refused(raw_in_channel([9; 16], &post));
        }
        let Body::InChannel { body: good, .. } = in_channel_body(text_post(1)) else {
            unreachable!()
        };
        let mut trailed = good.clone();
        trailed.push(0);
        let mut noncanonical = good.clone();
        // `id` 1 as an overlong varint.
        assert_eq!(noncanonical[1], 1);
        noncanonical[1] = 0x81;
        noncanonical.insert(2, 0);
        for body in [
            trailed,
            noncanonical,
            good[..good.len() - 1].to_vec(),
            vec![],
        ] {
            refused(Body::InChannel {
                channel: [9; 16],
                body,
            });
        }
    }

    #[test]
    fn an_old_decoder_skips_a_channel_post() {
        // A kind number past the old decoder's last known one reads as Unknown.
        let group = group_with(in_channel_body(text_post(1)));
        let raw = postcard::to_allocvec(&group).unwrap();
        assert_eq!(raw[48], 58);
        let mut newer = raw.clone();
        newer[48] = u8::try_from(KNOWN_KINDS).unwrap();
        let skipped = GroupInner::from_padded(&pad(newer)).unwrap();
        assert_eq!(skipped.body, Body::Unknown);
    }

    #[test]
    fn channel_bodies_are_refused_in_copies_notes_and_direct_tags() {
        for body in [
            channels_body(1, vec![channel(1, "dev")]),
            in_channel_body(text_post(1)),
        ] {
            let copy = with(Body::Copy {
                contact: [2; 32],
                body: Box::new(body.clone()),
            });
            assert_eq!(
                Inner::from_padded(&pad(postcard::to_allocvec(&copy).unwrap())),
                Err(Error::Malformed)
            );
            let note = with(Body::Note {
                body: Box::new(body),
            });
            assert_eq!(
                Inner::from_padded(&pad(postcard::to_allocvec(&note).unwrap())),
                Err(Error::Malformed)
            );
        }
        let direct = with(in_channel_body(text_post(1)));
        assert_eq!(direct.to_padded(), Err(Error::Malformed));
        assert_eq!(
            Inner::from_padded(&pad(postcard::to_allocvec(&direct).unwrap())),
            Err(Error::Malformed)
        );
    }

    #[test]
    fn malformed_channel_bytes_are_rejected_by_the_wire_decoder() {
        let good = with(channels_body(1, vec![channel(1, "dev")]));
        let raw = postcard::to_allocvec(&good).unwrap();
        let mut trailed = raw.clone();
        trailed.push(0);
        assert_eq!(Inner::from_padded(&pad(trailed)), Err(Error::Malformed));
        assert_eq!(
            Inner::from_padded(&pad(raw[..raw.len() - 1].to_vec())),
            Err(Error::Malformed)
        );

        // A non-canonical overlong varint in the register's `seq`.
        let mut noncanonical = raw.clone();
        let at = 32 + 32 + 1 + 1 + 16;
        assert_eq!(noncanonical[at], 1);
        noncanonical[at] = 0x81;
        noncanonical.insert(at + 1, 0);
        assert_eq!(
            Inner::from_padded(&pad(noncanonical)),
            Err(Error::Malformed)
        );

        // A planted vector length is never trusted.
        let mut false_len = raw;
        let at = 32 + 32 + 1 + 1 + 16 + 1 + 32;
        assert_eq!(false_len[at], 1);
        false_len[at] = 16;
        assert_eq!(Inner::from_padded(&pad(false_len)), Err(Error::Malformed));
    }

    fn group_pack(seq: u64, pack: Option<Vec<u8>>) -> Body {
        Body::GroupPack {
            group: [2; 16],
            seq,
            device: [3; 32],
            pack,
        }
    }

    #[test]
    fn group_packs_round_trip_in_groups_and_one_to_one() {
        for body in [
            group_pack(1, Some(b"termchat-emoji-pack 1\n".to_vec())),
            group_pack(u64::MAX, None),
            group_pack(2, Some(vec![b'x'; MAX_GROUP_PACK_BYTES])),
        ] {
            let inner = with(body.clone());
            assert_eq!(Inner::from_padded(&inner.to_padded().unwrap()), Ok(inner));
            let group = GroupInner {
                sender: [1; 32],
                group: [2; 16],
                body: body.clone(),
            };
            assert_eq!(
                GroupInner::from_padded(&group.to_padded().unwrap()),
                Ok(group)
            );
            let copy = with(Body::Copy {
                contact: [2; 32],
                body: Box::new(body.clone()),
            });
            assert_eq!(
                Inner::from_padded(&pad(postcard::to_allocvec(&copy).unwrap())),
                Err(Error::Malformed)
            );
            let note = with(Body::Note {
                body: Box::new(body),
            });
            assert_eq!(
                Inner::from_padded(&pad(postcard::to_allocvec(&note).unwrap())),
                Err(Error::Malformed)
            );
        }
    }

    #[test]
    fn a_full_group_pack_fits_one_message_and_one_more_byte_does_not() {
        // The worst header: `seq` takes ten bytes.
        let full = group_pack(u64::MAX, Some(vec![b'x'; MAX_GROUP_PACK_BYTES]));
        let group = GroupInner {
            sender: [1; 32],
            group: [2; 16],
            body: full.clone(),
        };
        assert_eq!(group.to_padded().unwrap().len(), SMALL_BUCKET);
        assert_eq!(with(full).to_padded().unwrap().len(), SMALL_BUCKET);
        let over = group_pack(u64::MAX, Some(vec![b'x'; MAX_GROUP_PACK_BYTES + 1]));
        let group = GroupInner {
            sender: [1; 32],
            group: [2; 16],
            body: over.clone(),
        };
        assert_eq!(group.to_padded(), Err(Error::TooLarge));
        assert_eq!(with(over.clone()).to_padded(), Err(Error::TooLarge));
        // The wire decoder refuses it too, whatever the sender did.
        let raw = postcard::to_allocvec(&with(over)).unwrap();
        assert!(matches!(
            Inner::from_padded(&pad(raw)),
            Err(Error::TooLarge | Error::Malformed)
        ));
    }

    #[test]
    fn malformed_group_packs_are_rejected_by_the_wire_decoder() {
        let empty = with(group_pack(1, Some(Vec::new())));
        assert_eq!(empty.to_padded(), Err(Error::Malformed));
        let raw = postcard::to_allocvec(&empty).unwrap();
        assert_eq!(Inner::from_padded(&pad(raw)), Err(Error::Malformed));
        let good = with(group_pack(1, Some(b"abc".to_vec())));
        let raw = postcard::to_allocvec(&good).unwrap();
        let mut trailed = raw.clone();
        trailed.extend(b"x");
        assert_eq!(Inner::from_padded(&pad(trailed)), Err(Error::Malformed));
        assert!(matches!(
            Inner::from_padded(&pad(raw[..raw.len() - 1].to_vec())),
            Err(Error::Malformed)
        ));
    }

    #[test]
    fn a_group_profile_fits_the_small_direct_bucket() {
        let full = with(Body::GroupProfile {
            group: [2; 16],
            seq: u64::MAX,
            device: [3; 32],
            nickname: Some("é".repeat(MAX_NICKNAME_BYTES / 2)),
            icon: Some(14),
        });
        assert_eq!(full.to_padded().unwrap().len(), 512);
    }

    #[test]
    fn malformed_group_profiles_are_rejected_by_the_wire_decoder() {
        let profile = |nickname: Option<String>, icon| Body::GroupProfile {
            group: [2; 16],
            seq: 1,
            device: [3; 32],
            nickname,
            icon,
        };
        for body in [
            profile(Some(" ".into()), None),
            profile(Some(String::new()), None),
            profile(Some("a".repeat(MAX_NICKNAME_BYTES + 1)), None),
            profile(Some("bad\n".into()), None),
            profile(Some("bad\t".into()), None),
            profile(None, Some(GROUP_ICON_COUNT)),
            profile(None, Some(u8::MAX)),
        ] {
            let inner = with(body.clone());
            let raw = postcard::to_allocvec(&inner).unwrap();
            assert!(matches!(
                Inner::from_padded(&pad(raw)),
                Err(Error::Malformed | Error::TooLarge)
            ));
            let group = GroupInner {
                sender: [1; 32],
                group: [2; 16],
                body,
            };
            assert!(matches!(
                GroupInner::from_padded(&pad(postcard::to_allocvec(&group).unwrap())),
                Err(Error::Malformed | Error::TooLarge)
            ));
        }
        // Trailing bytes and a cut input stay malformed.
        let good = with(profile(Some("Al".into()), Some(3)));
        let raw = postcard::to_allocvec(&good).unwrap();
        let mut trailed = raw.clone();
        trailed.extend(b"x");
        assert_eq!(Inner::from_padded(&pad(trailed)), Err(Error::Malformed));
        assert!(matches!(
            Inner::from_padded(&pad(raw[..raw.len() - 1].to_vec())),
            Err(Error::Malformed)
        ));
        // A non-canonical overlong varint in `seq` is not accepted.
        let mut noncanonical =
            postcard::to_allocvec(&with(profile(Some("Al".into()), Some(3)))).unwrap();
        // `seq` follows the kind varint and the group id: kind(1) + group(16).
        let at = 32 + 32 + 1 + 1 + 16;
        assert_eq!(noncanonical[at], 1);
        noncanonical[at] = 0x81;
        noncanonical.insert(at + 1, 0);
        assert_eq!(
            Inner::from_padded(&pad(noncanonical)),
            Err(Error::Malformed)
        );
    }

    #[test]
    fn group_frames_never_take_the_large_bucket() {
        let group = |len: usize| GroupInner {
            sender: [1; 32],
            group: [2; 16],
            body: Body::Message {
                id: 1,
                sent_at: 0,
                expires_in: None,
                reply_to: None,
                text: "a".repeat(len),
            },
        };
        let biggest = group(MAX_TEXT_BYTES).to_padded().unwrap();
        assert_eq!(biggest.len(), SMALL_BUCKET);
        assert_eq!(
            GroupInner::from_padded(&biggest).unwrap(),
            group(MAX_TEXT_BYTES)
        );
        // A valid small frame, padded out to the large bucket.
        let mut large = pad(postcard::to_allocvec(&group(10)).unwrap());
        large.resize(LARGE_BUCKET, 0);
        assert!(GroupInner::from_padded(&large).is_err());
    }

    #[test]
    fn adr_043_parts_alone_take_the_large_bucket() {
        let part = |len: usize| {
            with(Body::FilePart {
                id: 1,
                index: 2,
                data: vec![7; len],
            })
        };
        let full = part(LARGE_CHUNK).to_padded().unwrap();
        assert_eq!(full.len(), LARGE_BUCKET);
        assert_eq!(Inner::from_padded(&full).unwrap(), part(LARGE_CHUNK));
        assert_eq!(part(10).to_padded().unwrap().len(), 512);
        // Anything else in the large bucket, or too big for the small ones.
        let big_text = pad(postcard::to_allocvec(&text(MAX_TEXT_BYTES)).unwrap());
        assert_eq!(big_text.len(), 16384);
        let mut raw = postcard::to_allocvec(&text(20_000)).unwrap();
        raw = pad(raw);
        assert_eq!(raw.len(), LARGE_BUCKET);
        assert!(Inner::from_padded(&raw).is_err());
        let mut unknown = postcard::to_allocvec(&(&[1u8; 32], &[2u8; 32], 7u64)).unwrap();
        unknown.extend(postcard::to_allocvec(&KNOWN_KINDS).unwrap());
        unknown.extend([0; 20_000]);
        assert!(Inner::from_padded(&pad(unknown)).is_err());
        let offer = with(Body::FileOffer {
            id: 1,
            name: "a".repeat(MAX_TEXT_BYTES),
            size: 5,
            expires_in: None,
        });
        assert!(offer.to_padded().is_err());
    }

    #[test]
    fn adr_043_bounds() {
        let offer = |name: &str, size: u32| {
            with(Body::FileOffer {
                id: 1,
                name: name.into(),
                size,
                expires_in: Some(60),
            })
        };
        let ok = offer("scan.pdf", MAX_LARGE_FILE_BYTES);
        assert_eq!(Inner::from_padded(&ok.to_padded().unwrap()).unwrap(), ok);
        for bad in [
            offer("scan.pdf", 0),
            offer("scan.pdf", MAX_LARGE_FILE_BYTES + 1),
            offer("../x", 5),
            offer("a\u{202E}b", 5),
            with(Body::FilePart {
                id: 1,
                index: 0,
                data: vec![],
            }),
            with(Body::FilePart {
                id: 1,
                index: 0,
                data: vec![1; LARGE_CHUNK + 1],
            }),
            with(Body::FilePart {
                id: 1,
                index: large_chunks(MAX_LARGE_FILE_BYTES) as u16,
                data: vec![1],
            }),
            with(Body::FileAck {
                id: 1,
                next: large_chunks(MAX_LARGE_FILE_BYTES) as u16 + 1,
            }),
        ] {
            assert!(bad.to_padded().is_err());
            let raw = pad(postcard::to_allocvec(&bad).unwrap());
            assert!(Inner::from_padded(&raw).is_err());
        }
        assert_eq!(large_chunks(MAX_LARGE_FILE_BYTES), 410);
        assert_eq!(large_chunk_len(LARGE_CHUNK as u32 + 1, 1), Some(1));
        assert_eq!(large_chunk_len(LARGE_CHUNK as u32, 1), None);
    }

    #[test]
    fn adr_046_notes_carry_four_kinds_one_level_deep() {
        let msg = Body::Message {
            id: 1,
            sent_at: 2,
            expires_in: None,
            reply_to: None,
            text: "buy milk".into(),
        };
        for inner in [
            msg.clone(),
            Body::Edit {
                id: 1,
                text: "x".into(),
            },
            Body::Delete { id: 1 },
        ] {
            let note = with(Body::Note {
                body: Box::new(inner),
            });
            assert_eq!(
                Inner::from_padded(&note.to_padded().unwrap()).unwrap(),
                note
            );
        }
        let long = Body::Message {
            id: 1,
            sent_at: 2,
            expires_in: None,
            reply_to: None,
            text: "a".repeat(MAX_TEXT_BYTES + 1),
        };
        for bad in [
            Body::Note {
                body: Box::new(Body::Note {
                    body: Box::new(msg.clone()),
                }),
            },
            Body::Note {
                body: Box::new(Body::Goodbye),
            },
            Body::Note {
                body: Box::new(long),
            },
        ] {
            assert!(with(bad.clone()).to_padded().is_err());
            let raw = pad(postcard::to_allocvec(&with(bad)).unwrap());
            assert!(Inner::from_padded(&raw).is_err());
        }
        let group = GroupInner {
            sender: [1; 32],
            group: [3; 16],
            body: Body::Note {
                body: Box::new(msg.clone()),
            },
        };
        assert!(group.to_padded().is_err());
        let copy = Body::Copy {
            contact: [4; 32],
            body: Box::new(Body::Note {
                body: Box::new(msg),
            }),
        };
        assert!(with(copy).to_padded().is_err());
    }

    /// ADR-046 amendment 4 (review 2026-11-29, finding 1): `Note` and `Copy`
    /// nested as deep as each bucket holds are refused, on a small stack,
    /// before the decode recurses; one level still decodes.
    #[test]
    fn nesting_is_refused_while_decoding_in_every_bucket() {
        let leaf = Body::Delete { id: 1 };
        let tail = postcard::to_allocvec(&leaf).unwrap();
        // The bytes of a value that ends in `leaf`, without the leaf.
        let head = |all: Vec<u8>| all[..all.len() - tail.len()].to_vec();
        let note = head(
            postcard::to_allocvec(&Body::Note {
                body: Box::new(leaf.clone()),
            })
            .unwrap(),
        );
        let copy = head(
            postcard::to_allocvec(&Body::Copy {
                contact: [4; 32],
                body: Box::new(leaf.clone()),
            })
            .unwrap(),
        );
        let inner_head = head(postcard::to_allocvec(&with(leaf.clone())).unwrap());
        let group_head = head(
            postcard::to_allocvec(&GroupInner {
                sender: [1; 32],
                group: [3; 16],
                body: leaf.clone(),
            })
            .unwrap(),
        );

        // Fill the bucket with levels of the given pattern, then the leaf.
        let nested = |head: &[u8], levels: &[&[u8]], bucket: usize| {
            let mut raw = head.to_vec();
            for level in levels.iter().cycle() {
                if raw.len() + level.len() + tail.len() >= bucket {
                    break;
                }
                raw.extend_from_slice(level);
            }
            raw.extend_from_slice(&tail);
            raw.push(0x80);
            raw.resize(bucket, 0);
            raw
        };
        let mut cases = Vec::new();
        for bucket in BUCKETS {
            for levels in [
                vec![note.as_slice()],
                vec![copy.as_slice()],
                vec![copy.as_slice(), note.as_slice()],
            ] {
                cases.push((true, nested(&inner_head, &levels, bucket)));
                cases.push((false, nested(&group_head, &levels, bucket)));
            }
        }
        std::thread::Builder::new()
            .stack_size(256 << 10)
            .spawn(move || {
                for (direct, raw) in cases {
                    if direct {
                        assert_eq!(Inner::from_padded(&raw), Err(Error::Malformed));
                    } else {
                        assert_eq!(GroupInner::from_padded(&raw), Err(Error::Malformed));
                    }
                }
                // One level still decodes, and the flag does not stick.
                for _ in 0..2 {
                    let ok = with(Body::Note {
                        body: Box::new(leaf.clone()),
                    });
                    assert_eq!(Inner::from_padded(&ok.to_padded().unwrap()), Ok(ok));
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn adr_045_introductions_are_checked_and_direct() {
        let invite = Invite {
            version: INVITE_VERSION,
            relay_url: "wss://relay.example/".into(),
            onion_url: None,
            identity: Identity {
                ed25519: [1; 32],
                curve25519: [2; 32],
                signature: [3; 64],
            },
            queue: [4; 16],
            code: [5; 16],
        };
        let ok = [
            Body::IntroAsk {
                intro: 9,
                nickname: "bob".into(),
                key: [7; 32],
            },
            Body::IntroGrant {
                intro: 9,
                invite: invite.clone(),
            },
            Body::IntroDecline { intro: 9 },
            Body::IntroOffer {
                intro: 9,
                nickname: "carol".into(),
                invite: invite.clone(),
            },
        ];
        for body in ok.clone() {
            let inner = with(body.clone());
            assert_eq!(
                Inner::from_padded(&inner.to_padded().unwrap()).unwrap(),
                inner
            );
            let group = GroupInner {
                sender: [1; 32],
                group: [3; 16],
                body: body.clone(),
            };
            assert!(group.to_padded().is_err());
            let copy = Body::Copy {
                contact: [4; 32],
                body: Box::new(body),
            };
            assert!(with(copy).to_padded().is_err());
        }
        let mut http = invite.clone();
        http.relay_url = format!("wss://{}/", "a".repeat(MAX_RELAY_URL));
        let mut old = invite.clone();
        old.version = INVITE_VERSION - 1;
        for bad in [
            Body::IntroAsk {
                intro: 1,
                nickname: "".into(),
                key: [7; 32],
            },
            Body::IntroAsk {
                intro: 1,
                nickname: "a\nb".into(),
                key: [7; 32],
            },
            Body::IntroGrant {
                intro: 1,
                invite: http,
            },
            Body::IntroOffer {
                intro: 1,
                nickname: "carol".into(),
                invite: old,
            },
        ] {
            assert!(with(bad.clone()).to_padded().is_err());
            let raw = pad(postcard::to_allocvec(&with(bad)).unwrap());
            assert!(Inner::from_padded(&raw).is_err());
        }
    }

    #[test]
    fn adr_043_never_in_groups_or_copies() {
        for body in [
            Body::FileOffer {
                id: 1,
                name: "a".into(),
                size: 5,
                expires_in: None,
            },
            Body::FileWant { id: 1 },
            Body::FileAck { id: 1, next: 1 },
            Body::FileStop { id: 1 },
            Body::FilePart {
                id: 1,
                index: 0,
                data: vec![1],
            },
        ] {
            let group = GroupInner {
                sender: [1; 32],
                group: [3; 16],
                body: body.clone(),
            };
            assert!(group.to_padded().is_err());
            let copy = Body::Copy {
                contact: [4; 32],
                body: Box::new(body),
            };
            assert!(with(copy).to_padded().is_err());
        }
    }

    #[test]
    fn receipts_are_direct_and_bounded() {
        let receipt = |n: usize, m: usize| Body::Receipt {
            messages: vec![7; n],
            files: vec![9; m],
            read: true,
        };
        let ok = with(receipt(MAX_RECEIPT_IDS, MAX_RECEIPT_IDS));
        assert_eq!(Inner::from_padded(&ok.to_padded().unwrap()).unwrap(), ok);
        for body in [
            receipt(MAX_RECEIPT_IDS + 1, 0),
            receipt(0, MAX_RECEIPT_IDS + 1),
        ] {
            assert!(matches!(
                with(body.clone()).to_padded(),
                Err(Error::TooLarge)
            ));
            let raw = pad(postcard::to_allocvec(&with(body)).unwrap());
            assert!(Inner::from_padded(&raw).is_err());
        }
        let group = GroupInner {
            sender: [1; 32],
            group: [2; 16],
            body: receipt(1, 0),
        };
        let copy = with(Body::Copy {
            contact: [5; 32],
            body: Box::new(receipt(1, 0)),
        });
        assert!(group.to_padded().is_err());
        assert!(copy.to_padded().is_err());
        assert!(GroupInner::from_padded(&pad(postcard::to_allocvec(&group).unwrap())).is_err());
    }

    #[test]
    fn heartbeats_are_only_direct() {
        let pulse = Body::Heartbeat { sent_at: 1 };
        let direct = with(pulse.clone());
        assert_eq!(
            Inner::from_padded(&direct.to_padded().unwrap()).unwrap(),
            direct
        );
        let group = GroupInner {
            sender: [1; 32],
            group: [2; 16],
            body: pulse.clone(),
        };
        let copy = with(Body::Copy {
            contact: [5; 32],
            body: Box::new(pulse),
        });
        assert!(group.to_padded().is_err());
        assert!(copy.to_padded().is_err());
        assert!(GroupInner::from_padded(&pad(postcard::to_allocvec(&group).unwrap())).is_err());
        assert!(Inner::from_padded(&pad(postcard::to_allocvec(&copy).unwrap())).is_err());
    }

    #[test]
    fn a_newer_kind_is_unknown_with_its_seq() {
        let mut raw = postcard::to_allocvec(&(&[1u8; 32], &[2u8; 32], 7u64)).unwrap();
        raw.extend(postcard::to_allocvec(&KNOWN_KINDS).unwrap());
        raw.extend(b"whatever a newer version puts here");
        assert_eq!(
            Inner::from_padded(&pad(raw.clone())).unwrap(),
            with(Body::Unknown)
        );
        // A kind number past one byte as well.
        raw.truncate(73);
        raw.extend(postcard::to_allocvec(&100_000u32).unwrap());
        assert_eq!(Inner::from_padded(&pad(raw)).unwrap(), with(Body::Unknown));
    }

    #[test]
    fn a_broken_known_kind_stays_malformed() {
        let mut raw = postcard::to_allocvec(&with(Body::Delete { id: 1 })).unwrap();
        raw.extend(b"trailing");
        assert!(matches!(
            Inner::from_padded(&pad(raw)),
            Err(Error::Malformed)
        ));
        // A head cut short is no unknown kind either.
        assert!(matches!(
            Inner::from_padded(&pad(vec![1; 40])),
            Err(Error::Malformed)
        ));
    }

    /// ADR-030 amendment 1: a group skips a newer kind as a chat does, and
    /// the head of a broken body still names its sender.
    #[test]
    fn a_group_skips_a_newer_kind_and_heads_are_read() {
        let mut raw = postcard::to_allocvec(&(&[1u8; 32], &[9u8; 16])).unwrap();
        raw.extend(postcard::to_allocvec(&KNOWN_KINDS).unwrap());
        raw.extend(b"newer");
        let unknown = GroupInner::from_padded(&pad(raw)).unwrap();
        assert_eq!(
            unknown,
            GroupInner {
                sender: [1; 32],
                group: [9; 16],
                body: Body::Unknown
            }
        );
        let mut broken = postcard::to_allocvec(&GroupInner {
            sender: [1; 32],
            group: [9; 16],
            body: Body::Delete { id: 1 },
        })
        .unwrap();
        broken.extend(b"trailing");
        let broken = pad(broken);
        assert!(GroupInner::from_padded(&broken).is_err());
        assert_eq!(GroupInner::head(&broken), Some(([1; 32], [9; 16])));
        assert_eq!(GroupInner::head(&pad(vec![1; 20])), None);
        let mut chat = postcard::to_allocvec(&with(Body::Delete { id: 1 })).unwrap();
        chat.extend(b"trailing");
        assert_eq!(Inner::head(&pad(chat)), Some(([1; 32], [2; 32], 7)));
        assert_eq!(Inner::head(&pad(vec![1; 40])), None);
    }

    #[test]
    fn unknown_never_goes_on_the_wire() {
        assert!(with(Body::Unknown).to_padded().is_err());
    }

    #[test]
    fn padding_roundtrip_hits_every_bucket() {
        for (len, bucket) in [(0, 512), (1000, 4096), (MAX_TEXT_BYTES, 16384)] {
            let padded = text(len).to_padded().unwrap();
            assert_eq!(padded.len(), bucket);
            assert_eq!(Inner::from_padded(&padded).unwrap(), text(len));
        }
    }

    #[test]
    fn contact_request_roundtrip() {
        let identity = Identity {
            ed25519: [1; 32],
            curve25519: [2; 32],
            signature: [3; 64],
        };
        let mut signature = [0; 64];
        signature[63] = 9;
        let inner = Inner {
            body: Body::ContactRequest {
                identity: Identity {
                    signature,
                    ..identity
                },
                nickname: "Ёжик 🦔".into(),
                note: "hi".into(),
            },
            ..text(0)
        };
        assert_eq!(
            Inner::from_padded(&inner.to_padded().unwrap()).unwrap(),
            inner
        );
        for (bad, err) in [
            ("evil\u{1b}[2J", Error::Malformed),
            ("  ", Error::Malformed),
            (&*"я".repeat(33), Error::TooLarge),
        ] {
            let inner = Inner {
                body: Body::ContactAccept {
                    nickname: bad.into(),
                },
                ..text(0)
            };
            assert_eq!(inner.to_padded(), Err(err));
        }
        let long_note = Inner {
            body: Body::ContactRequest {
                identity: Identity {
                    signature,
                    ..identity
                },
                nickname: "x".into(),
                note: "n".repeat(MAX_NOTE_BYTES + 1),
            },
            ..text(0)
        };
        assert_eq!(long_note.to_padded(), Err(Error::TooLarge));
        let mut v2 = Inner {
            body: Body::ContactRequestV2 {
                identity: identity.clone(),
                nickname: "x".into(),
                note: "hi".into(),
                code: [5; 16],
            },
            ..text(0)
        };
        assert_eq!(Inner::from_padded(&v2.to_padded().unwrap()).unwrap(), v2);
        if let Body::ContactRequestV2 { note, .. } = &mut v2.body {
            *note = "n".repeat(MAX_NOTE_BYTES + 1);
        }
        assert_eq!(v2.to_padded(), Err(Error::TooLarge));
        let bye = Inner {
            body: Body::Goodbye,
            ..text(0)
        };
        let padded = bye.to_padded().unwrap();
        assert_eq!(padded.len(), 512);
        assert_eq!(Inner::from_padded(&padded).unwrap(), bye);
        let key = SignedKey {
            key: [4; 32],
            signature,
        };
        let bytes = postcard::to_allocvec(&key).unwrap();
        assert_eq!(bytes.len(), 96);
        assert_eq!(postcard::from_bytes::<SignedKey>(&bytes).unwrap(), key);
    }

    fn chunk(name: &str, size: u32, index: u16, len: usize) -> Inner {
        Inner {
            seq: u64::MAX,
            body: Body::File {
                id: u32::MAX,
                name: name.into(),
                size,
                index,
                expires_in: Some(u32::MAX),
                data: vec![7; len],
            },
            ..text(0)
        }
    }

    #[test]
    fn file_chunks_roundtrip_and_check_limits() {
        // The largest header still fits the largest bucket.
        let full = chunk(
            &"n".repeat(MAX_FILE_NAME_BYTES),
            MAX_FILE_BYTES,
            0,
            FILE_CHUNK,
        );
        let padded = full.to_padded().unwrap();
        assert_eq!(padded.len(), 16384);
        assert_eq!(Inner::from_padded(&padded).unwrap(), full);
        let last = file_chunks(MAX_FILE_BYTES) - 1;
        assert_eq!(file_chunks(MAX_FILE_BYTES), 66);
        let tail = chunk(
            "a.pdf",
            MAX_FILE_BYTES,
            last as u16,
            (1 << 20) - last * FILE_CHUNK,
        );
        assert_eq!(
            Inner::from_padded(&tail.to_padded().unwrap()).unwrap(),
            tail
        );
        assert_eq!(file_chunks(1), 1);
        assert_eq!(chunk_len(FILE_CHUNK as u32, 1), None);

        for (bad, err) in [
            (chunk("a", 0, 0, 0), Error::TooLarge),
            (
                chunk("a", MAX_FILE_BYTES + 1, 0, FILE_CHUNK),
                Error::TooLarge,
            ),
            (chunk("a", 10, 1, 0), Error::Malformed),
            (chunk("a", 10, 0, 9), Error::Malformed),
            (chunk("a", 10, 0, 11), Error::Malformed),
            (chunk("a", 20_000, 0, 4000), Error::Malformed),
            (chunk("a", 20_000, 1, FILE_CHUNK), Error::Malformed),
            (
                chunk(&"n".repeat(MAX_FILE_NAME_BYTES + 1), 1, 0, 1),
                Error::TooLarge,
            ),
        ] {
            assert_eq!(bad.to_padded(), Err(err));
        }
        for name in [
            "",
            " ",
            ".",
            "..",
            "../x",
            "a/b",
            "a\\b",
            "a\0b",
            "evil\u{1b}[2J",
            "x\u{202E}fdp.exe",
        ] {
            assert_eq!(
                chunk(name, 1, 0, 1).to_padded(),
                Err(Error::Malformed),
                "{name:?}"
            );
        }
        assert!(chunk("отчёт v2.final.pdf", 1, 0, 1).to_padded().is_ok());
    }

    #[test]
    fn file_chunk_rejected_on_the_wire() {
        // Same check on decode: a peer that skips `to_padded` gets nowhere.
        let bad = chunk("../x", 1, 0, 1);
        let mut buf = postcard::to_allocvec(&bad).unwrap();
        buf.push(0x80);
        buf.resize(512, 0);
        assert_eq!(Inner::from_padded(&buf), Err(Error::Malformed));
    }

    #[test]
    fn frames_roundtrip_and_check_limits() {
        let env = Envelope {
            version: VERSION,
            olm_type: 0,
            body: vec![1; 10],
        };
        let send = ClientFrame::Send {
            client_id: 7,
            send_id: [5; 16],
            envelope: env.clone(),
        };
        assert_eq!(ClientFrame::decode(&send.encode()).unwrap(), send);
        let deliver = ServerFrame::Deliver {
            recv_id: [4; 16],
            relay_id: 1,
            envelope: env.clone(),
        };
        assert_eq!(ServerFrame::decode(&deliver.encode()).unwrap(), deliver);
        let create = ClientFrame::CreateQueue;
        assert_eq!(ClientFrame::decode(&create.encode()).unwrap(), create);
        let mut trailing = create.encode();
        trailing.push(0);
        assert_eq!(ClientFrame::decode(&trailing), Err(Error::Malformed));
        let created = ServerFrame::QueueCreated {
            recv_id: [1; 16],
            send_id: [2; 16],
            token: [3; 32],
        };
        assert_eq!(ServerFrame::decode(&created.encode()).unwrap(), created);
        // ADR-027: group frames.
        for f in [
            ClientFrame::CreateGroup,
            ClientFrame::AddReader {
                group_id: [1; 16],
                token: [2; 32],
            },
            ClientFrame::RemoveReader {
                group_id: [1; 16],
                token: [2; 32],
                recv_id: [3; 16],
            },
            ClientFrame::DeleteGroup {
                group_id: [1; 16],
                token: [2; 32],
            },
            ClientFrame::RemoveReaderAt {
                group_id: [1; 16],
                token: [2; 32],
                send_id: [4; 16],
            },
        ] {
            assert_eq!(ClientFrame::decode(&f.encode()).unwrap(), f);
        }
        for f in [
            ServerFrame::GroupCreated {
                group_id: [1; 16],
                send_id: [2; 16],
                token: [3; 32],
            },
            ServerFrame::ReaderAdded {
                group_id: [1; 16],
                recv_id: [2; 16],
                send_id: [3; 16],
                token: [4; 32],
            },
            ServerFrame::ReaderRemoved { recv_id: [2; 16] },
            ServerFrame::GroupDeleted { group_id: [1; 16] },
        ] {
            assert_eq!(ServerFrame::decode(&f.encode()).unwrap(), f);
        }
        let push = ClientFrame::SetPush {
            recv_id: [1; 16],
            token: [3; 32],
            endpoint: Some("https://ntfy.sh/upAbc".into()),
        };
        assert_eq!(ClientFrame::decode(&push.encode()).unwrap(), push);
        let long = ClientFrame::SetPush {
            recv_id: [1; 16],
            token: [3; 32],
            endpoint: Some("x".repeat(MAX_PUSH_URL_BYTES + 1)),
        };
        assert_eq!(ClientFrame::decode(&long.encode()), Err(Error::TooLarge));
        let report = ClientFrame::Report {
            recv_id: [1; 16],
            token: [3; 32],
            text: "x".repeat(MAX_TEXT_BYTES + 1),
        };
        assert_eq!(ClientFrame::decode(&report.encode()), Err(Error::TooLarge));
        // ADR-056: puzzle frames, and a solution count out of bounds.
        let solved = |n| ClientFrame::CreateQueueSolved {
            seed: [1; 32],
            nonce: [2; 16],
            solutions: vec![[3; 16]; n],
        };
        for f in [
            ClientFrame::GetPuzzle,
            solved(1),
            solved(MAX_PUZZLE_SOLUTIONS),
        ] {
            assert_eq!(ClientFrame::decode(&f.encode()).unwrap(), f);
        }
        for n in [0, MAX_PUZZLE_SOLUTIONS + 1] {
            assert_eq!(
                ClientFrame::decode(&solved(n).encode()),
                Err(Error::Malformed)
            );
        }
        let puzzle = ServerFrame::Puzzle {
            seed: [1; 32],
            effort: 8,
        };
        assert_eq!(ServerFrame::decode(&puzzle.encode()).unwrap(), puzzle);
        assert_eq!(
            puzzle_challenge(&[1; 32], &[2; 16], 3).len(),
            17 + 32 + 16 + 1
        );
        assert_eq!(
            ServerFrame::decode(&ServerFrame::PushSet.encode()).unwrap(),
            ServerFrame::PushSet
        );

        let old = ClientFrame::Send {
            client_id: 7,
            send_id: [5; 16],
            envelope: Envelope { version: 9, ..env },
        };
        assert_eq!(
            ClientFrame::decode(&old.encode()),
            Err(Error::UnsupportedVersion)
        );
        let key = SignedKey {
            key: [0; 32],
            signature: [0; 64],
        };
        let many = ClientFrame::PublishKeys {
            recv_id: [1; 16],
            token: [3; 32],
            one_time: vec![key; MAX_KEYS_PER_PUBLISH + 1],
            fallback: None,
        };
        assert_eq!(ClientFrame::decode(&many.encode()), Err(Error::TooLarge));
        assert_eq!(
            ClientFrame::decode(&vec![0; MAX_FRAME_BYTES + 1]),
            Err(Error::TooLarge)
        );
    }

    #[test]
    fn version_1_client_reads_the_refusal() {
        // A version 1 client opens with `Hello { version: 1 }` and can decode
        // only its own `ServerFrame`: `Error` must keep variant 7 and
        // `UnsupportedVersion` variant 0, or it sees garbage instead of
        // "please update".
        assert_eq!(
            ClientFrame::Hello { version: 1 }.encode(),
            [0, 1],
            "Hello is variant 0"
        );
        let refusal = ServerFrame::Error {
            client_id: None,
            code: ErrorCode::UnsupportedVersion,
        };
        assert_eq!(refusal.encode(), [7, 0, 0]);
    }

    fn devices(n: u8) -> DeviceList {
        DeviceList {
            identity: [1; 32],
            no: 1,
            devices: (1..=n)
                .map(|i| Device {
                    ed25519: [i; 32],
                    curve25519: [i; 32],
                    proof: [0; 64],
                })
                .collect(),
            signature: [0; 64],
        }
    }

    fn queue(device: u8) -> DeviceQueue {
        DeviceQueue {
            device: [device; 32],
            relay_url: "wss://relay.example.org/".into(),
            onion_url: None,
            send_id: [device; 16],
        }
    }

    #[test]
    fn adr_028_kinds_roundtrip() {
        let identity = Identity {
            ed25519: [1; 32],
            curve25519: [2; 32],
            signature: [3; 64],
        };
        for body in [
            Body::DeviceLink {
                code: [9; 16],
                identity: identity.clone(),
            },
            Body::DeviceLinked { proof: [4; 64] },
            Body::LinkedContact {
                contact: LinkedContact {
                    identity,
                    nickname: "bob".into(),
                    petname: Some("Bob from work".into()),
                    verified: true,
                    understands: UNDERSTANDS,
                    devices: Some(devices(MAX_DEVICES as u8)),
                    queues: (1..=MAX_DEVICES as u8).map(queue).collect(),
                },
            },
            Body::OwnDevices {
                list: devices(2),
                labels: vec![([1; 32], "phone".into()), ([2; 32], String::new())],
                nickname: "alice".into(),
            },
            Body::Devices {
                list: devices(3),
                queues: vec![queue(1), queue(2), queue(3)],
            },
            Body::OwnQueue {
                contact: [5; 32],
                queue: queue(2),
            },
            Body::SiblingQueue {
                device: [6; 32],
                queue: queue(3),
            },
            Body::GroupDevices {
                group: [7; 16],
                member: [1; 32],
                list: devices(MAX_DEVICES as u8),
                readers: (2..=MAX_DEVICES as u8)
                    .map(|d| ([d; 32], [d; 16]))
                    .collect(),
            },
            Body::OwnGroupJoin { group: [7; 16] },
            Body::Copy {
                contact: [8; 32],
                body: Box::new(Body::OwnGroupJoin { group: [7; 16] }),
            },
        ] {
            let inner = with(body);
            assert_eq!(
                Inner::from_padded(&inner.to_padded().unwrap()).unwrap(),
                inner
            );
        }
    }

    #[test]
    fn adr_028_a_bad_device_list_is_refused() {
        let bad = |list: DeviceList| {
            with(Body::Devices {
                list,
                queues: Vec::new(),
            })
            .to_padded()
            .unwrap_err()
        };
        assert_eq!(bad(devices(0)), Error::Malformed);
        assert_eq!(bad(devices(MAX_DEVICES as u8 + 1)), Error::TooLarge);
        // The first device is the identity itself.
        let mut not_first = devices(2);
        not_first.devices.swap(0, 1);
        assert_eq!(bad(not_first), Error::Malformed);
        let mut twice = devices(2);
        twice.devices[1] = twice.devices[0];
        assert_eq!(bad(twice), Error::Malformed);
    }

    #[test]
    fn adr_028_labels_queues_and_names_keep_their_limits() {
        let own = |labels: Vec<(Ed25519Key, String)>| {
            with(Body::OwnDevices {
                list: devices(1),
                labels,
                nickname: "alice".into(),
            })
            .to_padded()
        };
        assert_eq!(
            own(vec![([1; 32], "a\u{1b}[2J".into())]),
            Err(Error::Malformed)
        );
        assert_eq!(
            own(vec![([1; 32], "a".repeat(MAX_NICKNAME_BYTES + 1))]),
            Err(Error::TooLarge)
        );
        assert_eq!(
            own(vec![([1; 32], String::new()); MAX_DEVICES + 1]),
            Err(Error::TooLarge)
        );
        let too_many = with(Body::Devices {
            list: devices(1),
            queues: (0..=MAX_DEVICES as u8).map(queue).collect(),
        });
        assert_eq!(too_many.to_padded(), Err(Error::TooLarge));
        let many_readers = with(Body::GroupDevices {
            group: [7; 16],
            member: [1; 32],
            list: devices(1),
            readers: vec![([2; 32], [2; 16]); MAX_DEVICES + 1],
        });
        assert_eq!(many_readers.to_padded(), Err(Error::TooLarge));
        let bad_list = with(Body::GroupDevices {
            group: [7; 16],
            member: [1; 32],
            list: devices(0),
            readers: Vec::new(),
        });
        assert_eq!(bad_list.to_padded(), Err(Error::Malformed));
        let long_url = with(Body::Devices {
            list: devices(1),
            queues: vec![DeviceQueue {
                relay_url: "x".repeat(MAX_RELAY_URL + 1),
                ..queue(1)
            }],
        });
        assert_eq!(long_url.to_padded(), Err(Error::TooLarge));
        let contact = |petname: Option<String>| {
            with(Body::LinkedContact {
                contact: LinkedContact {
                    identity: Identity {
                        ed25519: [1; 32],
                        curve25519: [2; 32],
                        signature: [3; 64],
                    },
                    nickname: "bob".into(),
                    petname,
                    verified: false,
                    understands: 2,
                    devices: None,
                    queues: vec![queue(1)],
                },
            })
            .to_padded()
        };
        assert!(contact(None).is_ok());
        assert_eq!(contact(Some("\n".into())), Err(Error::Malformed));
    }

    #[test]
    fn adr_028_a_link_code_and_an_invite_are_never_taken_for_each_other() {
        let invite = Invite {
            version: INVITE_VERSION,
            relay_url: "wss://relay.example.org/".into(),
            onion_url: None,
            identity: Identity {
                ed25519: [1; 32],
                curve25519: [2; 32],
                signature: [3; 64],
            },
            queue: [4; 16],
            code: [9; 16],
        };
        let link = invite.encode_link();
        assert!(link.starts_with("termchat-link:"));
        assert_eq!(Invite::decode_link(&format!(" {link}\n")).unwrap(), invite);
        assert_eq!(Invite::decode(&link), Err(Error::Malformed));
        assert_eq!(Invite::decode_link(&invite.encode()), Err(Error::Malformed));
    }

    #[test]
    fn invite_roundtrip_and_old_versions_refused() {
        let invite = Invite {
            version: INVITE_VERSION,
            relay_url: "wss://relay.example.org/".into(),
            onion_url: Some(
                "ws://abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrstuv.onion/".into(),
            ),
            identity: Identity {
                ed25519: [1; 32],
                curve25519: [2; 32],
                signature: [3; 64],
            },
            queue: [4; 16],
            code: [9; 16],
        };
        let s = invite.encode();
        assert!(s.starts_with("termchat:") && s.len() < 400, "{s}");
        assert_eq!(Invite::decode(&format!("  {s}\n")).unwrap(), invite);
        assert_eq!(Invite::decode("termchat:!!!"), Err(Error::Malformed));
        assert_eq!(Invite::decode(&s[1..]), Err(Error::Malformed));

        let raw = URL_SAFE_NO_PAD.decode(&s[INVITE_PREFIX.len()..]).unwrap();
        let with = |b: &[u8]| format!("{INVITE_PREFIX}{}", URL_SAFE_NO_PAD.encode(b));
        for v in [1, 2, 4] {
            let mut old = raw.clone();
            old[0] = v;
            assert_eq!(
                Invite::decode(&with(&old)),
                Err(Error::UnsupportedVersion),
                "version {v}"
            );
        }
        let mut trailing = raw.clone();
        trailing.push(0);
        assert_eq!(Invite::decode(&with(&trailing)), Err(Error::Malformed));
        let long = Invite {
            relay_url: "x".repeat(MAX_RELAY_URL + 1),
            ..invite
        };
        assert_eq!(Invite::decode(&long.encode()), Err(Error::TooLarge));
    }

    #[test]
    fn queue_offer_roundtrip_and_url_limits() {
        let offer = Inner {
            body: Body::QueueOffer {
                relay_url: "wss://relay.example.org/".into(),
                onion_url: None,
                send_id: [8; 16],
            },
            ..text(0)
        };
        let padded = offer.to_padded().unwrap();
        assert_eq!(padded.len(), 512);
        assert_eq!(Inner::from_padded(&padded).unwrap(), offer);
        for (relay_url, onion_url) in [
            ("x".repeat(MAX_RELAY_URL + 1), None),
            ("x".into(), Some("y".repeat(MAX_RELAY_URL + 1))),
        ] {
            let bad = Inner {
                body: Body::QueueOffer {
                    relay_url,
                    onion_url,
                    send_id: [8; 16],
                },
                ..text(0)
            };
            assert_eq!(bad.to_padded(), Err(Error::TooLarge));
            // The same check on decode, for a peer that skips `to_padded`.
            let mut buf = postcard::to_allocvec(&bad).unwrap();
            buf.push(0x80);
            buf.resize(4096, 0);
            assert_eq!(Inner::from_padded(&buf), Err(Error::TooLarge));
        }
    }

    #[test]
    fn text_over_limit_is_rejected() {
        assert_eq!(text(MAX_TEXT_BYTES + 1).to_padded(), Err(Error::TooLarge));
    }

    #[test]
    fn bad_padding_is_rejected() {
        let mut padded = text(5).to_padded().unwrap();
        assert_eq!(Inner::from_padded(&padded[..511]), Err(Error::Malformed));
        let last = padded.len() - 1;
        padded[last] = 1;
        assert_eq!(Inner::from_padded(&padded), Err(Error::Malformed));
        assert_eq!(Inner::from_padded(&[0; 512]), Err(Error::Malformed));
    }

    #[test]
    fn envelope_checks_version_size_and_trailing_bytes() {
        let env = Envelope {
            version: VERSION,
            olm_type: 1,
            body: vec![9; 100],
        };
        assert_eq!(Envelope::decode(&env.encode()).unwrap(), env);

        let mut bytes = env.encode();
        bytes.push(0);
        assert_eq!(Envelope::decode(&bytes), Err(Error::Malformed));

        // Overlong varint for the version.
        let mut overlong = vec![0x82, 0x00];
        overlong.extend_from_slice(&env.encode()[1..]);
        assert_eq!(Envelope::decode(&overlong), Err(Error::Malformed));

        let old = Envelope {
            version: 0,
            ..env.clone()
        };
        assert_eq!(
            Envelope::decode(&old.encode()),
            Err(Error::UnsupportedVersion)
        );

        let big = Envelope {
            body: vec![0; MAX_BODY_BYTES + 1],
            ..env
        };
        assert_eq!(Envelope::decode(&big.encode()), Err(Error::TooLarge));
    }

    fn admin_keys() -> Body {
        Body::GroupAdminKeys {
            group: [7; 16],
            roster_no: 3,
            grant: AdminGrant {
                queue: [8; 16],
                token: [9; 32],
            },
        }
    }

    fn admin_list(no: u64, admins: &[u8]) -> AdminList {
        AdminList {
            group: [7; 16],
            no,
            signer: [1; 32],
            admins: admins.iter().map(|&a| [a; 32]).collect(),
            resign: None,
            signature: [3; 64],
        }
    }

    fn admins(chain: Vec<AdminList>) -> Result<Vec<u8>, Error> {
        with(Body::GroupAdmins {
            group: [7; 16],
            chain,
        })
        .to_padded()
    }

    #[test]
    fn adr_042_admin_kinds_round_trip() {
        let mut handed_over = admin_list(5, &[2, 3]);
        handed_over.resign = Some(Resign {
            roster_no: 4,
            signature: [4; 64],
        });
        let full: Vec<u8> = (1..=MAX_GROUP_ADMINS as u8).collect();
        let chain: Vec<AdminList> = (1..=MAX_ADMIN_CHAIN as u64)
            .map(|no| admin_list(no, &full))
            .collect();
        for body in [
            Body::GroupAdmins {
                group: [7; 16],
                chain: vec![admin_list(4, &[1, 2]), handed_over],
            },
            Body::GroupAdmins {
                group: [7; 16],
                chain,
            },
            Body::GroupResign {
                group: [7; 16],
                resign: Resign {
                    roster_no: 4,
                    signature: [4; 64],
                },
            },
            admin_keys(),
        ] {
            let inner = with(body);
            assert_eq!(
                Inner::from_padded(&inner.to_padded().unwrap()).unwrap(),
                inner
            );
        }
        let group = GroupInner {
            sender: [1; 32],
            group: [7; 16],
            body: Body::GroupResign {
                group: [7; 16],
                resign: Resign {
                    roster_no: 4,
                    signature: [4; 64],
                },
            },
        };
        assert_eq!(
            GroupInner::from_padded(&group.to_padded().unwrap()).unwrap(),
            group
        );
    }

    #[test]
    fn review_2026_11d_a_roster_names_each_key_once() {
        let member = |k: u8| RosterMember {
            ed25519: [k; 32],
            curve25519: [k; 32],
            nickname: "m".into(),
            reader: [k; 16],
        };
        let roster = |members: Vec<RosterMember>| {
            with(Body::GroupRoster {
                roster: Roster {
                    group: [7; 16],
                    no: 2,
                    admin: [1; 32],
                    name: "g".into(),
                    members,
                    expires_in: None,
                    signature: [0; 64],
                },
            })
            .to_padded()
        };
        assert!(roster(vec![member(1), member(2)]).is_ok());
        let mut twice = member(1);
        twice.reader = [9; 16];
        assert_eq!(
            roster(vec![member(1), member(2), twice]),
            Err(Error::Malformed)
        );
    }

    #[test]
    fn adr_042_a_bad_admin_chain_is_refused() {
        assert_eq!(admins(vec![]), Err(Error::Malformed));
        assert_eq!(admins(vec![admin_list(1, &[])]), Err(Error::Malformed));
        assert_eq!(
            admins(vec![admin_list(1, &[1, 2, 1])]),
            Err(Error::Malformed)
        );
        let five: Vec<u8> = (1..=MAX_GROUP_ADMINS as u8 + 1).collect();
        assert_eq!(admins(vec![admin_list(1, &five)]), Err(Error::TooLarge));
        let long = (1..=MAX_ADMIN_CHAIN as u64 + 1)
            .map(|no| admin_list(no, &[1]))
            .collect();
        assert_eq!(admins(long), Err(Error::TooLarge));
        // Oldest first, each list newer than the one before.
        let back = vec![admin_list(2, &[1]), admin_list(1, &[1])];
        assert_eq!(admins(back), Err(Error::Malformed));
        let same = vec![admin_list(2, &[1]), admin_list(2, &[1, 2])];
        assert_eq!(admins(same), Err(Error::Malformed));
        // Every list is of the group the message names.
        let mut other = admin_list(2, &[1]);
        other.group = [6; 16];
        assert_eq!(
            admins(vec![admin_list(1, &[1]), other]),
            Err(Error::Malformed)
        );
    }

    #[test]
    fn adr_042_the_admin_token_stays_between_two_devices() {
        // Inside the group every member would read it.
        let group = GroupInner {
            sender: [1; 32],
            group: [7; 16],
            body: admin_keys(),
        };
        assert_eq!(group.to_padded(), Err(Error::Malformed));
        let raw = pad(postcard::to_allocvec(&group).unwrap());
        assert_eq!(GroupInner::from_padded(&raw), Err(Error::Malformed));
        // Nor to one's own linked devices.
        let copy = with(Body::Copy {
            contact: [5; 32],
            body: Box::new(admin_keys()),
        });
        assert_eq!(copy.to_padded(), Err(Error::Malformed));
        // And it does not show in logs.
        let shown = format!("{:?}", admin_keys());
        assert!(shown.ends_with("grant: AdminGrant { .. } }"), "{shown}");
    }

    fn moderator_list(moderators: Vec<Ed25519Key>) -> ModeratorList {
        ModeratorList {
            group: [7; 16],
            no: 3,
            signer: [1; 32],
            admin_signature: [2; 64],
            moderators,
            signature: [4; 64],
        }
    }

    #[test]
    fn adr_042_amendment_5_moderator_kinds_round_trip() {
        let list = moderator_list(vec![[5; 32], [6; 32]]);
        let body = Body::GroupModerators {
            group: [7; 16],
            list,
        };
        let inner = with(body.clone());
        assert_eq!(Inner::from_padded(&inner.to_padded().unwrap()), Ok(inner));
        let group = GroupInner {
            sender: [1; 32],
            group: [7; 16],
            body,
        };
        assert_eq!(
            GroupInner::from_padded(&group.to_padded().unwrap()),
            Ok(group)
        );
        for body in [
            Body::ModDelete {
                target: Ref {
                    id: 9,
                    theirs: true,
                },
                author: [5; 32],
                list_no: 3,
            },
            Body::ModMute {
                member: [5; 32],
                list_no: 3,
                at: 10,
                until: Some(10 + MUTE_HOUR),
            },
            Body::ModMute {
                member: [5; 32],
                list_no: 3,
                at: 11,
                until: None,
            },
        ] {
            let group = GroupInner {
                sender: [1; 32],
                group: [7; 16],
                body,
            };
            assert_eq!(
                GroupInner::from_padded(&group.to_padded().unwrap()),
                Ok(group)
            );
        }
    }

    #[test]
    fn adr_042_amendment_5_bad_lists_are_refused() {
        let good = moderator_list(vec![[5; 32]]);
        assert!(good.signed_bytes().len() > 32 + 64);
        let doubled = moderator_list(vec![[5; 32], [5; 32]]);
        assert_eq!(doubled.check(), Err(Error::Malformed));
        let many = moderator_list((0..=MAX_GROUP_MEMBERS as u8).map(|k| [k; 32]).collect());
        assert_eq!(many.check(), Err(Error::TooLarge));
        let mut wrong_group = good.clone();
        wrong_group.group = [6; 16];
        let body = with(Body::GroupModerators {
            group: [7; 16],
            list: wrong_group,
        });
        assert_eq!(body.to_padded(), Err(Error::Malformed));
        let raw = pad(postcard::to_allocvec(&body).unwrap());
        assert_eq!(Inner::from_padded(&raw), Err(Error::Malformed));
    }

    #[test]
    fn adr_042_amendment_5_actions_are_group_only() {
        for body in [
            Body::ModDelete {
                target: Ref {
                    id: 9,
                    theirs: true,
                },
                author: [5; 32],
                list_no: 3,
            },
            Body::ModMute {
                member: [5; 32],
                list_no: 3,
                at: 10,
                until: Some(10 + MUTE_DAY),
            },
        ] {
            let inner = with(body.clone());
            assert_eq!(inner.to_padded(), Err(Error::Malformed));
            let raw = pad(postcard::to_allocvec(&inner).unwrap());
            assert_eq!(Inner::from_padded(&raw), Err(Error::Malformed));
            for wrapper in [
                Body::Copy {
                    contact: [2; 32],
                    body: Box::new(body.clone()),
                },
                Body::Note {
                    body: Box::new(body.clone()),
                },
            ] {
                assert_eq!(with(wrapper).to_padded(), Err(Error::Malformed));
            }
        }
    }

    #[test]
    fn adr_042_amendment_5_mute_durations_are_exact() {
        for seconds in [MUTE_HOUR, MUTE_DAY, MUTE_WEEK] {
            assert_eq!(check_mute_time(100, Some(100 + seconds)), Ok(()));
        }
        for bad in [0, 1, MUTE_HOUR - 1, MUTE_HOUR + 1, MUTE_WEEK + 1] {
            assert_eq!(check_mute_time(100, Some(100 + bad)), Err(Error::Malformed));
        }
        assert_eq!(check_mute_time(100, Some(99)), Err(Error::Malformed));
        assert_eq!(check_mute_time(100, None), Ok(()));
        let bad = GroupInner {
            sender: [1; 32],
            group: [7; 16],
            body: Body::ModMute {
                member: [5; 32],
                list_no: 3,
                at: 10,
                until: Some(11),
            },
        };
        assert_eq!(bad.to_padded(), Err(Error::Malformed));
        let raw = pad(postcard::to_allocvec(&bad).unwrap());
        assert_eq!(GroupInner::from_padded(&raw), Err(Error::Malformed));
    }
}
