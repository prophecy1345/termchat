//! An unlocked account: the state, the relay link and everything that changes
//! them. The interface calls methods and drains `happened` afterwards.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use termchat_core::proto::{
    self, Body, ClientFrame, Ed25519Key, ErrorCode, INVITE_VERSION, Invite, InviteCode, QueueId,
    Ref, ServerFrame, check_nickname,
};
use termchat_core::{
    Client, Error as CoreError, FileKey, KdfParams, create_file_key, set_duress, store,
};
use tokio::sync::mpsc::{self, Receiver, Sender};
use tokio_tungstenite::tungstenite::http::Uri;
use zeroize::{Zeroize, Zeroizing};

use crate::data::{self, Addr, Contact, Data, FileMsg, Msg, Queue, Status};

#[path = "device_state.rs"]
mod device_state;
#[path = "devices.rs"]
mod devices;
pub use device_state::{DeviceWrapper, device_state_lost};
#[path = "event_time.rs"]
pub mod event_time;
#[path = "group.rs"]
mod group;
#[path = "intro.rs"]
mod intro;
pub use intro::{IntroAnswer, PendingIntro};
#[path = "large.rs"]
mod large;
pub use large::{DocumentRead, PendingOffer, SealedOffer};
#[path = "ai_impl.rs"]
mod ai_impl;
#[path = "channels.rs"]
mod channels;
#[path = "rules.rs"]
mod rules;
pub use rules::slow_label;
#[path = "labels.rs"]
mod labels;
#[path = "notes.rs"]
mod notes;
#[path = "packs.rs"]
mod packs;
pub use ai_impl::{AiFilePreview, AiSettings};
pub use notes::{NOTES_KEY, NoteFilter, note_shown, tags_of};
#[path = "register.rs"]
mod register;
use data::{GroupChannelsWrite as Channels, GroupLabelsWrite as Labels};
#[path = "receipts.rs"]
mod receipts;
#[path = "status.rs"]
mod status;
pub use status::{STATUS_DURATIONS, status_label, status_text};
#[path = "join.rs"]
mod join;
#[path = "search.rs"]
mod search;
#[path = "threads.rs"]
mod threads;
use crate::relay::jitter;
use crate::{Bridges, Dial, Error, Event, Relay, parse_version, password};
pub use group::GroupScriptError;
pub use packs::PackInstall;
pub use search::{Hit, HitChat, hit_row, search_channel_rows, search_rows};
use subtle::ConstantTimeEq;
pub use threads::{ThreadIndex, ThreadSummary, threadable, threads};

/// The `Understands` level that reads answers, edits and reactions (ADR-025).
const RICH_LEVEL: u16 = 1;

/// How long a wipe waits for the relay to take the goodbyes (ADR-009).
const LEAVE_TIMEOUT: Duration = Duration::from_secs(10);
const NOT_REMOVED: &str =
    "The relay did not confirm deleting your queues; it forgets unused ones after 90 days.";
/// ADR-023: a contact from before anonymous queues, with no way to reach them.
/// What `take_new` found: a new message, or a change to one (ADR-025).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fetched {
    Message,
    Edit,
    Delete,
    React,
    /// Ours reached the contact, or they read it (ADR-041).
    Delivered,
    Read,
}

/// `proto::REACTIONS` by index, as words for scripts and screen readers.
pub const REACTION_NAMES: [&str; proto::REACTIONS as usize] =
    ["like", "love", "laugh", "wow", "sad", "thanks", "dislike"];

/// ADR-025: where answers, edits, deletes and reactions are not possible yet.
pub const OLDER_APP: &str = "their app is older; answers and reactions come after they update";
/// ADR-077: a secret never goes to an app that would keep it.
const ONCE_OLDER: &str = "Their app is too old for secrets. Ask them to update.";

pub const NEEDS_INVITE: &str =
    "this contact needs a new invite: ask them for one, or send them yours";
/// ADR-064, section 4: a pin dated further ahead of our clock is dropped.
pub(crate) const PIN_CLOCK_AHEAD: u64 = 24 * 3600;
/// One-time keys kept on each contact queue (ADR-023, amendment).
const CONTACT_KEYS: u32 = 2;
/// ADR-007: what a not-yet-accepted request may leave behind.
const MAX_HIDDEN: usize = 5;
const MAX_REJECTED: usize = 1000;
/// ADR-030 amendment 2: how many read envelopes a repeat is checked against.
const READ_ENVELOPES: usize = 256;
/// ADR-017: file chunks go in a burst of this many, then one per `FILE_EVERY`,
/// so the relay's send limit (30, then one per 2 s) never refuses one. Not
/// to a relay that paces them with parts (ADR-047), and not in groups.
const FILE_BURST: f64 = 10.0;
const FILE_EVERY: f64 = 3.0;
/// ADR-019: a fallback key is replaced at this age, used or not, so a relay
/// that hides its use cannot keep one key in service.
const FALLBACK_MAX_AGE: u64 = 7 * 86_400;
/// ADR-003: a typo in the real password must never hit the duress one.
pub const DURESS_DISTANCE: usize = 4;
/// The project's public relay, prefilled on first run; any other relay can be
/// typed over it (docs/self-host.md).
pub const DEFAULT_RELAY: &str = "wss://relay.termchat.app/";
pub const DEFAULT_ONION: &str =
    "ws://rgisnh6oixs4usvi544poxwzxstbxls74x4mtzlwl4a55uuncrpolpad.onion/";

/// Disappearing timer steps, in the order a button cycles them.
pub const TIMERS: [Option<u32>; 5] = [None, Some(300), Some(3600), Some(86_400), Some(604_800)];

/// PLAN Q4: how much later a message can go, in seconds; the same in
/// every app (Android lists them again in Kotlin).
pub const LATER: [u64; 5] = [600, 3600, 3 * 3600, 8 * 3600, 86_400];

/// When a message waiting for later goes, from now: "in 2h", "in 5m".
pub fn later_in(at: u64) -> String {
    format!("in {}", span(at.saturating_sub(now()).max(60)))
}

/// How a listed item reads (PLAN Q4): "in 2h", "remind in 2h", "reminder".
pub fn later_label(l: &data::Later) -> String {
    match (l.remind, l.rung) {
        (true, true) => "reminder".into(),
        (true, false) => format!("remind {}", later_in(l.at)),
        // Past due and still here: held, as for a removed channel (ADR-074;
        // audit 2026-12-12, finding 14). Cancel takes it back.
        _ if l.at <= now() => "due, not sent".into(),
        _ => later_in(l.at),
    }
}

pub fn next_timer(now: Option<u32>) -> Option<u32> {
    let at = TIMERS.iter().position(|t| *t == now).unwrap_or(0);
    TIMERS[(at + 1) % TIMERS.len()]
}

/// One-time codes kept unused; older ones stop working (ADR-013).
const MAX_ONE_TIME_CODES: usize = 20;

/// ADR-030 amendment 2: names one envelope among the latest read.
fn envelope_digest(envelope: &proto::Envelope) -> [u8; 16] {
    let full = termchat_core::sha512(&envelope.encode());
    let mut digest = [0; 16];
    digest.copy_from_slice(&full[..16]);
    digest
}

fn new_code() -> InviteCode {
    let mut code = [0; 16];
    // getrandom fails only on a broken OS; an all-zero code would still be
    // one shared, guessable code, so refuse to go on.
    if getrandom::fill(&mut code).is_err() {
        std::process::abort();
    }
    code
}

/// This version's notes and the ones before, from CHANGELOG.md.
pub fn news() -> &'static str {
    const CHANGELOG: &str = include_str!("../../../CHANGELOG.md");
    let notes = &CHANGELOG[CHANGELOG.find("## ").unwrap_or(0)..];
    if notes.starts_with("## Unreleased\n")
        && let Some(next) = notes.find("\n## ")
    {
        return &notes[next + 1..];
    }
    notes
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// How long ago `at` was, short: "now", "5m", "3h", "2d".
pub fn age(at: u64) -> String {
    match now().saturating_sub(at) {
        0..60 => "now".into(),
        s => span(s),
    }
}

/// A duration, short and rounded down: "59m", "2h", "3d".
/// ADR-037: the start of a safety-number QR code.
pub const SAFETY_CODE: &str = "TERMCHAT-SAFETY:";

/// `2026-11-21 14:03 UTC` for Unix seconds, with no calendar library: the
/// days-to-civil-date arithmetic of Howard Hinnant's `civil_from_days`.
pub fn utc_minute(at: u64) -> String {
    let days = i64::try_from(at / 86_400).unwrap_or(i64::MAX / 2) + 719_468;
    let (era, doe) = (days.div_euclid(146_097), days.rem_euclid(146_097));
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let secs = at % 86_400;
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
        secs / 3600,
        secs / 60 % 60
    )
}

/// Plain text of a chat for an export the person asked for: a title, a
/// warning, then each message with its time and who wrote it.
fn export_text(title: &str, msgs: &[Msg], who: impl Fn(&Msg) -> String) -> String {
    let mut out = format!(
        "{title}, exported {}\nThis file is not encrypted: keep it somewhere safe, or delete it.\n\n",
        utc_minute(now())
    );
    for m in msgs.iter().filter(|m| m.status != Status::System) {
        let body = match (&m.file, m.deleted) {
            (_, true) => "(deleted)".to_string(),
            (Some(f), _) => format!("[document {}]", clean(&f.label())),
            (None, _) => clean_text(&m.text).replace('\n', "\n  "),
        };
        let edited = if m.edited { " (edited)" } else { "" };
        out.push_str(&format!(
            "{}  {}: {body}{edited}\n",
            utc_minute(m.at),
            who(m)
        ));
    }
    out
}

/// ADR-074: the group feed on screen beside `open_group`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupFeed {
    Channel([u8; 16]),
    Former,
}

impl Default for GroupFeed {
    fn default() -> Self {
        Self::Channel(proto::GENERAL_CHANNEL)
    }
}

/// ADR-074: one channel as a client lists it. A former channel's `name` is
/// a short id prefix when no heard moderation row kept its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelInfo {
    pub admins_only: bool,
    pub id: [u8; 16],
    pub name: String,
    pub unread: usize,
    pub mute_until: Option<u64>,
    pub write_open: bool,
    pub former: bool,
}

/// Whether a chat muted until `until` (Unix seconds, `u64::MAX` for always) is quiet now.
pub fn muted(until: Option<u64>) -> bool {
    until.is_some_and(|t| t > now())
}

/// The next step of a chat's mute: off, an hour, a day, always, off again.
pub fn next_mute(until: Option<u64>) -> Option<u64> {
    let now = now();
    match until.filter(|&t| t > now) {
        None => Some(now + 3600),
        Some(u64::MAX) => None,
        Some(t) if t - now <= 3600 => Some(now + 86_400),
        Some(_) => Some(u64::MAX),
    }
}

/// How a chat's mute reads: "off", "always", or the time left ("23h").
pub fn mute_label(until: Option<u64>) -> String {
    match until.filter(|_| muted(until)) {
        None => "off".into(),
        Some(u64::MAX) => "always".into(),
        Some(t) => format!("for {}", span(t.saturating_sub(now()).max(60))),
    }
}

pub fn span(s: u64) -> String {
    match s {
        0..3600 => format!("{}m", s / 60),
        3600..86_400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86_400),
    }
}

/// What the interface should show after a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Happened {
    /// A new message (`request: false`) or contact request to point out.
    Alert { key: Ed25519Key, request: bool },
    /// One line for the status bar: a problem, or the result of an action.
    Note(String),
    /// Worth a window of its own.
    Notice(String),
    /// Everything is erased; show the first-run screen with this note.
    Wiped(String),
    /// A wipe could not tell the relay: the reason, then ask "wipe anyway?".
    WipeAnyway(String),
    /// An invite asked for earlier is ready: its queue exists now (ADR-023).
    Invite(String),
    /// A new message in a group (ADR-027).
    GroupAlert {
        group: termchat_core::proto::GroupId,
        /// It landed in the feed open now (ADR-074): an app in front stays
        /// quiet only then (audit 2026-12-12, finding 13).
        in_view: bool,
    },
    /// PLAN Q4: a reminder of ours in chat `key` came due, muted or not;
    /// `at`: when it was due (the latest, if several).
    Reminder { key: Ed25519Key, at: u64 },
    GroupReminder {
        group: termchat_core::proto::GroupId,
        at: u64,
    },
}

/// Everything the first-run form asks.
/// The nickname of a device set up only to be linked: the main device's
/// replaces it, so nobody is asked to make one up (ADR-028).
pub const NEW_DEVICE_NICKNAME: &str = "new device";

pub struct Setup<'a> {
    pub relay_url: &'a str,
    pub onion_url: Option<&'a str>,
    pub tor: bool,
    pub nickname: &'a str,
    pub password: &'a str,
}

pub enum Unlocked {
    Open(Box<Engine>),
    /// The duress password was entered and the data is gone.
    Wiped,
}

pub struct Engine {
    /// The main identity.
    pub core: Arc<Mutex<Client>>,
    key: FileKey,
    /// ADR-070: the platform wrapper of the real password slots, on Android.
    device: Option<Arc<dyn DeviceWrapper>>,
    pub data: Data,
    /// Slot 0 is the main identity, slot `n` is `data.profiles[n - 1]` (ADR-014).
    cores: Vec<Arc<Mutex<Client>>>,
    /// One connection per identity (its invite queue) and per contact
    /// (ADR-023, section 7), and per other relay a contact's queue is on.
    links: BTreeMap<Link, Live>,
    group_writes: BTreeMap<proto::GroupId, Arc<AtomicBool>>,
    /// ADR-078: when an unaccepted join answer was last resent.
    admissions_resent: Option<Instant>,
    group_move_retries: BTreeMap<proto::GroupId, Instant>,
    /// Groups whose reader's backlog came in since the link came up: only
    /// then do we write to them (ADR-042, amendment 3).
    group_read: BTreeSet<proto::GroupId>,
    /// Groups whose reader we asked to read and the relay has not answered.
    group_subscribing: BTreeSet<proto::GroupId>,
    /// Links asked to delete their queue, until the relay confirms.
    /// With the `DeleteQueue` sent on it, to send again if a new link for
    /// the same contact and relay starts before this one is done.
    retiring: Vec<(Link, Live, Instant, ClientFrame)>,
    /// Every link's relay events, tagged with the link.
    pub events: Receiver<RelayEvent>,
    events_tx: Sender<RelayEvent>,
    /// The main identity's invite link is connected.
    pub connected: bool,
    /// A newer version the relay runs (ADR-010).
    pub update: Option<String>,
    /// The chat on screen: its messages do not count as unread.
    pub open: Option<Ed25519Key>,
    /// The group on screen, likewise.
    pub open_group: Option<termchat_core::proto::GroupId>,
    /// ADR-074: the channel of that group on screen.
    pub open_channel: GroupFeed,
    /// ADR-041: send delivery receipts; on unless the settings say no.
    pub receipts: bool,
    /// ADR-041: send read receipts, and show the contacts'; off by default.
    pub read_receipts: bool,
    /// ADR-068: statuses, ours and the contacts'; off by default. Changed
    /// through `set_status_enabled`, which clears what it must.
    status_on: bool,
    /// Rule 18: the "AI contacts" setting; see `ai_shown`.
    pub ai_setting: bool,
    pub happened: Vec<Happened>,
    path: PathBuf,
    spooling: Weak<PathBuf>,
    leaving: Option<Leaving>,
    /// Erased: nothing may write the state file again.
    gone: bool,
    /// File chunks we may send now, and when that was counted (ADR-017).
    chunk_budget: (f64, Instant),
    /// The same for parts of documents sent on request (ADR-043).
    large_budget: (f64, Instant),
    /// The last part sent, for relays that pace parts with text.
    slow_part_at: Instant,
    /// Deliveries decrypted but not saved: the session moved on in memory,
    /// so their acks wait for a save, and the relay's copies are not taken
    /// again meanwhile (audit 2026-11-25, finding 2).
    unsaved: Vec<Unsaved>,
    /// ADR-073: devices that restarted their session with us, answered once
    /// the delivery that showed it is stored.
    restarts: Vec<Ed25519Key>,
    /// ADR-073: the last time each (device, group) got our key again.
    reshared: Vec<(Ed25519Key, proto::GroupId, Instant)>,
    /// Audit 2026-11-25, finding 11: while `send_chunks` runs, encrypted
    /// frames wait here, so one save covers them all before any goes out.
    held: Option<Vec<(Ed25519Key, String, ClientFrame)>>,
    /// Chunks before a file's last one, still unanswered, and whose they are:
    /// no message carries their `client_id` (ADR-020).
    chunks: BTreeMap<u64, (Ed25519Key, u32)>,
    /// Parts of large documents the relay has not answered: whose, which
    /// document and which part (audit 2026-11-25, finding 4).
    parts_out: BTreeMap<u64, (Ed25519Key, u32, u16)>,
    /// Our final `FileAck`s the relay has not answered yet: contact and document.
    acks_out: BTreeMap<u64, (Ed25519Key, u32)>,
    /// ADR-068: statuses handed to the relay, counted as sent once accepted
    /// (audit 2026-12-10 R2).
    pub(crate) status_out: BTreeMap<u64, (Ed25519Key, (u64, Ed25519Key))>,
    /// ADR-053: an observer (the daemon) waits for direct texts.
    observing: bool,
    /// Saves of the state so far (ADR-053 tests count them).
    pub saves: u64,
    /// The last save, for the pace of `tick` (ADR-053).
    saved_at: Instant,
    /// The last save failed: the disk may still name files memory dropped.
    save_failed: bool,
    /// Tests: every save fails, as on a full disk.
    #[cfg(test)]
    broken_disk: bool,
    /// Tests: a successful save without serializing or writing it.
    #[cfg(test)]
    memory_only: bool,
    heartbeat: Option<(Ed25519Key, u64)>,
    /// Why links could not start at the last `start_links`, said once.
    unreachable: BTreeSet<String>,
    /// The relay had no key to give: claim again at this time.
    reclaim: Option<Instant>,
    /// Single devices of contacts whose key we asked for (ADR-028): once each.
    pub(super) claiming: BTreeSet<Ed25519Key>,
    ai_results: std::sync::mpsc::Receiver<(Ed25519Key, u64, Result<Vec<String>, String>)>,
    ai_results_tx: std::sync::mpsc::Sender<(Ed25519Key, u64, Result<Vec<String>, String>)>,
    ai_in_flight: BTreeMap<Ed25519Key, u64>,
    ai_cancel: BTreeMap<Ed25519Key, Arc<ai_impl::AiCancel>>,
    ai_generations: BTreeMap<Ed25519Key, u64>,
    ai_pending: BTreeMap<u64, (Ed25519Key, ai_impl::AiPayload)>,
    ai_payloads: BTreeMap<u64, ai_impl::AiPayload>,
    /// AI requests finished, for apps that redraw only on a change.
    pub ai_finished: u64,
}

/// One connection: whose it is (one of our identities, for its invite
fn file_row(msgs: &[Msg], id: u32) -> Option<usize> {
    msgs.iter()
        .position(|m| !m.mine && m.file.as_ref().is_some_and(|f| f.id == id))
}

/// A delivery whose ack waits for a save: on a link, or in a group.
#[derive(Clone, PartialEq, Eq)]
enum Unsaved {
    Link(Link, QueueId, u64),
    Group(proto::GroupId, QueueId, u64),
}

/// queue, or a contact) and the relay it goes to (ADR-023).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Link {
    pub who: Ed25519Key,
    pub relay: String,
}

/// A relay event and the link it came on.
pub type RelayEvent = (Link, Event);

/// One link's connection. Dropping it closes the connection.
struct Live {
    relay: Relay,
    connected: bool,
    /// Whose `CreateQueue` frames are out, in order: the relay answers in order.
    creating: Vec<Ed25519Key>,
    /// Whose `CreateQueue` the relay refused (its rate limit): asked again
    /// at `create_due`, the wait doubling up to `MAX_CREATE_WAIT`.
    refused: Vec<Ed25519Key>,
    create_due: Option<Instant>,
    create_wait: Duration,
    /// `Subscribe` frames waiting for their answer: an unknown queue then is ours, gone.
    subscribing: Vec<QueueId>,
    /// An unanswered heartbeat per contact, retained across reconnects of this link.
    heartbeats: BTreeMap<Ed25519Key, u64>,
    /// The relay's version, from its last handshake (ADR-010).
    version: Option<(u32, u32, u32)>,
    /// Through Tor: a refused queue may be paid for with a puzzle (ADR-056).
    tor: bool,
    forward: tokio::task::AbortHandle,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.forward.abort();
    }
}

/// First wait before a refused `CreateQueue` goes again; the relay
/// allows 20 an hour per address (one every 3 minutes once spent).
const CREATE_WAIT: Duration = Duration::from_secs(5);
const MAX_CREATE_WAIT: Duration = Duration::from_secs(15 * 60);
/// ADR-056: relays from this version on answer `GetPuzzle`.
const PUZZLE_RELAY: (u32, u32, u32) = (0, 50, 0);
/// After `NoKeys`, when to claim again.
const RECLAIM_AFTER: Duration = Duration::from_secs(15);
/// How long a queue being deleted may take (ADR-014, ADR-023).
const RETIRE_TIMEOUT: Duration = Duration::from_secs(60);
/// Incognito identities whose invite nobody used yet.
const MAX_WAITING_PROFILES: usize = 5;
const MISSING_SUFFIX: &str = " message(s) missing so far";
const UNREADABLE_SUFFIX: &str = " message(s) could not be read";
const UNREADABLE_TAIL: &str = ", probably a newer format. Update termchat.app";
const MISSING_PROFILE: &str = "this contact's incognito identity is missing";

/// Goodbyes sent and not yet accepted, then every queue deleted (ADR-009).
struct Leaving {
    waiting: Vec<u64>,
    until: Instant,
    deleting: bool,
    /// Queues the relay has not yet confirmed deleting.
    queues: Vec<QueueId>,
}

/// Plain `ws://` would show the relay traffic (and so who we talk to) to the
/// network; it is only fine where TLS adds nothing: the same machine or an
/// onion service, which authenticates and encrypts on its own.
pub fn relay_url_ok(url: &str) -> bool {
    let Some(host) = ws_host(url) else {
        return false;
    };
    // The address used without Tor: an onion one goes in its own field (ADR-004).
    !host.ends_with(".onion")
        && (url.starts_with("wss://") || matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1"))
}

fn onion_url_ok(url: &str) -> bool {
    url.starts_with("ws://") && ws_host(url).is_some_and(|h| h.ends_with(".onion"))
}

/// The host the transport will actually connect to. Parsed the same way as in
/// `Relay::connect`, so userinfo, a query or a fragment cannot smuggle a
/// different host past the checks above.
fn ws_host(url: &str) -> Option<String> {
    let uri: Uri = url.parse().ok()?;
    if !matches!(uri.scheme_str(), Some("ws" | "wss")) {
        return None;
    }
    let host = uri.host()?.trim_start_matches('[').trim_end_matches(']');
    Some(host.to_owned())
}

/// A relay address from a peer (invite or `QueueOffer`), fit to connect to.
fn addr_ok(relay_url: &str, onion_url: Option<&str>) -> bool {
    relay_url_ok(relay_url) && onion_url.is_none_or(onion_url_ok)
}

fn loopback(url: &str) -> bool {
    ws_host(url).is_some_and(|h| matches!(h.as_str(), "localhost" | "127.0.0.1" | "::1"))
}

impl Engine {
    /// A relay address from a peer or an invite (review 2026-11c, findings 3
    /// and 7): `wss://`, an onion `ws://` beside it, and this machine only if
    /// our own relay is here too (tests, a relay on the same computer); never
    /// a request from a peer to a service on our own machine.
    pub(crate) fn peer_addr_ok(&self, relay_url: &str, onion_url: Option<&str>) -> bool {
        peer_addr_ok(&self.data.relay_url, relay_url, onion_url)
    }
}

/// A message clearing a chat keeps: not sent yet, or a document still arriving.
fn drop_later(list: &mut Vec<data::Later>, n: usize) -> Result<data::Later, String> {
    if n >= list.len() {
        return Err("it went already".into());
    }
    Ok(list.remove(n))
}

/// A message for later: not empty, not too long, not in the past.
fn later(text: &str, at: u64) -> Result<data::Later, String> {
    if text.trim().is_empty() {
        return Err("nothing to send".into());
    }
    if text.len() > proto::MAX_TEXT_BYTES {
        return Err("message too long".into());
    }
    if at <= now() {
        return Err("pick a time from now on".into());
    }
    Ok(data::Later {
        at,
        text: text.to_string(),
        ..Default::default()
    })
}

/// A reminder at `at` of the message called `id` in `messages` (PLAN Q4).
/// It keeps no copy of the text, and goes with the message: not of a
/// disappearing one, whose timer it would outlive.
fn reminder(messages: &[Msg], id: u64, at: u64) -> Result<data::Later, String> {
    let m = find(messages, id).ok_or("no such message")?;
    if m.expires_at.is_some() {
        return Err("a disappearing message is kept for no reminder".into());
    }
    if at <= now() {
        return Err("pick a time from now on".into());
    }
    Ok(data::Later {
        at,
        remind: true,
        of: Some(id),
        // Audit 2026-12-13, finding 9: bound to its author, as event
        // reminders are; another author may reuse the id.
        author: m.author,
        author_mine: m.mine,
        ..Default::default()
    })
}

/// Message `id`, if it is still here. Ids are random u64s chosen by each
/// author; two alike in one chat are not expected.
fn find(messages: &[Msg], id: u64) -> Option<&Msg> {
    messages.iter().find(|m| m.id == Some(id) && !m.deleted)
}

/// The message a reminder names. Event reminders also bind the author and
/// require an event row, as ADR-062 requires in a group.
pub fn find_reminded<'a>(messages: &'a [Msg], l: &data::Later) -> Option<&'a Msg> {
    let id = l.of?;
    let named = |m: &&Msg| {
        m.id == Some(id) && !m.deleted && (l.event_offset.is_none() || m.event.is_some())
    };
    // ADR-062: another author's message may carry the same id.
    if l.author_mine || l.author.is_some() {
        return messages.iter().filter(named).find(|m| {
            if l.author_mine {
                m.mine
            } else {
                m.author == l.author
            }
        });
    }
    // Their message in a chat, or a reminder saved before authors were
    // kept: only an unambiguous one.
    let mut hits = messages.iter().filter(named);
    let first = hits.next()?;
    hits.next().is_none().then_some(first)
}

/// What a listed item says: the text to send, or the reminded message's.
pub fn later_text<'a>(l: &'a data::Later, messages: &'a [Msg]) -> &'a str {
    match l.of {
        Some(_) => find_reminded(messages, l).map_or("", |m| m.text.as_str()),
        None => &l.text,
    }
}

fn queue(list: &mut Vec<data::Later>, l: data::Later) {
    list.push(l);
    list.sort_by_key(|l| l.at);
}

/// Reminders in `list` at `t`: one whose message is gone (deleted, expired,
/// history cleared) goes; one that came due is marked rung. When the
/// latest of those was due, if any.
fn ring_due(list: &mut Vec<data::Later>, messages: &[Msg], t: u64) -> Option<u64> {
    // A message whose timer ran out rings nothing (audit 2026-12-08, finding 3).
    list.retain(|l| {
        l.of.is_none_or(|_| {
            find_reminded(messages, l).is_some_and(|m| m.expires_at.is_none_or(|e| t < e))
        })
    });
    let mut rang = None;
    for l in list.iter_mut().filter(|l| l.remind && !l.rung && l.at <= t) {
        l.rung = true;
        rang = rang.max(Some(l.at));
    }
    rang
}

/// The next message in `list` due at `t`, taken out.
fn next_due(list: &mut Vec<data::Later>, t: u64) -> Option<data::Later> {
    let n = list.iter().position(|l| !l.remind && l.at <= t)?;
    Some(list.remove(n))
}

/// PLAN Q3: whether `text` says `@nickname`, any case, as a whole name
/// (`@ann` is not `@anna`). Only text: nothing new goes on the wire.
pub fn mentions(text: &str, nickname: &str) -> bool {
    let (text, name) = (
        text.to_lowercase(),
        format!("@{}", nickname.trim().to_lowercase()),
    );
    if name.len() < 2 {
        return false;
    }
    text.match_indices(&name).any(|(at, _)| {
        text[at + name.len()..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric() && c != '_' && c != '-')
    })
}

/// Whether a group text names us, or everyone when an admin may say so
/// (ADR-072). Decided once, when the text first enters the history.
fn group_mention_alert(
    group: &data::Group,
    ours: &[Ed25519Key],
    identity_nickname: &str,
    sender: &Ed25519Key,
    text: &str,
) -> bool {
    // ADR-067, section 7: the effective group base name is the personal
    // wake-up word; before a roster names us, our identity nickname.
    let mut keys = group.members().iter().filter(|m| ours.contains(&m.ed25519));
    let personal = match keys.next() {
        Some(m) => {
            group
                .labels_of(&m.ed25519)
                .any(|label| mentions(text, label))
                || group
                    .base_name_of(&m.ed25519)
                    .is_some_and(|name| mentions(text, &name))
        }
        None => mentions(text, identity_nickname),
    };
    let wake_all =
        group.admin_keys().contains(sender) && (mentions(text, "all") || mentions(text, "here"));
    personal || wake_all
}

/// Drops messages `rows` that are not on their way; how many went.
fn drop_rows(messages: &mut Vec<Msg>, rows: &[usize]) -> usize {
    let (before, mut row) = (messages.len(), 0);
    messages.retain(|m| {
        let keep = !rows.contains(&row) || on_its_way(m);
        row += 1;
        keep
    });
    before - messages.len()
}

fn on_its_way(m: &Msg) -> bool {
    matches!(m.status, Status::Queued | Status::Sending(_))
        || m.file.as_ref().is_some_and(|f| !m.mine && !f.complete())
}

fn peer_addr_ok(ours: &str, relay_url: &str, onion_url: Option<&str>) -> bool {
    addr_ok(relay_url, onion_url) && (!loopback(relay_url) || loopback(ours))
}

fn same_url(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

/// Text from a peer or the network, safe to show on one line: no control
/// characters and no bidi overrides that could reorder what is around it.
pub fn clean(s: &str) -> String {
    s.chars()
        .map(|c| if c == '\n' || c == '\t' { ' ' } else { c })
        .filter(|&c| !proto::is_unsafe_char(c))
        .collect()
}

/// A message body, safe to show: like [`clean`], but line breaks stay.
pub fn clean_text(s: &str) -> String {
    s.split('\n').map(clean).collect::<Vec<_>>().join("\n")
}

/// A received file's name, safe to create in a folder the user picked
/// (ADR-017). The sender chose it, so it must not come out hidden (`.zshenv`
/// in a home folder runs with the next shell) or, on Windows, as a device
/// (`CON`), a stream of another file (`a.txt:b`) or a name Windows trims.
pub fn safe_name(name: &str) -> String {
    let name: String = clean(name)
        .chars()
        .map(|c| match c {
            ':' | '*' | '?' | '"' | '<' | '>' | '|' | '/' | '\\' => '_',
            c => c,
        })
        .collect();
    let name = name.trim().trim_end_matches(['.', ' ']);
    let stem = name.split('.').next().unwrap_or_default().to_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|c: char| c.is_ascii_digit() && c != '0'));
    match name.is_empty() || name.starts_with('.') || device {
        true => format!("_{name}"),
        false => name.to_string(),
    }
}

fn why(code: ErrorCode) -> String {
    match code {
        ErrorCode::UnknownQueue => "their queue is gone: ask them for a new invite".into(),
        ErrorCode::UnsupportedVersion => "the relay runs another protocol version".into(),
        code => format!("{code:?}"),
    }
}

/// ADR-003, amendment 1: the password is checked before the state is replaced,
/// and the copy opens unlocked when it is the main one.
pub fn restore(state: &Path, backup: &Path, password: &[u8]) -> Result<Unlocked, String> {
    restore_with_device(state, backup, password, None)
}

/// Restore on a device with a platform state wrapper (Android, ADR-070).
pub fn restore_with_device(
    state: &Path,
    backup: &Path,
    password: &[u8],
    device: Option<Arc<dyn DeviceWrapper>>,
) -> Result<Unlocked, String> {
    let bytes = std::fs::read(backup).map_err(|e| format!("cannot read backup: {e}"))?;
    // Audit 2026-11-25, finding 8: a wrong file would leave a state that never opens.
    // ADR-070: version 2 is local device-bound state, never a portable backup.
    termchat_core::store::backup_params(&bytes)
        .map_err(|_| "not a termchat.app backup".to_string())?;
    match Client::load(password, &bytes) {
        Err(CoreError::Duress) => {
            wipe_state(state, device.as_ref());
            data::shred_backup(backup, &bytes);
            Ok(Unlocked::Wiped)
        }
        Err(CoreError::WrongPassword) => Err("wrong password".into()),
        Err(e) => Err(e.to_string()),
        Ok((core, key, app)) => {
            let mut data = Data::from_json(&app).map_err(|e| e.to_string())?;
            // Even an older backup file whose flag predates the current
            // format is, by the fact of this restore, the owner's backup.
            data.backed_up = true;
            // ADR-070 amendment 1: the state gets its own DEK, so the backup
            // and its password do not open what is written after the restore.
            // The duress slot carries over. A backup holds no documents, so
            // no older key is needed.
            let mut key = store::fresh_dek(&key, password).map_err(|e| e.to_string())?;
            store::forget_previous(&mut key);
            let file = core.save(&key, &app).map_err(|e| e.to_string())?;
            // ADR-003: the copy brought onto this device is erased with it.
            // Registered first: a failure here must leave the state as it was
            // (audit 2026-12-08, finding 1).
            data::remember_backup(state, backup, &bytes).map_err(|e| e.to_string())?;
            data::write_atomic(state, &file).map_err(|e| e.to_string())?;
            // ADR-070: a restore over lost device-bound state starts with a
            // fresh platform key. Only after the write: a key that was only
            // unavailable for a moment must still open the old file if the
            // write fails (audit 2026-12-11, finding 3).
            if let Some(device) = &device {
                device.delete();
            }
            Engine::open(
                core,
                key,
                data,
                state.to_owned(),
                device,
                Some(password),
                true,
            )
            .map(Unlocked::Open)
        }
    }
}

fn wipe_state(path: &Path, device: Option<&Arc<dyn DeviceWrapper>>) {
    // Delete the platform key too, even if shredding below fails: for
    // version 2 that is cryptographic erasure of the real password slots.
    if let Some(device) = device {
        device.delete();
    }
    // If shredding fails (read-only, locked file), still cut the state to
    // nothing: the screen must look fresh either way (ADR-003), so the data
    // must not survive behind it.
    if data::wipe(path).is_err() {
        let cut = std::fs::OpenOptions::new().write(true).open(path);
        let _ = cut.and_then(|f| f.set_len(0).and_then(|()| f.sync_all()));
        let _ = std::fs::remove_file(path);
    }
}

/// ADR-056: refused since the last queue made, over Tor, on a relay that
/// knows puzzles: pay with one instead of waiting for the shared budget.
fn ask_queue(wait: Duration, tor: bool, relay: Option<(u32, u32, u32)>) -> ClientFrame {
    match wait > CREATE_WAIT && tor && relay >= Some(PUZZLE_RELAY) {
        true => ClientFrame::GetPuzzle,
        false => ClientFrame::CreateQueue,
    }
}

/// Starts one link: through Tor only if Tor is on (ADR-004), then to the
/// relay's onion address. Its events go to `tx` tagged with the link, after
/// `delay`; every reconnect waits a random 0-30 s more (ADR-014).
fn start(
    link: &Link,
    onion: Option<&str>,
    data: &Data,
    path: &Path,
    tx: &Sender<RelayEvent>,
    delay: Duration,
) -> Result<Live, String> {
    let (url, dial) = match (onion, data.tor) {
        (Some(onion), true) => {
            let bridges = Bridges {
                lines: data.bridges.clone(),
                program: pt_program(data),
            };
            let dir = data::tor_dir_for(path, data.tor_generation);
            (onion, Dial::Tor(dir, bridges))
        }
        (None, true) => return Err("Tor is on but the relay has no onion URL".into()),
        (_, false) => (link.relay.as_str(), Dial::Direct),
    };
    // ADR-038: without Tor the relay ties the links together by IP anyway,
    // so a spread before each reconnect would only delay messages.
    let (relay, mut rx) =
        Relay::connect_after(url, dial, delay, data.tor).map_err(|e| match e {
            Error::NoTor => "this build has no Tor support".to_string(),
            _ => format!("bad relay URL: {url}"),
        })?;
    // Stops with the engine (its receiver) or with this `Live` (abort).
    let tx = tx.clone();
    let me = link.clone();
    let forward = tokio::spawn(async move {
        loop {
            tokio::select! {
                ev = rx.recv() => {
                    let Some(ev) = ev else { return };
                    if tx.send((me.clone(), ev)).await.is_err() {
                        return;
                    }
                }
                _ = tx.closed() => return,
            }
        }
    })
    .abort_handle();
    Ok(Live {
        relay,
        connected: false,
        creating: Vec::new(),
        refused: Vec::new(),
        create_due: None,
        create_wait: CREATE_WAIT,
        subscribing: Vec::new(),
        heartbeats: BTreeMap::new(),
        version: None,
        tor: data.tor,
        forward,
    })
}

/// Where the bridge transport program is (ADR-015): the setting, an app's
/// own copy (Android: [`set_pt_program`]), next to this program, or `PATH`.
pub fn pt_program(data: &Data) -> Option<PathBuf> {
    if let Some(p) = &data.pt_program {
        return Some(p.into());
    }
    if let Some(p) = PT_PROGRAM.get() {
        return Some(p.clone());
    }
    let exe = |name: &str| format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let beside = std::env::current_exe()
        .ok()?
        .with_file_name(exe("lyrebird"));
    if beside.is_file() {
        return Some(beside);
    }
    let path = std::env::var_os("PATH")?;
    ["lyrebird", "obfs4proxy"].iter().find_map(|name| {
        std::env::split_paths(&path)
            .map(|dir| dir.join(exe(name)))
            .find(|p| p.is_file())
    })
}

static PT_PROGRAM: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// The app's own transport program, e.g. in Android's native library folder.
pub fn set_pt_program(path: PathBuf) {
    let _ = PT_PROGRAM.set(path);
}

/// Latin, Cyrillic and Greek letters together: "Аlice" with a Cyrillic А
/// looks like "Alice" (ADR-007, section 5). Such a name always shows its
/// fingerprint digits.
pub(crate) fn mixed_scripts(name: &str) -> bool {
    let script = |c: char| match c {
        'a'..='z' | 'A'..='Z' | '\u{00C0}'..='\u{024F}' => Some(0),
        '\u{0370}'..='\u{03FF}' => Some(1),
        '\u{0400}'..='\u{04FF}' => Some(2),
        _ => None,
    };
    let mut seen = name.chars().filter_map(script);
    seen.next().is_some_and(|first| seen.any(|s| s != first))
}

/// 0-30 s, so a device's identities do not connect in the same second (ADR-014).
fn spread() -> Duration {
    Duration::from_millis(u64::from(getrandom::u32().unwrap_or(0) % 30_000))
}

impl Engine {
    /// Badge count. Group totals include muted channels, so count each feed once.
    pub fn unread(&self) -> u64 {
        let chats = self
            .data
            .contacts
            .iter()
            .filter(|c| !muted(c.muted_until))
            .map(|c| c.unread as u64);
        let channels = self
            .data
            .groups
            .iter()
            .filter(|g| !muted(g.muted_until))
            .flat_map(|g| {
                g.channel_unread
                    .iter()
                    .filter(|(id, _)| !g.channel_muted(id))
                    .map(|(_, n)| *n as u64)
            });
        chats.chain(channels).fold(0, u64::saturating_add)
    }

    /// A new identity, saved to `path`.
    pub fn setup(path: &Path, s: &Setup) -> Result<Box<Self>, String> {
        Self::setup_with_device(path, s, None)
    }

    /// A new identity on a device with a platform state wrapper (ADR-070).
    /// It still starts as portable version 1 until the ADR's backup rule
    /// allows migration.
    pub fn setup_with_device(
        path: &Path,
        s: &Setup,
        device: Option<Arc<dyn DeviceWrapper>>,
    ) -> Result<Box<Self>, String> {
        if !relay_url_ok(s.relay_url) {
            return Err(
                "relay URL must start with wss:// (ws:// only for localhost or .onion)".into(),
            );
        }
        if s.onion_url.is_some_and(|o| !onion_url_ok(o)) {
            return Err("onion URL looks like ws://xxxx.onion/".into());
        }
        if s.tor && s.onion_url.is_none() {
            return Err("Tor needs the relay's onion URL (or answer n)".into());
        }
        if s.tor && !cfg!(feature = "tor") {
            return Err("this build has no Tor support; answer n".into());
        }
        check_nickname(s.nickname).map_err(|_| "nickname: 1-64 bytes, no control characters")?;
        if let Some(why) = password::weakness(s.password, &[s.nickname]) {
            return Err(why);
        }
        let key = create_file_key(s.password.as_bytes(), KdfParams::DEFAULT)
            .map_err(|e| e.to_string())?;
        let data = Data {
            relay_url: s.relay_url.into(),
            onion_url: s.onion_url.map(Into::into),
            tor: s.tor,
            nickname: s.nickname.into(),
            news_seen: env!("CARGO_PKG_VERSION").into(),
            understands_resent: true,
            levels_handed: true,
            ..Data::default()
        };
        let mut engine = Self::open(
            Client::default(),
            key,
            data,
            path.to_owned(),
            device,
            None,
            true,
        )?;
        if !engine.persist() {
            return Err(engine.take_note());
        }
        Ok(engine)
    }

    /// Opens the state file. The duress password erases it first (ADR-003).
    pub fn unlock(path: &Path, password: &[u8]) -> Result<Unlocked, String> {
        Self::unlock_with_device(path, password, None)
    }

    /// Opens local state on a device with a platform wrapper (ADR-070).
    pub fn unlock_with_device(
        path: &Path,
        password: &[u8],
        device: Option<Arc<dyn DeviceWrapper>>,
    ) -> Result<Unlocked, String> {
        Self::load(path, password, device, true)
    }

    /// ADR-076. Open local state without starting relay connections.
    pub fn unlock_offline(path: &Path, password: &[u8]) -> Result<Unlocked, String> {
        Self::load(path, password, None, false)
    }

    fn load(
        path: &Path,
        password: &[u8],
        device: Option<Arc<dyn DeviceWrapper>>,
        online: bool,
    ) -> Result<Unlocked, String> {
        // Argon2 blocks the caller for ~1 s.
        match device_state::load_state(path, password, device.as_ref()) {
            // Erase first, say nothing.
            Err(device_state::StateOpenError::Core(CoreError::Duress)) => {
                wipe_state(path, device.as_ref());
                Ok(Unlocked::Wiped)
            }
            Err(device_state::StateOpenError::Core(CoreError::WrongPassword)) => {
                Err("wrong password".into())
            }
            Err(e) => Err(e.text()),
            Ok((core, key, app)) => {
                let data = Data::from_json(&app).map_err(|e| e.to_string())?;
                Self::open(
                    core,
                    key,
                    data,
                    path.to_owned(),
                    device,
                    Some(password),
                    online,
                )
                .map(Unlocked::Open)
            }
        }
    }

    fn open(
        core: Client,
        key: FileKey,
        mut data: Data,
        path: PathBuf,
        device: Option<Arc<dyn DeviceWrapper>>,
        password: Option<&[u8]>,
        online: bool,
    ) -> Result<Box<Self>, String> {
        let core = Arc::new(Mutex::new(core));
        let (events_tx, events) = mpsc::channel(256);
        let mut cores = vec![Arc::clone(&core)];
        for p in &mut data.profiles {
            let c = Client::import(&p.state).map_err(|e| e.to_string())?;
            p.state.zeroize();
            cores.push(Arc::new(Mutex::new(c)));
        }
        // Folders of earlier bridges, and of versions before ADR-015.
        data::prune_tor_dirs(&path, data.tor_generation);
        let happened = data::permission_warning(&path)
            .map(Happened::Notice)
            .into_iter()
            .collect();
        let settings = crate::settings::Settings::load(&crate::settings::path(&path));
        let (ai_results_tx, ai_results) = std::sync::mpsc::channel();
        let mut engine = Box::new(Self {
            core,
            key,
            device,
            data,
            cores,
            links: BTreeMap::new(),
            group_writes: BTreeMap::new(),
            admissions_resent: None,
            group_move_retries: BTreeMap::new(),
            group_read: BTreeSet::new(),
            group_subscribing: BTreeSet::new(),
            retiring: Vec::new(),
            events,
            events_tx,
            connected: false,
            update: None,
            open: None,
            open_group: None,
            open_channel: GroupFeed::default(),
            receipts: settings.receipts,
            read_receipts: settings.read_receipts,
            status_on: settings.status,
            ai_setting: settings.ai_contacts,
            happened,
            path,
            leaving: None,
            gone: false,
            spooling: Weak::new(),
            chunk_budget: (FILE_BURST, Instant::now()),
            large_budget: (large::LARGE_BURST, Instant::now()),
            slow_part_at: Instant::now(),
            unsaved: Vec::new(),
            restarts: Vec::new(),
            reshared: Vec::new(),
            held: None,
            chunks: BTreeMap::new(),
            parts_out: BTreeMap::new(),
            acks_out: BTreeMap::new(),
            status_out: BTreeMap::new(),
            observing: false,
            saves: 0,
            saved_at: Instant::now(),
            save_failed: false,
            #[cfg(test)]
            broken_disk: false,
            #[cfg(test)]
            memory_only: false,
            heartbeat: None,
            unreachable: BTreeSet::new(),
            reclaim: None,
            claiming: BTreeSet::new(),
            ai_results,
            ai_results_tx,
            ai_in_flight: BTreeMap::new(),
            ai_cancel: BTreeMap::new(),
            ai_generations: BTreeMap::new(),
            ai_pending: BTreeMap::new(),
            ai_payloads: BTreeMap::new(),
            ai_finished: 0,
        });
        // ADR-030: states from before it held members like peers.
        let peers: BTreeSet<Ed25519Key> = engine.data.contacts.iter().map(|c| c.key).collect();
        for slot in 0..engine.cores.len() {
            engine.core_at(slot).mark_members(|k| peers.contains(k));
        }
        let mut ai_outbox = false;
        for c in &mut engine.data.contacts {
            if c.ai {
                // Edits to an AI chat never go anywhere: their text must not
                // linger (Codex review 2026-12-05, 7).
                ai_outbox |= !c.outbox.is_empty();
                c.outbox.clear();
                for m in &mut c.messages {
                    if m.mine && m.file.is_some() && m.status == Status::Queued {
                        m.status = Status::Failed("attachment is gone after restart".into());
                    }
                }
            }
        }
        engine.data.refresh_packs();
        for pack in &engine.data.emoji_packs {
            if !crate::emoji::pack_valid(pack) {
                let name: String = clean(&pack.name).chars().take(32).collect();
                engine.happened.push(Happened::Notice(format!(
                    "emoji pack \"{name}\" is invalid and is not drawn; open emoji pack settings to delete it"
                )));
            }
        }
        engine.drop_unproven_devices();
        engine.ensure_notes();
        engine.redraw_status_waits();
        engine.requeue_unheard_packs();
        Labels::requeue_unheard(&mut engine);
        Channels::requeue_unheard(&mut engine);
        engine.requeue_unheard_rules();
        // ADR-051 amendment 1, addition: late answers kept before it.
        if engine.data.redact_secrets() | ai_outbox {
            engine.persist();
        }
        if online {
            engine.start_links(true)?;
        }
        // ADR-070: a backed-up, restored or linked Android state becomes
        // device-bound here, with the password in hand for a fresh DEK
        // (amendment 1). Failure leaves portable version 1 for a later unlock.
        if let Some(password) = password {
            engine.migrate_device_if_ready(password);
        }
        Ok(engine)
    }

    /// The main identity's state.
    pub fn core(&self) -> MutexGuard<'_, Client> {
        self.core.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn core_at(&self, slot: usize) -> MutexGuard<'_, Client> {
        self.cores[slot]
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub fn me(&self) -> Ed25519Key {
        self.core().identity().ed25519
    }

    /// Our key as this contact knows it (ADR-014).
    pub fn me_for(&self, c: &Contact) -> Ed25519Key {
        c.profile.unwrap_or_else(|| self.me())
    }

    /// The incognito identity this contact talks to, if any.
    pub fn profile_of(&self, c: &Contact) -> Option<&data::Profile> {
        let key = c.profile?;
        self.data.profiles.iter().find(|p| p.key == key)
    }

    /// The slot of the identity that talks to `contact`. `None` if its
    /// incognito identity is gone: never fall back to the main one, which
    /// would tie the two together.
    fn slot_for(&self, contact: &Ed25519Key) -> Option<usize> {
        let i = self.index(contact)?;
        // ADR-046: Notes is no one's contact, so nothing on the wire for it:
        // no queue, no keys, no session.
        if self.data.contacts[i].notes || self.data.contacts[i].ai {
            return None;
        }
        match self.data.contacts[i].profile {
            None => Some(0),
            Some(key) => self.slot_of(&key),
        }
    }

    /// The slot of our identity `key`.
    fn slot_of(&self, key: &Ed25519Key) -> Option<usize> {
        if *key == self.me() {
            return Some(0);
        }
        let n = self.data.profiles.iter().position(|p| p.key == *key)?;
        Some(n + 1)
    }

    fn key_of(&self, slot: usize) -> Ed25519Key {
        self.core_at(slot).identity().ed25519
    }

    pub fn is_request(&self, contact: &Ed25519Key) -> bool {
        self.slot_for(contact)
            .is_some_and(|s| self.core_at(s).is_request(contact) == Some(true))
    }

    /// ADR-023: a contact from before anonymous queues, with no address
    /// either way. Only a new invite brings them back.
    pub fn needs_invite(&self, c: &Contact) -> bool {
        !c.notes
            && !c.ai
            && c.mine.is_none()
            && c.theirs.is_none()
            && c.their_invite.is_none()
            && !c.left
            && !self.is_request(&c.key)
    }

    fn nickname_at(&self, slot: usize) -> String {
        match slot {
            0 => self.data.nickname.clone(),
            n => self.data.profiles[n - 1].nickname.clone(),
        }
    }

    /// Our home relay: where our own queues are.
    fn home(&self) -> String {
        self.data.relay_url.clone()
    }

    fn invite_queue(&self, slot: usize) -> Option<&Queue> {
        match slot {
            0 => self.data.invite_queue.as_ref(),
            n => self.data.profiles[n - 1].invite_queue.as_ref(),
        }
    }

    fn invite_queue_mut(&mut self, slot: usize) -> &mut Option<Queue> {
        match slot {
            0 => &mut self.data.invite_queue,
            n => &mut self.data.profiles[n - 1].invite_queue,
        }
    }

    /// Where to write to contact `i`: their queue, or until we know it, their invite queue.
    fn out_addr(&self, i: usize) -> Option<&Addr> {
        let c = &self.data.contacts[i];
        c.theirs.as_ref().or(c.their_invite.as_ref())
    }

    /// Contact `i` reads a queue of ours: accepted, and not blocked or gone.
    fn wants_queue(&self, i: usize) -> bool {
        let c = &self.data.contacts[i];
        !c.blocked && !c.left && !self.is_request(&c.key) && self.slot_for(&c.key).is_some()
    }

    /// Whose link `who`'s queue uses: its own, or with `shared_link` its
    /// identity's (ADR-023, section 7). Identities never share one (ADR-014).
    fn link_who(&self, who: &Ed25519Key) -> Ed25519Key {
        if !self.data.shared_link || self.slot_of(who).is_some() {
            return *who;
        }
        self.slot_for(who).map_or(*who, |s| self.key_of(s))
    }

    /// Our identities and contacts whose queues use `link`.
    fn owners(&self, link: &Link) -> Vec<Ed25519Key> {
        let ids = (0..self.cores.len()).map(|s| self.key_of(s));
        let contacts = self.data.contacts.iter().map(|c| c.key);
        ids.chain(contacts)
            .filter(|k| self.link_who(k) == link.who)
            .collect()
    }

    /// Starts every link that should run and stops the rest (ADR-023,
    /// section 7): one per identity for its invite queue, one per contact
    /// on our relay (or the identity's, shared), and one more for a contact
    /// whose queue is elsewhere.
    fn sync_links(&mut self) -> Result<(), String> {
        self.start_links(false)
    }

    /// `spread`: at unlock, links come up over 0-30 s rather than at once
    /// (ADR-014); a link the user just asked for comes at once.
    fn start_links(&mut self, spread_out: bool) -> Result<(), String> {
        let home = self.home();
        let mut want: BTreeMap<Link, Option<String>> = BTreeMap::new();
        for slot in 0..self.cores.len() {
            let link = Link {
                who: self.key_of(slot),
                relay: home.clone(),
            };
            want.insert(link, self.data.onion_url.clone());
        }
        for i in 0..self.data.contacts.len() {
            if !self.wants_queue(i) {
                continue;
            }
            let who = self.link_who(&self.data.contacts[i].key);
            want.insert(
                Link {
                    who,
                    relay: home.clone(),
                },
                self.data.onion_url.clone(),
            );
            let c = &self.data.contacts[i];
            let elsewhere = self.out_addr(i).into_iter().chain(
                // ADR-028: their other devices', and ours, may read elsewhere.
                c.device_addrs.iter().chain(&c.siblings).map(|(_, a)| a),
            );
            for a in elsewhere.filter(|a| !same_url(&a.relay_url, &home)) {
                let link = Link {
                    who,
                    relay: a.relay_url.clone(),
                };
                want.insert(link, a.onion_url.clone());
            }
        }
        want.extend(self.group_links());
        want.extend(self.join_links());
        self.links.retain(|l, _| want.contains_key(l));
        // Review 2026-11c, finding 3: an address that cannot be dialled (from a
        // peer, or with Tor on and no onion) skips its link; it must never
        // stop the rest from starting, nor the state from opening.
        let mut failed = BTreeSet::new();
        for (link, onion) in want {
            if self.links.contains_key(&link) {
                continue;
            }
            let (data, path, tx) = (&self.data, &self.path, &self.events_tx);
            // The main identity at once; the others spread out (ADR-014),
            // under Tor only: directly they share an IP anyway (ADR-038).
            let delay = match spread_out && self.data.tor && link.who != self.me() {
                true => spread(),
                false => Duration::ZERO,
            };
            let live = match start(&link, onion.as_deref(), data, path, tx, delay) {
                Ok(live) => live,
                Err(why) => {
                    failed.insert(why);
                    continue;
                }
            };
            // Events carry only the link, so an old link still deleting a
            // queue would take the new one's for its own. The new one sends
            // the deletion instead (sending it twice is harmless).
            if let Some(r) = self.retiring.iter().position(|(l, ..)| *l == link) {
                let (.., frame) = self.retiring.remove(r);
                let _ = live.relay.send(frame);
            }
            self.links.insert(link, live);
        }
        // Said once per reason, not at every new link.
        for why in failed
            .difference(&self.unreachable)
            .cloned()
            .collect::<Vec<_>>()
        {
            self.note(format!("a relay cannot be reached: {why}"));
        }
        self.unreachable = failed;
        Ok(())
    }

    /// The link `who`'s traffic to `relay` goes on.
    fn live(&self, who: &Ed25519Key, relay: &str) -> Option<&Live> {
        self.links.get(&Link {
            who: self.link_who(who),
            relay: relay.to_owned(),
        })
    }

    fn live_mut(&mut self, who: &Ed25519Key, relay: &str) -> Option<&mut Live> {
        let who = self.link_who(who);
        self.links.get_mut(&Link {
            who,
            relay: relay.to_owned(),
        })
    }

    /// Sends on the link of `who` to our relay.
    fn send_home(&self, who: &Ed25519Key, frame: ClientFrame) {
        if let Some(l) = self.live(who, &self.home()) {
            let _ = l.relay.send(frame);
        }
    }

    /// Asks for a queue for `who` (an identity or a contact) if it has none
    /// and none is on the way; the link's `Connected` asks otherwise.
    fn ensure_queue(&mut self, who: Ed25519Key) {
        if self.queue_of(&who).is_some() {
            return;
        }
        let home = self.home();
        if let Some(l) = self.live_mut(&who, &home)
            && l.connected
            && !l.creating.contains(&who)
            && !l.refused.contains(&who)
        {
            l.creating.push(who);
            let _ = l.relay.send(ask_queue(l.create_wait, l.tor, l.version));
        }
    }

    fn subscribe(&mut self, who: Ed25519Key, q: &Queue) {
        let home = self.home();
        if let Some(l) = self.live_mut(&who, &home) {
            l.subscribing.push(q.recv_id);
            let _ = l.relay.send(ClientFrame::Subscribe {
                recv_id: q.recv_id,
                token: q.token,
            });
        }
        // The relay may have lost it, or this is a restored backup.
        if self.push_mut(&who).is_some_and(|p| p.is_some()) {
            self.tell_push(&who);
        }
    }

    /// A one-time invite: a fresh code that works for one request (ADR-013).
    pub fn invite(&mut self) -> Result<String, String> {
        let code = new_code();
        let invite = self.invite_with(0, code)?;
        let once = &mut self.data.invites.once;
        once.push(code);
        if once.len() > MAX_ONE_TIME_CODES {
            once.remove(0);
        }
        self.persist();
        Ok(invite)
    }

    /// The reusable invite; `renew` replaces it and stops the old one.
    pub fn public_invite(&mut self, renew: bool) -> Result<String, String> {
        let code = match self.data.invites.public {
            Some(code) if !renew => code,
            _ => new_code(),
        };
        let invite = self.invite_with(0, code)?;
        if self.data.invites.public != Some(code) {
            self.data.invites.public = Some(code);
            self.persist();
        }
        Ok(invite)
    }

    /// An invite of a new identity of its own, for one contact (ADR-014).
    /// An empty `nickname` picks two random words. It comes as
    /// `Happened::Invite` once the identity has its invite queue (ADR-023).
    pub fn incognito_invite(&mut self, nickname: &str) -> Result<(), String> {
        self.room_for_waiting();
        self.new_profile(nickname, Some(new_code()))?;
        self.persist();
        Ok(())
    }

    /// Incognito identities whose invite nobody used yet, oldest first.
    fn waiting(&self) -> Vec<Ed25519Key> {
        let p = self.data.profiles.iter();
        p.filter(|p| p.code.is_some()).map(|p| p.key).collect()
    }

    /// The UnifiedPush endpoint of `who`'s queue: an identity's invite queue
    /// or a contact's queue, each its own (ADR-012, ADR-023).
    fn push_mut(&mut self, who: &Ed25519Key) -> Option<&mut Option<String>> {
        if let Some(slot) = self.slot_of(who) {
            return Some(match slot {
                0 => &mut self.data.push,
                n => &mut self.data.profiles[n - 1].push,
            });
        }
        let i = self.index(who)?;
        Some(&mut self.data.contacts[i].push)
    }

    /// The queue `who` reads: an identity's invite queue or our queue for a contact.
    fn queue_of(&self, who: &Ed25519Key) -> Option<&Queue> {
        match self.slot_of(who) {
            Some(slot) => self.invite_queue(slot),
            None => self.data.contacts[self.index(who)?].mine.as_ref(),
        }
    }

    /// Whose queue `recv_id` is.
    fn owner_of(&self, recv_id: &QueueId) -> Option<Ed25519Key> {
        let is = |q: Option<&Queue>| q.is_some_and(|q| q.recv_id == *recv_id);
        if let Some(slot) = (0..self.cores.len()).find(|&s| is(self.invite_queue(s))) {
            return Some(self.key_of(slot));
        }
        let c = self.data.contacts.iter().find(|c| is(c.mine.as_ref()))?;
        Some(c.key)
    }

    /// Identity `slot`'s fallback key state (ADR-002, ADR-019): published at
    /// all, when the previous key was rotated out, when the current one was made.
    fn fallback_mut(&mut self, slot: usize) -> (&mut bool, &mut Option<u64>, &mut Option<u64>) {
        match slot {
            0 => (
                &mut self.data.fallback_published,
                &mut self.data.old_fallback_since,
                &mut self.data.fallback_since,
            ),
            n => {
                let p = &mut self.data.profiles[n - 1];
                (
                    &mut p.fallback_published,
                    &mut p.old_fallback_since,
                    &mut p.fallback_since,
                )
            }
        }
    }

    /// Tops up identity `slot`'s one-time keys on its invite queue and
    /// replaces its fallback key when due, given what the relay says it has
    /// (ADR-002, ADR-019).
    fn publish_keys(&mut self, slot: usize, one_time_left: usize, fallback_used: bool) {
        let Some(q) = self.invite_queue(slot).cloned() else {
            return;
        };
        let (published, since, made) = {
            let (p, s, m) = self.fallback_mut(slot);
            (*p, *s, *m)
        };
        // ADR-002: a used fallback key is replaced, and the one before
        // it kept until nothing sent to it can still be queued.
        // vodozemac keeps only one previous key, so no new rotation
        // while one is waiting: claims alone (the relay reports every
        // one) must not push out a key a new contact may have used.
        // An empty relay (first run, or it lost its database) has no
        // fallback key either.
        // ADR-019: a key past its age counts as used; the relay's word is
        // not needed for that.
        let aged = made.is_none_or(|at| now() >= at + FALLBACK_MAX_AGE);
        let used = fallback_used || one_time_left == 0 || aged;
        let rotate = !published || (used && since.is_none());
        let keys = self.core_at(slot).prekeys(one_time_left, rotate);
        if !keys.one_time.is_empty() || keys.fallback.is_some() {
            let (p, s, m) = self.fallback_mut(slot);
            *p = true;
            if rotate {
                *m = Some(now());
                if published {
                    *s = Some(now());
                }
            }
            self.persist();
            let who = self.key_of(slot);
            self.send_home(
                &who,
                ClientFrame::PublishKeys {
                    recv_id: q.recv_id,
                    token: q.token,
                    one_time: keys.one_time,
                    fallback: keys.fallback,
                },
            );
            // An incognito invite asked for earlier: handed out once its
            // keys are on their way, so whoever takes it finds one.
            if slot > 0
                && !published
                && let Some(code) = self.data.profiles[slot - 1].code
                && let Ok(invite) = self.invite_with(slot, code)
                // ADR-045: made for an introduction, it goes to the introducer.
                && !self.grant_waiting(slot)
            {
                self.happened.push(Happened::Invite(invite));
            }
        }
    }

    /// Keeps `CONTACT_KEYS` one-time keys on our queue for contact `i`, so
    /// they can start a new session (ADR-023, amendment).
    fn top_up_contact_keys(&mut self, i: usize, left: u32) {
        let c = &self.data.contacts[i];
        let (Some(q), Some(slot)) = (c.mine.clone(), self.slot_for(&c.key)) else {
            return;
        };
        if left >= CONTACT_KEYS {
            return;
        }
        let one_time = self
            .core_at(slot)
            .one_time_keys((CONTACT_KEYS - left) as usize);
        self.persist();
        let who = self.data.contacts[i].key;
        self.send_home(
            &who,
            ClientFrame::PublishKeys {
                recv_id: q.recv_id,
                token: q.token,
                one_time,
                fallback: None,
            },
        );
    }

    /// Whether `who`'s link to our relay is up.
    fn link_up(&self, who: &Ed25519Key) -> bool {
        self.live(who, &self.home()).is_some_and(|l| l.connected)
    }

    /// ADR-019: the age check must not wait for a `KeyCount`, which the relay
    /// chooses to send. Only while connected, so the new key reaches the relay.
    fn rotate_aged_fallbacks(&mut self) {
        for slot in 0..self.cores.len() {
            let (published, since, made) = {
                let (p, s, m) = self.fallback_mut(slot);
                (*p, *s, *m)
            };
            let aged = made.is_none_or(|at| now() >= at + FALLBACK_MAX_AGE);
            if published && since.is_none() && aged && self.link_up(&self.key_of(slot)) {
                // "Plenty of one-time keys left": this is about the fallback key only.
                self.publish_keys(slot, usize::MAX, false);
            }
        }
    }

    /// A new incognito identity, connecting; its slot.
    fn new_profile(&mut self, nickname: &str, code: Option<InviteCode>) -> Result<usize, String> {
        let nickname = match nickname.trim() {
            "" => password::words(2).to_string(),
            n => n.to_string(),
        };
        check_nickname(&nickname).map_err(|_| "nickname: 1-64 bytes, no control characters")?;
        let core = Client::default();
        let key = core.identity().ed25519;
        self.data.profiles.push(data::Profile {
            key,
            nickname,
            code,
            ..Default::default()
        });
        self.cores.push(Arc::new(Mutex::new(core)));
        if let Err(e) = self.sync_links() {
            self.data.profiles.pop();
            self.cores.pop();
            return Err(e);
        }
        Ok(self.cores.len() - 1)
    }

    /// Deletes queue `q` of `who` on the relay; the link stays until it
    /// says so, or for `RETIRE_TIMEOUT`.
    fn delete_queue(&mut self, who: &Ed25519Key, q: &Queue) {
        let frame = ClientFrame::DeleteQueue {
            recv_id: q.recv_id,
            token: q.token,
        };
        // A shared link stays: it carries other queues too.
        if self.link_who(who) != *who {
            if let Some(l) = self.live(who, &q.relay_url) {
                let _ = l.relay.send(frame);
            }
            return;
        }
        let link = Link {
            who: *who,
            relay: q.relay_url.clone(),
        };
        if let Some(live) = self.links.remove(&link) {
            let _ = live.relay.send(frame.clone());
            self.retiring
                .push((link, live, Instant::now() + RETIRE_TIMEOUT, frame));
        }
    }

    /// Deletes incognito identity `key`'s invite queue and erases it here.
    fn retire(&mut self, key: &Ed25519Key) {
        let Some(slot) = self.slot_of(key).filter(|&s| s > 0) else {
            return;
        };
        if let Some(q) = self.invite_queue(slot).cloned() {
            self.delete_queue(key, &q);
        }
        self.cores.remove(slot);
        self.data.profiles.remove(slot - 1);
        let _ = self.sync_links();
    }

    /// Every one-time invite handed out so far stops working, incognito ones too.
    pub fn revoke_invites(&mut self) -> usize {
        let mut n = std::mem::take(&mut self.data.invites.once).len();
        let waiting = self.waiting();
        for key in &waiting {
            self.retire(key);
        }
        n += waiting.len();
        self.persist();
        n
    }

    fn invite_with(&self, slot: usize, code: InviteCode) -> Result<String, String> {
        Ok(self.invite_at(slot, code)?.encode())
    }

    fn invite_at(&self, slot: usize, code: InviteCode) -> Result<Invite, String> {
        let q = self
            .invite_queue(slot)
            .ok_or("not connected to the relay yet; try again in a moment")?;
        Ok(Invite {
            version: INVITE_VERSION,
            relay_url: q.relay_url.clone(),
            onion_url: q.onion_url.clone(),
            identity: self.core_at(slot).identity(),
            queue: q.send_id,
            code,
        })
    }

    pub fn index(&self, key: &Ed25519Key) -> Option<usize> {
        self.data.contacts.iter().position(|c| c.key == *key)
    }

    fn note(&mut self, text: impl Into<String>) {
        self.happened.push(Happened::Note(text.into()));
    }

    /// The last note, for callers that report it as their own error.
    fn take_note(&mut self) -> String {
        match self.happened.pop() {
            Some(Happened::Note(n)) => n,
            _ => String::new(),
        }
    }

    /// The whole state sealed under `key`, ready to write.
    pub(crate) fn sealed(&self, key: &FileKey) -> Result<Vec<u8>, String> {
        let states = self
            .cores
            .iter()
            .skip(1)
            .map(|c| c.lock().unwrap_or_else(PoisonError::into_inner).export())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let app = self.data.to_json(&states).map_err(|e| e.to_string())?;
        self.core().save(key, &app).map_err(|e| e.to_string())
    }

    /// Must run after every change to the ratchet or the data.
    pub fn persist(&mut self) -> bool {
        if self.gone {
            return false;
        }
        #[cfg(test)]
        if self.broken_disk {
            self.note("SAVE FAILED: test disk".to_string());
            self.save_failed = true;
            return false;
        }
        #[cfg(test)]
        if self.memory_only {
            self.saves += 1;
            self.saved_at = Instant::now();
            self.release_acks();
            return true;
        }
        let saved = self
            .sealed(&self.key)
            .and_then(|bytes| data::write_atomic(&self.path, &bytes).map_err(|e| e.to_string()));
        self.save_failed = saved.is_err();
        match &saved {
            Err(e) => self.note(format!("SAVE FAILED: {e}")),
            Ok(()) => {
                self.saves += 1;
                self.saved_at = Instant::now();
                self.release_acks();
            }
        }
        saved.is_ok()
    }

    fn system(&mut self, i: usize, text: impl Into<String>) {
        self.data.contacts[i].messages.push(Msg {
            mine: false,
            text: text.into(),
            at: now(),
            expires_at: None,
            status: Status::System,
            file: None,
            poll: None,
            event: None,
            unfetched: false,
            once: None,
            ..Default::default()
        });
    }

    /// Encrypts, saves the advanced ratchet, then hands the envelope to the transport.
    /// An unsaved ratchet must never go on the wire: a restart would replay it.
    fn transmit(&mut self, key: &Ed25519Key, body: Body) -> Result<u64, String> {
        let slot = self.slot_for(key).ok_or(MISSING_PROFILE)?;
        let i = self.index(key).ok_or(MISSING_PROFILE)?;
        let to = self.out_addr(i).cloned().ok_or(NEEDS_INVITE)?;
        let envelope = self
            .core_at(slot)
            .encrypt(key, body)
            .map_err(|e| e.to_string())?;
        let next = &mut self.data.contacts[i].next_client_id;
        let client_id = *next;
        *next += 1;
        let frame = ClientFrame::Send {
            client_id,
            send_id: to.send_id,
            envelope,
        };
        if let Some(held) = &mut self.held {
            held.push((*key, to.relay_url, frame));
            return Ok(client_id);
        }
        if !self.persist() {
            return Err(self.take_note());
        }
        self.live(key, &to.relay_url)
            .ok_or("relay link closed")?
            .relay
            .send(frame)
            .map_err(|_| "relay link closed")?;
        Ok(client_id)
    }

    /// Saves once for the frames held while `send_chunks` ran, then sends
    /// them; if the save fails, none goes and their documents stop.
    fn release_held(&mut self, save: bool) {
        let held = self.held.take().unwrap_or_default();
        if !save && held.is_empty() {
            return;
        }
        if self.persist() {
            for (key, relay, frame) in held {
                if let Some(l) = self.live(&key, &relay) {
                    let _ = l.relay.send(frame);
                }
            }
            return;
        }
        let why = self.take_note();
        for (_, _, frame) in held {
            let ClientFrame::Send { client_id, .. } = frame else {
                continue;
            };
            self.parts_out.remove(&client_id);
            self.acks_out.remove(&client_id);
            if let Some((key, file)) = self.chunks.remove(&client_id) {
                self.file_failed(&key, file, why.clone());
            }
            self.set_status(client_id, Status::Failed(why.clone()));
        }
    }

    /// Asks their relay for a key to start a session with contact `key`.
    fn claim(&mut self, key: Ed25519Key) {
        let Some(to) = self.index(&key).and_then(|i| self.out_addr(i)).cloned() else {
            return;
        };
        if let Some(l) = self.live(&key, &to.relay_url) {
            let _ = l.relay.send(ClientFrame::ClaimKey {
                send_id: to.send_id,
            });
        }
    }

    fn has_session(&self, key: &Ed25519Key) -> bool {
        self.slot_for(key)
            .is_some_and(|s| self.core_at(s).has_session(key))
    }

    /// Sends what we owe contact `i`, in this order (protocol.md, section 9):
    /// our request, our queue's address, our acceptance, then queued messages.
    fn flush(&mut self, i: usize) {
        let key = self.data.contacts[i].key;
        let Some(slot) = self.slot_for(&key) else {
            return self.note(MISSING_PROFILE);
        };
        if self.out_addr(i).is_none() || !self.has_session(&key) {
            return;
        }
        if self.data.contacts[i].request_pending {
            let (identity, nickname) = (self.core_at(slot).identity(), self.nickname_at(slot));
            let note = String::new();
            let body = match self.data.contacts[i].invite_code {
                // ADR-028: our answer to a new device's link code.
                Some(code) if self.data.contacts[i].own => Body::DeviceLink { code, identity },
                Some(code) => Body::ContactRequestV2 {
                    identity,
                    nickname,
                    note,
                    code,
                },
                None => Body::ContactRequest {
                    identity,
                    nickname,
                    note,
                },
            };
            match self.transmit(&key, body) {
                Ok(_) => self.data.contacts[i].request_pending = false,
                Err(e) => return self.note(e),
            }
        }
        // A linked device's queue reaches the contact in `Devices` below: a
        // `QueueOffer` would move where they write to the whole identity.
        if self.data.contacts[i].offer_pending && !self.is_primary() && !self.data.contacts[i].own {
            self.data.contacts[i].offer_pending = false;
        }
        if self.data.contacts[i].offer_pending
            && let Some(addr) = self.data.contacts[i].mine.as_ref().map(Queue::addr)
        {
            let body = Body::QueueOffer {
                relay_url: addr.relay_url,
                onion_url: addr.onion_url,
                send_id: addr.send_id,
            };
            match self.transmit(&key, body) {
                Ok(_) => self.data.contacts[i].offer_pending = false,
                Err(e) => return self.note(e),
            }
        }
        // They must know where to answer before they learn they may.
        let c = &self.data.contacts[i];
        if c.mine.is_none() || c.offer_pending {
            self.persist();
            return;
        }
        // ADR-028: this device, to the contact and to our other devices.
        if let Err(e) = self.tell_devices(i) {
            return self.note(e);
        }
        // ADR-028: a contact made after our devices were linked reaches them too.
        self.hand_to_devices(i);
        if self.data.contacts[i].accept_pending {
            let body = Body::ContactAccept {
                nickname: self.nickname_at(slot),
            };
            match self.transmit(&key, body) {
                Ok(_) => self.data.contacts[i].accept_pending = false,
                Err(e) => return self.note(e),
            }
        }
        // ADR-025: once, before anything that could use it.
        if self.owes_understands(i) {
            let body = Body::Understands {
                level: proto::UNDERSTANDS,
            };
            match self.transmit(&key, body) {
                Ok(_) => self.data.contacts[i].told = proto::UNDERSTANDS,
                Err(e) => return self.note(e),
            }
        }
        // ADR-068: a changed status rides with whatever else goes now.
        let c = &self.data.contacts[i];
        let busy = !c.receipts.delivered.is_empty()
            || !c.receipts.read.is_empty()
            || !c.outbox.is_empty()
            || c.messages.iter().any(|m| m.status == Status::Queued);
        self.send_status(i, busy);
        // ADR-041: what we gathered goes first, so the relay sees one burst.
        self.send_receipts(i);
        let rich = self.data.contacts[i].understands >= RICH_LEVEL;
        for m in 0..self.data.contacts[i].messages.len() {
            let msg = &self.data.contacts[i].messages[m];
            if msg.status != Status::Queued || msg.file.is_some() {
                continue;
            }
            // ADR-077: never as plain text to an app that cannot keep it once.
            if msg.once.is_some() && self.data.contacts[i].understands < proto::ONCE_LEVEL {
                self.data.contacts[i].messages[m].status = Status::Failed(ONCE_OLDER.into());
                continue;
            }
            // The timer it was written with, not the chat's now: the two copies
            // disappear after the same time even if it waited in the queue.
            let expires_in = msg
                .expires_at
                .map(|end| u32::try_from(end.saturating_sub(msg.at)).unwrap_or(u32::MAX));
            let body = match msg.id {
                Some(id) if rich => msg.message_body(id, expires_in),
                _ => Body::Text {
                    sent_at: msg.at,
                    expires_in,
                    text: msg.text.clone(),
                },
            };
            self.data.contacts[i].messages[m].status = match self.transmit_all(&key, body) {
                Ok(id) => Status::Sending(id),
                Err(e) => Status::Failed(e),
            };
        }
        // ADR-028: what waits for single devices of theirs.
        self.flush_devices(i);
        // Edits, deletes and reactions, in the order they were made.
        while let Some(body) = self.data.contacts[i].outbox.first().cloned() {
            match self.transmit_all(&key, body) {
                Ok(_) => drop(self.data.contacts[i].outbox.remove(0)),
                Err(e) => return self.note(e),
            }
        }
        self.persist();
        self.send_chunks();
    }

    /// Contact `i` has not heard what we read (ADR-025), and may: never a
    /// stranger whose request is not accepted.
    fn owes_understands(&self, i: usize) -> bool {
        let c = &self.data.contacts[i];
        c.told < proto::UNDERSTANDS && !c.left && !c.blocked && !self.is_request(&c.key)
    }

    /// Something to send to contact `i`: flush with a session, claim a key without.
    fn deliver(&mut self, i: usize) {
        if self.data.contacts[i].notes {
            return self.flush_notes(i);
        }
        if self.data.contacts[i].ai {
            return self.start_ai(i);
        }
        let key = self.data.contacts[i].key;
        match self.has_session(&key) {
            true => self.flush(i),
            false => self.claim(key),
        }
    }

    /// One relay event on `link`.
    pub fn on_relay(&mut self, event: RelayEvent) {
        self.relay_event(event, &mut |_, _| {});
    }

    /// ADR-032: a saved original text from the authenticated direct sender.
    /// ADR-053: such a text is saved at once, so the observer hears it as soon.
    pub fn on_relay_observing_direct_text(
        &mut self,
        event: RelayEvent,
        observe: &mut dyn FnMut(Ed25519Key, &str),
    ) {
        self.observing = true;
        self.relay_event(event, observe);
        self.observing = false;
    }

    fn relay_event(&mut self, event: RelayEvent, observe: &mut dyn FnMut(Ed25519Key, &str)) {
        let before = self.happened.len();
        self.on_relay_event(event, observe);
        self.quiet_muted(before);
    }

    /// A muted chat still counts unread, without a sound or a notification;
    /// a stranger's request is never muted. A group mute is applied where
    /// each row is accepted, because one relay event can accept a batch;
    /// mention exceptions are decided with that row (PLAN Q3, ADR-072). Our
    /// "do not disturb" (ADR-068) mutes every chat but those marked to
    /// notify, and every group. From `before` on.
    fn quiet_muted(&mut self, before: usize) {
        let dnd = self.dnd();
        let data = &self.data;
        let mut n = 0;
        self.happened.retain(|h| {
            n += 1;
            n <= before
                || match h {
                    // ADR-068: "do not disturb" mutes every chat but the
                    // ones marked to notify, and every group, mentions too.
                    Happened::Alert {
                        key,
                        request: false,
                    } => !data
                        .contacts
                        .iter()
                        .any(|c| c.key == *key && (muted(c.muted_until) || (dnd && !c.dnd_notify))),
                    Happened::GroupAlert { .. } => !dnd,
                    _ => true,
                }
        });
    }

    fn on_relay_event(
        &mut self,
        (link, ev): RelayEvent,
        observe: &mut dyn FnMut(Ed25519Key, &str),
    ) {
        if let Some(r) = self.retiring.iter().position(|(l, ..)| *l == link) {
            // Gone from the relay, or at least from here.
            if matches!(
                ev,
                Event::Frame(ServerFrame::QueueDeleted { .. }) | Event::Disconnected
            ) {
                self.retiring.remove(r);
            }
            return;
        }
        let Some(live) = self.links.get_mut(&link) else {
            return;
        };
        let who = link.who;
        let home = same_url(&link.relay, &self.data.relay_url);
        match ev {
            Event::RelayVersion(v) => {
                live.version = parse_version(&v);
                let ours = parse_version(env!("CARGO_PKG_VERSION"));
                self.update = (parse_version(&v) > ours).then_some(v);
            }
            Event::Connected => {
                live.connected = true;
                // ADR-030 amendment 1: down longer than the relay keeps messages.
                let now = now();
                let ttl = proto::QUEUE_TTL_DAYS * 86_400;
                if let Some(&last) = self.data.synced_at.get(&link.relay)
                    && now.saturating_sub(last) > ttl
                {
                    self.data.away = Some((last, now));
                }
                self.data.synced_at.insert(link.relay.clone(), now);
                let Some(live) = self.links.get_mut(&link) else {
                    return;
                };
                live.creating.clear();
                if who == self.me() {
                    self.connected = true;
                }
                for owner in self.owners(&link) {
                    let contact = self.index(&owner);
                    if home {
                        match self.queue_of(&owner).cloned() {
                            Some(q) => self.subscribe(owner, &q),
                            None if contact.is_none_or(|i| self.wants_queue(i)) => {
                                self.ensure_queue(owner);
                            }
                            None => {}
                        }
                    }
                    // Sends go on the link to their relay, which may be this one.
                    if let Some(i) = contact
                        && self
                            .out_addr(i)
                            .is_some_and(|a| same_url(&a.relay_url, &link.relay))
                    {
                        let c = &self.data.contacts[i];
                        let owed = c.request_pending
                            || c.offer_pending
                            || c.accept_pending
                            || !c.outbox.is_empty()
                            || c.messages.iter().any(|m| m.status == Status::Queued);
                        let owed = owed || self.owes_understands(i);
                        // ADR-028, amendment of 2026-11-26: a contact our devices await.
                        let owed =
                            owed || (!c.handed && self.is_primary() && self.data.devices.is_some());
                        if owed {
                            self.deliver(i);
                        }
                        self.resume_large(i);
                    }
                }
                if let Some(g) = self.group_of_link(&link) {
                    self.group_connected(g);
                }
                if self.join_of_link(&link) {
                    self.join_connected(&link);
                }
            }
            Event::Disconnected => {
                live.connected = false;
                live.subscribing.clear();
                if who == self.me() {
                    self.connected = false;
                }
                if let Some(g) = self.group_of_link(&link) {
                    self.data.groups[g].poll_outbox_id = None;
                }
            }
            Event::Frame(frame) => self.on_frame(&link, frame, observe),
        }
    }

    fn on_frame(
        &mut self,
        link: &Link,
        frame: ServerFrame,
        observe: &mut dyn FnMut(Ed25519Key, &str),
    ) {
        if let Some(g) = self.group_of_link(link) {
            return self.on_group_frame(g, frame);
        }
        if self.join_of_link(link) {
            return self.on_join_frame(link, frame);
        }
        // ADR-078: an admission's answer, accepted or refused by the relay.
        let answer = match &frame {
            ServerFrame::Accepted { client_id } => Some((*client_id, None)),
            ServerFrame::Error {
                client_id: Some(client_id),
                code,
            } => Some((*client_id, Some(why(*code)))),
            _ => None,
        };
        if let Some((client_id, failed)) = answer
            && self.admission_answered(client_id, failed)
        {
            return;
        }
        if let ServerFrame::Accepted { client_id }
        | ServerFrame::Error {
            client_id: Some(client_id),
            ..
        } = &frame
            && let Some(live) = self.links.get_mut(link)
        {
            live.heartbeats.retain(|_, pending| pending != client_id);
        }
        let who = link.who;
        match frame {
            ServerFrame::QueueCreated {
                recv_id,
                send_id,
                token,
            } => {
                // Any waiting owner can take it: a queue is not bound to one.
                let owner = match self.links.get_mut(link) {
                    Some(l) => {
                        l.create_wait = CREATE_WAIT;
                        match (l.creating.is_empty(), l.refused.is_empty()) {
                            (false, _) => l.creating.remove(0),
                            (true, false) => l.refused.remove(0),
                            (true, true) => who,
                        }
                    }
                    None => who,
                };
                let q = Queue {
                    relay_url: link.relay.clone(),
                    onion_url: self.data.onion_url.clone(),
                    recv_id,
                    send_id,
                    token,
                };
                self.queue_created(owner, q);
            }
            ServerFrame::Subscribed { recv_id } => {
                if let Some(l) = self.links.get_mut(link) {
                    l.subscribing.retain(|q| *q != recv_id);
                }
            }
            ServerFrame::KeyCount {
                recv_id,
                one_time_left,
                fallback_used,
            } => {
                let Some(owner) = self.owner_of(&recv_id) else {
                    return;
                };
                match (self.slot_of(&owner), self.index(&owner)) {
                    (Some(slot), _) => {
                        self.publish_keys(slot, one_time_left as usize, fallback_used);
                    }
                    (None, Some(i)) => self.top_up_contact_keys(i, one_time_left),
                    _ => {}
                }
            }
            ServerFrame::ClaimedKey { send_id, key } => {
                let ours = |i: usize| {
                    self.out_addr(i).is_some_and(|a| a.send_id == send_id)
                        && self.link_who(&self.data.contacts[i].key) == who
                };
                let Some(i) = (0..self.data.contacts.len()).find(|&i| ours(i)) else {
                    return self.claimed_device_key(&who, send_id, &key);
                };
                let who = self.data.contacts[i].key;
                let slot = self.slot_for(&who);
                if let Some(slot) = slot
                    && !self.has_session(&who)
                {
                    let started = self.core_at(slot).start_session(&who, &key);
                    if let Err(e) = started {
                        return self.note(format!("cannot start session: {e}"));
                    }
                    self.persist();
                }
                self.flush(i);
            }
            ServerFrame::Deliver {
                recv_id,
                relay_id,
                envelope,
            } => {
                // Only from a queue this link reads; anything else is the relay's mistake.
                let Some(owner) = self.owner_of(&recv_id) else {
                    return;
                };
                if self.link_who(&owner) != who {
                    return;
                }
                let queue_relay = self
                    .queue_of(&owner)
                    .is_some_and(|q| same_url(&q.relay_url, &link.relay));
                let mut ignore = |_, _: &str| {};
                let observe = if queue_relay { observe } else { &mut ignore };
                let unsaved = Unsaved::Link(link.clone(), recv_id, relay_id);
                if self.unsaved.contains(&unsaved) {
                    return;
                }
                // Not saved means not acked: the relay keeps it until a save works.
                if !self.receive(owner, &envelope, observe) {
                    self.unsaved.push(unsaved);
                } else if let Some(l) = self.links.get(link) {
                    let _ = l.relay.send(ClientFrame::Ack { recv_id, relay_id });
                }
                for device in std::mem::take(&mut self.restarts) {
                    self.reshare_after_restart(device);
                }
            }
            ServerFrame::Accepted { client_id } => {
                self.chunks.remove(&client_id);
                if let Some((key, id, index)) = self.parts_out.remove(&client_id) {
                    self.part_accepted(&key, id, index);
                }
                if let Some((key, id)) = self.acks_out.remove(&client_id) {
                    self.ack_accepted(&key, id);
                }
                if let Some((key, sent)) = self.status_out.remove(&client_id) {
                    self.status_accepted(&key, sent);
                }
                self.set_status(client_id, Status::Sent);
                self.goodbye_done(Some(client_id));
            }
            ServerFrame::Error {
                client_id: Some(id),
                code,
            } => {
                // Only refusals for good get here; the link retries the others (ADR-020).
                if let Some((key, file)) = self.chunks.remove(&id) {
                    self.file_failed(&key, file, why(code));
                }
                self.set_status(id, Status::Failed(why(code)));
                self.goodbye_done(Some(id));
            }
            ServerFrame::Error {
                client_id: None,
                code,
            } => {
                // Our own queue is gone (the relay expired it or lost its
                // database): make a new one and tell whoever uses it.
                // The oldest pending subscribe is taken as the one
                // refused; an unknown queue from a ClaimKey in between would
                // make us renew a queue that was fine (harmless: a new address).
                let lost = match self.links.get_mut(link) {
                    Some(l) if code == ErrorCode::UnknownQueue && !l.subscribing.is_empty() => {
                        Some(l.subscribing.remove(0))
                    }
                    // The relay answers in order, so the oldest `CreateQueue`
                    // is taken as the one refused; were it a `ClaimKey`, its
                    // `QueueCreated` still finds the owner in `refused`.
                    Some(l) if code == ErrorCode::RateLimited && !l.creating.is_empty() => {
                        let owner = l.creating.remove(0);
                        l.refused.push(owner);
                        if l.create_due.is_none() {
                            l.create_due = Some(Instant::now() + jitter(l.create_wait));
                            l.create_wait = (l.create_wait * 2).min(MAX_CREATE_WAIT);
                        }
                        return;
                    }
                    _ => None,
                };
                if code == ErrorCode::NoKeys {
                    // Their keys may be on their way (a fresh invite): try again.
                    self.reclaim = Some(Instant::now() + RECLAIM_AFTER);
                } else if let Some(owner) = lost.and_then(|q| self.owner_of(&q)) {
                    self.queue_lost(owner);
                } else {
                    self.note(format!("relay: {}", why(code)));
                }
            }
            ServerFrame::QueueDeleted { recv_id } => {
                let Some(l) = &mut self.leaving else { return };
                l.queues.retain(|q| *q != recv_id);
                if l.queues.is_empty() {
                    self.finish_wipe("");
                }
            }
            // Audit 2026-12-08, finding 6: the relay answers so even when its log is full.
            ServerFrame::Reported => self.note("blocked; the report went to the relay, which does not confirm the operator keeps it"),
            ServerFrame::PushSet => {}
            // ADR-027: groups are taken in in a later stage.
            ServerFrame::GroupCreated { .. }
            | ServerFrame::ReaderAdded { .. }
            | ServerFrame::ReaderRemoved { .. }
            | ServerFrame::GroupDeleted { .. } => {}
            // The link solves it (ADR-056).
            ServerFrame::Puzzle { .. } => {}
        }
    }

    /// A queue the relay made for `who`.
    fn queue_created(&mut self, who: Ed25519Key, q: Queue) {
        if let Some(slot) = self.slot_of(&who) {
            if self.invite_queue(slot).is_some() {
                return self.send_home(
                    &who,
                    ClientFrame::DeleteQueue {
                        recv_id: q.recv_id,
                        token: q.token,
                    },
                );
            }
            *self.invite_queue_mut(slot) = Some(q.clone());
            self.persist();
            self.subscribe(who, &q);
            return;
        }
        let Some(i) = self.index(&who) else { return };
        if self.data.contacts[i].mine.is_some() || !self.wants_queue(i) {
            return self.send_home(
                &who,
                ClientFrame::DeleteQueue {
                    recv_id: q.recv_id,
                    token: q.token,
                },
            );
        }
        let c = &mut self.data.contacts[i];
        c.mine = Some(q.clone());
        c.offer_pending = true;
        self.persist();
        self.subscribe(who, &q);
        self.deliver(i);
        // ADR-028: a linked device's address for another goes via the primary.
        self.introduce(i);
    }

    /// The relay no longer knows `who`'s queue. An invite queue takes the
    /// invites handed out with it along; a contact gets the new address.
    fn queue_lost(&mut self, who: Ed25519Key) {
        if let Some(slot) = self.slot_of(&who) {
            *self.invite_queue_mut(slot) = None;
            self.note("the relay lost your invite queue; invites given out before stop working");
        } else if let Some(i) = self.index(&who) {
            self.data.contacts[i].mine = None;
            // ADR-030 amendment 1: what was in it is gone.
            self.data.contacts[i].queue_lost_at = Some(now());
        }
        self.persist();
        self.ensure_queue(who);
    }

    /// ADR-009: goodbyes to every contact we talk to, then every queue
    /// deleted, then the wipe; `false` if the relay cannot be told (a
    /// `WipeAnyway` follows). `moved` (section 6) only erases this device, silently.
    pub fn leave(&mut self, moved: bool) -> bool {
        if moved {
            self.finish_wipe("");
            return true;
        }
        if !self.links.values().all(|l| l.connected) {
            self.happened.push(Happened::WipeAnyway(
                "Not every connection to the relay is up yet; wait a minute, or wipe anyway."
                    .into(),
            ));
            return false;
        }
        let told: Vec<_> = self
            .data
            .contacts
            .iter()
            .filter(|c| !c.blocked && !c.left && !c.request_pending)
            .map(|c| c.key)
            .collect();
        let mut waiting = Vec::new();
        for key in told {
            let talking = self.has_session(&key) && !self.is_request(&key);
            if talking && let Ok(id) = self.transmit(&key, Body::Goodbye) {
                waiting.push(id);
            }
        }
        let invites = (0..self.cores.len()).filter_map(|s| self.invite_queue(s));
        let contacts = self.data.contacts.iter().filter_map(|c| c.mine.as_ref());
        let queues = invites.chain(contacts).map(|q| q.recv_id).collect();
        self.leaving = Some(Leaving {
            waiting,
            until: Instant::now() + LEAVE_TIMEOUT,
            deleting: false,
            queues,
        });
        self.goodbye_done(None);
        true
    }

    /// The relay answered `client_id`; once every goodbye is in, delete every queue.
    fn goodbye_done(&mut self, client_id: Option<u64>) {
        let Some(l) = &mut self.leaving else { return };
        l.waiting.retain(|w| Some(*w) != client_id);
        if !l.waiting.is_empty() || l.deleting {
            return;
        }
        l.deleting = true;
        if l.queues.is_empty() {
            return self.finish_wipe("");
        }
        let owners: Vec<(Ed25519Key, Queue)> = (0..self.cores.len())
            .filter_map(|s| Some((self.key_of(s), self.invite_queue(s)?.clone())))
            .chain(
                self.data
                    .contacts
                    .iter()
                    .filter_map(|c| Some((c.key, c.mine.clone()?))),
            )
            .collect();
        for (who, q) in owners {
            self.send_home(
                &who,
                ClientFrame::DeleteQueue {
                    recv_id: q.recv_id,
                    token: q.token,
                },
            );
        }
    }

    fn leave_timeout(&mut self) {
        let Some(l) = &self.leaving else { return };
        if Instant::now() < l.until {
            return;
        }
        match l.deleting {
            true => self.finish_wipe(NOT_REMOVED),
            false => {
                self.leaving = None;
                self.happened.push(Happened::WipeAnyway(
                    "The relay did not answer in time; some contacts may already know.".into(),
                ));
            }
        }
    }

    /// Erases the device; `note` goes on the first-run screen.
    pub fn finish_wipe(&mut self, note: &str) {
        self.leaving = None;
        self.delete_device_key();
        let happened = match data::wipe(&self.path) {
            Ok(()) => {
                self.gone = true;
                for g in 0..self.data.groups.len() {
                    self.stop_group_writes(g, true);
                }
                Happened::Wiped(note.into())
            }
            Err(e) => {
                // Failed past the state file: a save now would bring it back.
                self.gone = !self.path.exists();
                Happened::Notice(format!("wipe failed: {e}"))
            }
        };
        self.happened.push(happened);
    }

    fn set_status(&mut self, client_id: u64, status: Status) {
        for m in self
            .data
            .contacts
            .iter_mut()
            .flat_map(|c| c.messages.iter_mut())
        {
            if m.status == Status::Sending(client_id) {
                m.status = status;
                // ADR-051: the relay has our secret; this side keeps a line.
                if m.status == Status::Sent && data::secret_answer(&m.text).is_some() {
                    m.replace_text("secret sent".into());
                }
                // ADR-077: the same for a secret shown once.
                if m.status == Status::Sent {
                    m.spend_once(data::ONCE_SENT);
                }
                self.persist();
                return;
            }
        }
    }

    /// Whether a stranger's request to our identity `slot` may in; spends the
    /// code (ADR-013). An incognito identity takes only its own invite's code,
    /// once: then it belongs to that contact (ADR-014).
    fn admit(&mut self, slot: usize, body: &Body) -> bool {
        // ADR-028: the primary answering this device's link code.
        if let (0, Body::DeviceLink { code, .. }) = (slot, body) {
            let ok = self
                .data
                .link_code
                .is_some_and(|mine| bool::from(mine.ct_eq(code)));
            if ok {
                self.data.link_code = None;
            }
            return ok;
        }
        if slot == 0 {
            return self.data.invites.admit(body);
        }
        let p = &mut self.data.profiles[slot - 1];
        let ok = match (body, p.code) {
            (Body::ContactRequestV2 { code, .. }, Some(mine)) => bool::from(mine.ct_eq(code)),
            _ => false,
        };
        if ok {
            p.code = None;
        }
        ok
    }

    /// Acks the deliveries held back until a save: by a failed save, or
    /// saved together (ADR-047 amendment of 2026-11-28, ADR-053). Now, at
    /// once: a one-shot command calls it before it exits.
    pub fn ack_saved(&mut self) {
        if !self.unsaved.is_empty() {
            // A good save sends the held acks itself (`release_acks`).
            self.persist();
        }
    }

    /// Deliveries taken in but not yet acknowledged to the relay (ADR-053).
    pub fn held_acks(&self) -> usize {
        self.unsaved.len()
    }

    /// The state on disk holds every delivery held back: ack them all. Run
    /// after each good save, whatever made it, so a busy chat whose saves
    /// keep the `tick` timer from firing still frees the relay's queue
    /// (audit 2026-11-30e, finding 1).
    fn release_acks(&mut self) {
        for u in std::mem::take(&mut self.unsaved) {
            match u {
                Unsaved::Link(link, recv_id, relay_id) => {
                    if let Some(l) = self.links.get(&link) {
                        let _ = l.relay.send(ClientFrame::Ack { recv_id, relay_id });
                    }
                }
                Unsaved::Group(id, recv_id, relay_id) => {
                    if let Some(g) = self.data.groups.iter().position(|x| x.id == id) {
                        self.group_send(g, ClientFrame::Ack { recv_id, relay_id });
                    }
                }
            }
        }
    }

    /// A note from one of our devices, filed; a new note's text, once
    /// saved, goes to `observe` as from `NOTES_KEY` (ADR-049).
    fn own_note(&mut self, body: Body, observe: &mut dyn FnMut(Ed25519Key, &str)) -> bool {
        let text = match &body {
            Body::Message { text, .. } => Some(text.clone()),
            _ => None,
        };
        self.note_in(body);
        let saved = self.persist();
        if let Some(text) = text.filter(|_| saved) {
            observe(NOTES_KEY, &text);
        }
        saved
    }

    /// Decrypts and stores one delivery from the queue of `who`: one of our
    /// identities (its invite queue) or a contact (our queue for them).
    /// `true` once it is safe to ack: the message is on disk, or there was
    /// nothing worth keeping.
    fn receive(
        &mut self,
        who: Ed25519Key,
        envelope: &proto::Envelope,
        observe: &mut dyn FnMut(Ed25519Key, &str),
    ) -> bool {
        let invite_slot = self.slot_of(&who);
        let (slot, from) = match invite_slot {
            Some(slot) => (slot, None),
            None => match self.slot_for(&who) {
                Some(slot) => (slot, Some(who)),
                None => return true,
            },
        };
        // Blocked: not even decrypted (its queue is normally gone already).
        if from.is_some_and(|k| {
            self.index(&k)
                .is_some_and(|i| self.data.contacts[i].blocked)
        }) {
            return true;
        }
        // ADR-030 amendment 2: Olm cannot read a message twice, so a repeat
        // after a lost ack would fail as if broken.
        let digest = envelope_digest(envelope);
        if self.data.read_envelopes.contains(&digest) {
            return true;
        }
        let had_session = from.is_some_and(|k| self.core_at(slot).has_session(&k));
        let mut result = self.core_at(slot).decrypt(from.as_ref(), envelope);
        // ADR-028: the contact's other devices write here too, and so do ours
        // with copies of what we sent them.
        let mut via = from;
        if result.is_err() && !matches!(result, Err(CoreError::Duplicate)) {
            for k in from.map(|k| self.writers_of(&k)).unwrap_or_default() {
                let r = self.core_at(slot).decrypt(Some(&k), envelope);
                if r.is_ok() || matches!(r, Err(CoreError::Duplicate)) {
                    (result, via) = (r, Some(k));
                    break;
                }
            }
        }
        let mut got = match result {
            Ok(got) => {
                self.restarts.extend(self.restart_of(&got));
                let seen = &mut self.data.read_envelopes;
                if seen.len() >= READ_ENVELOPES {
                    seen.remove(0);
                }
                seen.push(digest);
                got
            }
            Err(CoreError::Duplicate) => return true,
            // The status bar, not the chat: a relay must not be able to plant
            // doubts in any chat.
            Err(e) => {
                if from.is_some() {
                    self.note(format!("a message could not be decrypted ({e})"));
                }
                return true;
            }
        };
        let original_direct_text = from == Some(got.sender)
            && via == from
            && !got.request
            && matches!(got.body, Body::Text { .. } | Body::Message { .. });
        if let (Some(k), Some(v)) = (from, via)
            && v != k
        {
            // A group key from another device: its session is that device's.
            if matches!(got.body, Body::GroupKey { .. }) {
                self.group_key_from(v, got.body);
                return self.persist();
            }
            if self.index(&v).is_some_and(|o| self.data.contacts[o].own) {
                // ADR-030: only a copy that names the chat whose queue it came
                // in; a bare one, or one for another chat, a relay moved here.
                match got.body {
                    Body::Copy { contact, body } if contact == k => {
                        if let Some(i) = self.index(&k) {
                            self.own_copy(i, *body);
                        }
                    }
                    // ADR-046: a note from another device of ours.
                    Body::Note { body } => return self.own_note(*body, observe),
                    _ => {}
                }
                return self.persist();
            }
            // Queue addresses and reader grants are not part of the signed roster.
            // Only the admin's primary device may send them or revoke a reader.
            // ADR-045 amendment 1: introductions and documents on request
            // (ADR-043) come from a contact's primary device only, too.
            if matches!(
                got.body,
                Body::GroupInvite { .. }
                    | Body::GroupMove { .. }
                    | Body::GroupLeave { .. }
                    | Body::IntroAsk { .. }
                    | Body::IntroGrant { .. }
                    | Body::IntroDecline { .. }
                    | Body::IntroOffer { .. }
                    | Body::FileOffer { .. }
                    | Body::FileWant { .. }
                    | Body::FileAck { .. }
                    | Body::FileStop { .. }
                    | Body::FilePart { .. }
            ) {
                return self.persist();
            }
            // A device of theirs speaks for them.
            got.sender = k;
        }
        // ADR-051 amendment 1: a secret answer's value is never stored; it
        // goes on in memory to `observe` alone, matched there or dropped.
        let secret = match &mut got.body {
            Body::Text { text, .. } | Body::Message { text, .. } | Body::Edit { text, .. }
                if data::secret_answer(text).is_some() =>
            {
                Some(Zeroizing::new(std::mem::replace(
                    text,
                    "secret received".into(),
                )))
            }
            _ => None,
        };
        let sender = got.sender;
        let known = self.index(&sender);
        // Turned down, blocked, or a contact of another of our identities
        // writing to this one's invite queue: they must stay apart.
        let refused = self.data.rejected.contains(&sender)
            || self.data.group_blocked.contains(&sender)
            || known.is_some_and(|i| self.data.contacts[i].blocked)
            || (known.is_some() && self.slot_for(&sender) != Some(slot));
        if refused {
            if known.is_none() || self.slot_for(&sender) != Some(slot) {
                self.core_at(slot).remove_contact(&sender);
            }
            self.persist();
            return true;
        }
        // ADR-078: a join request on the invite queue is answered or dropped
        // here; it is never a contact, a request row or a message anywhere.
        if from.is_none()
            && let Body::GroupJoinRequest {
                identity,
                code,
                level,
                reply_send_id,
                ..
            } = &got.body
        {
            self.join_request(
                slot,
                sender,
                identity.clone(),
                *code,
                *level,
                *reply_send_id,
            );
            self.persist();
            return true;
        }
        let i = match known {
            Some(i) => i,
            // Silently: they cannot tell a refusal from a request not yet seen.
            None if !self.admit(slot, &got.body) => {
                self.core_at(slot).remove_contact(&sender);
                self.persist();
                return true;
            }
            None => self.data.push_person(Contact {
                key: sender,
                added_at: now(),
                profile: (slot > 0).then(|| self.data.profiles[slot - 1].key),
                next_client_id: getrandom::u64().unwrap_or(0) >> 2,
                ..Default::default()
            }),
        };
        // A first session with another device of theirs is no restart (ADR-028).
        if got.new_session && had_session && via == from {
            self.system(
                i,
                "⚠ they restarted the conversation (restored a backup?); messages may be lost",
            );
        }
        let c = &mut self.data.contacts[i];
        show_unreadable_in(&mut c.messages, &mut c.unreadable, got.unreadable);
        show_missed(c, got.missed, self.data.away);
        let alert = |request| Happened::Alert {
            key: sender,
            request,
        };
        let intro_code = match &got.body {
            Body::ContactRequestV2 { code, .. } => Some(*code),
            _ => None,
        };
        match got.body {
            // A stranger's texts wait out of sight until the request is accepted.
            Body::Text { text, .. } | Body::Message { text, .. } if got.request => {
                let c = &mut self.data.contacts[i];
                match c.hidden.len() < MAX_HIDDEN {
                    true => c.hidden.push(Msg {
                        mine: false,
                        text,
                        at: now(),
                        expires_at: None,
                        status: Status::Received,
                        file: None,
                        poll: None,
                        event: None,
                        unfetched: true,
                        once: None,
                        ..Default::default()
                    }),
                    false => c.held_back = c.held_back.saturating_add(1),
                }
            }
            Body::ContactAccept { .. } if got.request => {}
            Body::Text {
                expires_in, text, ..
            } => {
                let at = now();
                self.data.contacts[i].messages.push(Msg {
                    mine: false,
                    text,
                    at,
                    expires_at: expires_in.map(|s| at + u64::from(s)),
                    status: Status::Received,
                    file: None,
                    poll: None,
                    event: None,
                    unfetched: true,
                    once: None,
                    ..Default::default()
                });
                self.happened.push(alert(false));
            }
            // The note is never shown: our clients send none, and a stranger's
            // text inside a system line would pass for the app speaking.
            Body::ContactRequest { .. } | Body::ContactRequestV2 { .. } => {
                let request = self.core_at(slot).is_request(&sender);
                // ADR-045: someone an introduction let in is accepted at once.
                let introduced = request == Some(true)
                    && intro_code.is_some_and(|code| self.accept_introduced(i, &sender, &code));
                if introduced {
                    self.happened.push(alert(false));
                } else if request == Some(true) {
                    self.happened.push(alert(true));
                    self.system(i, "contact request: accept it, or delete to reject");
                } else {
                    // A contact we have, asking again: from a new device, or
                    // after the move to queues (ADR-023). They get our queue.
                    // They may have lost us (deleted, new device): our name
                    // travels only in `ContactAccept`, after our queue's address.
                    let c = &mut self.data.contacts[i];
                    c.request_pending = false;
                    c.offer_pending = c.mine.is_some();
                    c.accept_pending = true;
                    // Their old queue may be gone with them; the new one's
                    // address comes right after the request (protocol, 7).
                    c.theirs = None;
                    self.system(i, "connected");
                    let _ = self.sync_links();
                    self.ensure_queue(sender);
                    self.deliver(i);
                }
            }
            Body::ContactAccept { .. } => self.system(i, "accepted your request"),
            Body::QueueOffer {
                relay_url,
                onion_url,
                send_id,
            } => {
                if !self.peer_addr_ok(&relay_url, onion_url.as_deref()) {
                    self.note("a contact sent an address that cannot be used");
                    return self.persist();
                }
                self.data.contacts[i].theirs = Some(Addr {
                    relay_url,
                    onion_url,
                    send_id,
                });
                self.data.contacts[i].their_invite = None;
                if !got.request {
                    let _ = self.sync_links();
                    self.deliver(i);
                }
                return self.persist();
            }
            // ADR-017: no files before the request is accepted.
            Body::File { .. } if got.request => return self.persist(),
            body @ Body::File { .. } => {
                // ADR-047 amendment of 2026-11-28: as a part, saved with the next ones.
                if !self.data.take_chunk(i, body, now()) {
                    return false;
                }
                let whole = self.data.contacts[i].messages.iter().rev();
                if let Some(id) = whole
                    .filter(|m| !m.mine)
                    .find_map(|m| m.file.as_ref())
                    .map(|f| f.id)
                {
                    self.got(i, data::Seen::File(id));
                }
                self.happened.push(alert(false));
            }
            // ADR-046: notes come only from our own devices.
            Body::Note { body } if self.data.contacts[i].own => {
                return self.own_note(*body, observe);
            }
            Body::Note { .. } => return self.persist(),
            // ADR-045: introductions, between accepted contacts only.
            Body::IntroAsk { .. }
            | Body::IntroGrant { .. }
            | Body::IntroDecline { .. }
            | Body::IntroOffer { .. }
                if got.request =>
            {
                return self.persist();
            }
            body @ (Body::IntroAsk { .. }
            | Body::IntroGrant { .. }
            | Body::IntroDecline { .. }
            | Body::IntroOffer { .. }) => {
                self.take_intro(i, body);
                return self.persist();
            }
            // ADR-043: documents on request, between accepted contacts only.
            Body::FileOffer { .. }
            | Body::FileWant { .. }
            | Body::FileAck { .. }
            | Body::FileStop { .. }
            | Body::FilePart { .. }
                if got.request =>
            {
                return self.persist();
            }
            // ADR-047 amendment of 2026-11-28: a part is saved with the
            // next ones, about once a second (`ack_saved`), and acknowledged
            // to the relay only then; what we send back saves first itself.
            body @ Body::FilePart { .. } => {
                self.take_large(i, body);
                return false;
            }
            body @ (Body::FileOffer { .. }
            | Body::FileWant { .. }
            | Body::FileAck { .. }
            | Body::FileStop { .. }) => {
                self.take_large(i, body);
                return self.persist();
            }
            Body::Receipt { .. } if got.request => return self.persist(),
            Body::Receipt {
                messages,
                files,
                read,
            } => {
                self.take_receipt(i, &messages, &files, read);
                return self.persist();
            }
            // ADR-025: a kind from a newer client; its `seq` counted.
            Body::Unknown => return self.persist(),
            Body::Heartbeat { sent_at } => {
                let saved = self.persist();
                if saved
                    && from == Some(sender)
                    && via == from
                    && !got.request
                    && self.verified_contact(&sender).is_ok()
                {
                    self.heartbeat = Some((sender, sent_at));
                }
                return saved;
            }
            // ADR-030: copies come only from our own devices, handled above.
            Body::Copy { .. } => return self.persist(),
            // ADR-028: devices of one identity.
            body @ (Body::DeviceLink { .. }
            | Body::DeviceLinked { .. }
            | Body::LinkedContact { .. }
            | Body::OwnDevices { .. }
            | Body::Devices { .. }
            | Body::OwnQueue { .. }
            | Body::SiblingQueue { .. }
            | Body::GroupDevices { .. }
            | Body::OwnGroupJoin { .. }) => {
                self.device_body(i, got.request, body);
                return self.persist();
            }
            Body::Understands { level } => {
                let c = &mut self.data.contacts[i];
                let news = level > c.understands;
                let previous = c.understands;
                // ADR-046 amendment 2: one of our devices reads notes from now.
                let reads_notes =
                    c.own && c.understands < proto::NOTES_LEVEL && level >= proto::NOTES_LEVEL;
                c.understands = level;
                if !got.request {
                    self.catch_up_registers(i, previous);
                }
                if reads_notes && !got.request {
                    self.catch_up_notes(i);
                }
                let c = &mut self.data.contacts[i];
                if news {
                    c.told = 0;
                    // ADR-028, amendment of 2026-11-26: our devices hear it too.
                    c.handed = false;
                    if !got.request {
                        self.deliver(i);
                        self.invite_awaiting(i);
                    }
                }
                // A member who now reads device lists may be the last one a
                // group waited for: as admin, welcome the devices it kept out.
                if news && level >= proto::DEVICES_LEVEL && !got.request {
                    let mut owners: Vec<Ed25519Key> = vec![self.identity_key()];
                    owners.extend(
                        self.data
                            .contacts
                            .iter()
                            .filter(|c| c.their_devices.is_some())
                            .map(|c| c.key),
                    );
                    for who in owners {
                        self.group_devices_changed(who, &[]);
                    }
                }
                return self.persist();
            }
            // ADR-027: invites, joins and keys come over a chat; a stranger's
            // wait for acceptance like their texts.
            Body::GroupInvite { .. }
            | Body::GroupJoin { .. }
            | Body::GroupKey { .. }
            | Body::GroupRoster { .. }
            | Body::GroupLeave { .. }
            | Body::GroupMove { .. }
            | Body::GroupAdmins { .. }
            | Body::GroupModerators { .. }
            | Body::GroupAdminKeys { .. }
            | Body::GroupProfile { .. }
            | Body::GroupPack { .. }
            | Body::GroupLabels { .. }
            | Body::GroupChannels { .. }
            | Body::GroupChannelsV2 { .. }
            | Body::ChannelRules { .. }
                if got.request =>
            {
                return self.persist();
            }
            body @ (Body::GroupLabels { .. }
            | Body::GroupChannels { .. }
            | Body::GroupChannelsV2 { .. }
            | Body::ChannelRules { .. }) => {
                self.group_from(via.unwrap_or(sender), Some(i), body);
                return self.persist();
            }
            body @ (Body::GroupInvite { .. }
            | Body::GroupJoin { .. }
            | Body::GroupKey { .. }
            | Body::GroupMove { .. }
            | Body::GroupLeave { .. }
            | Body::GroupAdmins { .. }
            | Body::GroupModerators { .. }
            | Body::GroupAdminKeys { .. }
            | Body::GroupProfile { .. }
            | Body::GroupPack { .. }) => {
                self.group_from_contact(i, body);
                return self.persist();
            }
            Body::GroupRoster { .. } => return self.persist(),
            // ADR-042: a resign is said inside the group only.
            Body::GroupResign { .. } => return self.persist(),
            // ADR-057 and ADR-066: these bodies only have meaning inside a group.
            Body::Poll { .. }
            | Body::Vote { .. }
            | Body::PollClose { .. }
            | Body::Event { .. }
            | Body::Rsvp { .. }
            | Body::EventChange { .. } => return self.persist(),
            // ADR-042, amendment 5: these bodies only have meaning inside a group.
            Body::ModDelete { .. } | Body::ModMute { .. } => return self.persist(),
            // ADR-075: a channel post is group traffic only.
            Body::InChannel { .. } => return self.persist(),
            // ADR-078: join traffic is handled before the dispatch (a join
            // request) and on the join link (a result); anywhere else, drop.
            Body::GroupJoinRequest { .. }
            | Body::GroupJoinResult { .. }
            | Body::GroupMemberDevices { .. } => {
                return self.persist();
            }
            // ADR-078, amendment 1: our primary forwards a grant for us.
            Body::GroupDeviceGrant {
                group,
                device,
                invite,
            } => {
                if self.data.contacts[i].own {
                    let from = self.data.contacts[i].key;
                    self.take_device_grant(from, group, device, *invite);
                }
                return self.persist();
            }
            Body::Status {
                seq,
                device,
                dnd,
                text,
                until,
            } => {
                if !got.request {
                    let w = data::StatusWrite {
                        seq,
                        device,
                        dnd,
                        text,
                        until,
                    };
                    self.take_status(i, w);
                }
                return self.persist();
            }
            // Pointing at messages waits for the request to be accepted.
            Body::Edit { .. } | Body::Delete { .. } | Body::React { .. } | Body::Pin { .. }
                if got.request =>
            {
                return self.persist();
            }
            // ADR-064: in a chat the pin carries no author, and its clock may
            // run at most a day ahead of ours. No unread, no alert: the bar
            // and the line wait for whoever opens the chat.
            Body::Pin { target, author, at } => {
                let c = &self.data.contacts[i];
                if c.notes || c.ai || author.is_some() || at.saturating_sub(now()) > PIN_CLOCK_AHEAD
                {
                    return self.persist();
                }
                let own = self.me_for(&self.data.contacts[i]);
                let new = data::Pin {
                    at,
                    by: data::QuoteAuthor::Member(sender),
                    target: target.map(|r| {
                        (
                            r.id,
                            if r.theirs {
                                data::QuoteAuthor::Mine
                            } else {
                                data::QuoteAuthor::Member(sender)
                            },
                        )
                    }),
                };
                if !data::apply_pin(&mut self.data.contacts[i].pin, new, &own) {
                    return self.persist();
                }
                let name = self.name(&self.data.contacts[i]);
                self.system(
                    i,
                    match new.target {
                        Some(_) => format!("{name} pinned a message"),
                        None => format!("{name} unpinned the message"),
                    },
                );
                return self.persist();
            }
            Body::Message {
                id,
                expires_in,
                reply_to,
                text,
                ..
            } => {
                let at = now();
                self.data.contacts[i].messages.push(Msg {
                    mine: false,
                    text,
                    at,
                    expires_at: expires_in.map(|s| at + u64::from(s)),
                    status: Status::Received,
                    file: None,
                    poll: None,
                    event: None,
                    unfetched: true,
                    id: Some(id),
                    // Seen from us: their `theirs` is ours.
                    reply_to: reply_to.map(|r| Ref {
                        id: r.id,
                        theirs: !r.theirs,
                    }),
                    once: None,
                    ..Default::default()
                });
                self.got(i, data::Seen::Message(id));
                self.happened.push(alert(false));
            }
            // ADR-077: never from a stranger, whose texts wait out of sight.
            Body::Once { .. } if got.request => {}
            // ADR-077: kept for one opening, a week at most.
            Body::Once {
                id,
                expires_in,
                mut text,
                ..
            } => {
                let at = now();
                let ttl = expires_in.map_or(data::ONCE_TTL, |s| s.min(data::ONCE_TTL));
                self.data.contacts[i].messages.push(Msg {
                    mine: false,
                    text: data::ONCE_WAITING.into(),
                    at,
                    expires_at: Some(at + u64::from(ttl)),
                    status: Status::Received,
                    // Not for `termchat recv`: a script would only get the word "Secret".
                    unfetched: false,
                    id: Some(id),
                    once: Some(data::Once::Held(std::mem::take(&mut text))),
                    file: None,
                    poll: None,
                    event: None,
                    ..Default::default()
                });
                self.got(i, data::Seen::Message(id));
                self.happened.push(alert(false));
            }
            body @ (Body::Edit { .. } | Body::Delete { .. } | Body::React { .. }) => {
                if !self.data.contacts[i].change(body) {
                    return self.persist();
                }
                self.happened.push(alert(false));
            }
            Body::Goodbye if got.request => {}
            Body::Goodbye => {
                self.system(i, "deleted their account; this chat is read-only now");
                self.data.contacts[i].left = true;
                self.happened.push(alert(false));
            }
        }
        if self.open != Some(sender) {
            self.data.contacts[i].unread += 1;
        }
        // ADR-053: saved with what comes in the next second (`ack_saved`),
        // and acknowledged to the relay only then; a text an observer waits
        // for is saved at once, as the observer hears only saved texts.
        if !(self.observing && original_direct_text) {
            return false;
        }
        let saved = self.persist();
        if saved && let Some(message) = self.data.contacts[i].messages.last() {
            observe(sender, secret.as_deref().unwrap_or(&message.text));
        }
        saved
    }

    /// The app came on screen: every link checks itself now (ADR-012).
    pub fn reconnect(&self) {
        self.links.values().for_each(|l| l.relay.reconnect());
    }

    /// A push for `who`'s queue: the relay heard nothing from that link,
    /// which checks itself (ADR-012). The others stay as they are (ADR-014).
    pub fn woken(&self, who: &Ed25519Key) {
        if let Some(l) = self.live(who, &self.home()) {
            l.relay.check();
            if self.data.hurry_open {
                l.relay.hurry();
            }
        }
    }

    /// ADR-038: the link of chat `key` has not reached the relay yet, so
    /// what it carries waits (the spread after unlock, or a reconnect).
    pub fn chat_connecting(&self, key: &Ed25519Key) -> bool {
        self.live(key, &self.home()).is_some_and(|l| !l.connected)
    }

    /// ADR-038, a setting: the chat and group on screen skip the rest of
    /// their spread. Called from `tick`.
    /// Asks again for the queues the relay refused, once their wait is over.
    fn create_refused(&mut self) {
        let t = Instant::now();
        let mut again = Vec::new();
        for l in self.links.values_mut() {
            if l.connected && l.create_due.is_some_and(|at| t >= at) {
                l.create_due = None;
                again.append(&mut l.refused);
            }
        }
        for who in again {
            self.ensure_queue(who);
        }
    }

    fn hurry_open_links(&self) {
        if !self.data.hurry_open {
            return;
        }
        if let Some(l) = self.open.and_then(|k| self.live(&k, &self.home())) {
            l.relay.hurry();
        }
        let open_group = self
            .open_group
            .and_then(|id| self.data.groups.iter().position(|g| g.id == id));
        if let Some(l) = open_group.and_then(|g| self.group_live(g)) {
            l.relay.hurry();
        }
    }

    /// ADR-038: whether the open chat's link may skip its spread.
    pub fn set_hurry_open(&mut self, on: bool) {
        self.data.hurry_open = on;
        self.persist();
        self.hurry_open_links();
    }

    /// Who has a queue, and so a UnifiedPush instance of its own: our
    /// identities (invite queues) and contacts (ADR-012, ADR-023).
    pub fn push_owners(&self) -> Vec<Ed25519Key> {
        let ids = (0..self.cores.len()).map(|s| self.key_of(s));
        let contacts = self.data.contacts.iter().filter(|c| c.mine.is_some());
        ids.chain(contacts.map(|c| c.key)).collect()
    }

    /// Timers: disappearing messages, the rotated-out fallback key, a wipe
    /// waiting for the relay. Call about once a second.
    pub fn tick(&mut self) {
        // ADR-030 amendment 1: while a link is up, nothing waits on its relay
        // long. Saved with whatever is saved next, and at least daily, so a
        // quiet week online is not read as a week away after a restart.
        let now = now();
        let mut up = false;
        for (link, _) in self.links.iter().filter(|(_, l)| l.connected) {
            up = true;
            match self.data.synced_at.get_mut(&link.relay) {
                Some(at) => *at = now,
                None => {
                    self.data.synced_at.insert(link.relay.clone(), now);
                }
            }
        }
        if up && self.saved_at.elapsed() > Duration::from_secs(86_400) {
            self.persist();
        }
        // ADR-053: at most a save a second for what came in, however often
        // the caller ticks (audit 2026-11-30d, finding 6).
        if self.saved_at.elapsed() >= Duration::from_secs(1) {
            self.ack_saved();
        }
        self.retry_group_moves();
        self.sweep_group_codes();
        self.sweep_joining();
        self.sweep_evictions();
        self.send_code_devices();
        self.advance_admissions();
        self.retire_old_queues();
        self.hurry_open_links();
        self.create_refused();
        // Audit 2026-12-08, finding 3: what ran out goes before reminders ring.
        self.expire();
        self.send_due();
        self.send_after_mute();
        if self.reclaim.is_some_and(|at| Instant::now() >= at) {
            self.reclaim = None;
            self.claiming.clear();
            for g in 0..self.data.groups.len() {
                if !self.data.groups[g].left {
                    self.share_key(g);
                }
            }
            for i in 0..self.data.contacts.len() {
                let c = &self.data.contacts[i];
                let owed = c.request_pending || c.offer_pending || c.accept_pending;
                if owed && !self.has_session(&c.key) {
                    self.claim(c.key);
                }
            }
        }
        self.receipts_due();
        self.status_due();
        self.rotate_aged_fallbacks();
        self.send_chunks();
        self.leave_timeout();
        let t = Instant::now();
        self.retiring.retain(|(_, _, until, _)| *until > t);
        let before = self.happened.len();
        self.finish_ai();
        self.quiet_muted(before);
    }

    /// Drops messages whose disappearing timer ran out, and the rotated-out
    /// fallback keys once nothing sent to them can still be queued (ADR-002).
    fn expire(&mut self) {
        let t = now();
        let mut changed = false;
        let keep = (proto::QUEUE_TTL_DAYS + 1) * 86_400;
        let due = |since: Option<u64>| since.is_some_and(|since| t >= since + keep);
        if due(self.data.old_fallback_since) {
            self.core().forget_old_fallback();
            self.data.old_fallback_since = None;
            changed = true;
        }
        for n in 0..self.data.profiles.len() {
            if due(self.data.profiles[n].old_fallback_since) {
                self.core_at(n + 1).forget_old_fallback();
                self.data.profiles[n].old_fallback_since = None;
                changed = true;
            }
        }
        for c in &mut self.data.contacts {
            let before = c.messages.len();
            c.messages.retain(|m| m.expires_at.is_none_or(|e| e > t));
            changed |= c.messages.len() != before;
        }
        let own = self.identity_key();
        for g in &mut self.data.groups {
            let before = g.messages.len();
            g.messages.retain(|m| m.expires_at.is_none_or(|e| e > t));
            // Only when some went: a long history is scanned on every tick otherwise.
            if g.messages.len() != before {
                g.prune_dropped(own, t);
                changed = true;
            }
        }
        let live: BTreeSet<u64> = self
            .data
            .contacts
            .iter()
            .filter(|c| c.ai)
            .flat_map(|c| &c.messages)
            .filter(|m| m.file.is_some() && matches!(m.status, Status::Queued | Status::Sending(_)))
            .filter_map(|m| m.id)
            .collect();
        self.ai_payloads.retain(|id, _| live.contains(id));
        changed |= self.expire_offers();
        changed |= self.expire_intros();
        if changed {
            self.persist();
        }
        // ADR-043: also after a chat was cleared or deleted.
        self.sweep_spool();
    }

    /// Accepts contact `i`'s request: their held texts appear. They are told
    /// once our queue for them exists, after its address (ADR-023).
    pub fn accept(&mut self, i: usize) {
        let key = self.data.contacts[i].key;
        let Some(slot) = self.slot_for(&key) else {
            return;
        };
        if !self.core_at(slot).accept(&key) {
            return;
        }
        let c = &mut self.data.contacts[i];
        c.accept_pending = true;
        c.messages.push(Msg {
            mine: false,
            text: "you accepted the request".into(),
            at: now(),
            expires_at: None,
            status: Status::System,
            file: None,
            poll: None,
            event: None,
            unfetched: false,
            once: None,
            ..Default::default()
        });
        let hidden = std::mem::take(&mut c.hidden);
        let held = std::mem::take(&mut c.held_back);
        c.messages.extend(hidden);
        if held > 0 {
            self.system(
                i,
                format!("{held} more message(s) from before you accepted were not kept"),
            );
        }
        self.persist();
        if let Err(e) = self.sync_links() {
            return self.note(e);
        }
        self.ensure_queue(key);
    }

    /// Changes one contact's settings and saves.
    pub fn edit(&mut self, i: usize, change: impl FnOnce(&mut Contact)) {
        if let Some(c) = self.data.contacts.get_mut(i) {
            change(c);
            self.persist();
        }
    }

    /// Chat `i` muted for the next span, or no longer: until when.
    pub fn cycle_chat_mute(&mut self, i: usize) -> Option<u64> {
        self.edit(i, |c| c.muted_until = next_mute(c.muted_until));
        self.data.contacts.get(i)?.muted_until
    }

    /// Group `g` muted for the next span, or no longer: until when.
    pub fn cycle_group_mute(&mut self, g: usize) -> Option<u64> {
        let group = self.data.groups.get_mut(g)?;
        group.muted_until = next_mute(group.muted_until);
        let until = group.muted_until;
        self.persist();
        until
    }

    /// Chat `i`'s disappearing timer moves on: off, 5m, 1h, 1d, 1w.
    pub fn cycle_chat_timer(&mut self, i: usize) -> Option<u32> {
        self.edit(i, |c| c.expires_in = next_timer(c.expires_in));
        self.data.contacts.get(i)?.expires_in
    }

    /// As `cycle_chat_timer`, for group `g`: only its main admin may.
    pub fn cycle_group_timer(&mut self, g: usize) -> Result<Option<u32>, String> {
        let next = next_timer(self.data.groups.get(g).ok_or("no such group")?.timer());
        self.set_group_timer(g, next).map(|()| next)
    }

    /// Their last few messages, joined, within the protocol limit (ADR-006).
    pub fn report_text(&self, i: usize) -> Option<String> {
        const LAST: usize = 5;
        let c = self.data.contacts.get(i)?;
        let mut theirs: Vec<&str> = c
            .messages
            .iter()
            .rev()
            .filter(|m| m.status == Status::Received)
            .take(LAST)
            .map(|m| m.text.as_str())
            .collect();
        theirs.reverse();
        let mut text = theirs.join("\n---\n");
        if text.len() > proto::MAX_TEXT_BYTES {
            let mut end = proto::MAX_TEXT_BYTES;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
        }
        Some(text).filter(|t| !t.is_empty())
    }

    /// Sends `text` (shown to the user first) to the relay operator and blocks
    /// contact `i`. The relay learns only the text, not who wrote it (ADR-023).
    pub fn report(&mut self, i: usize, text: String) {
        let Some(c) = self.data.contacts.get(i).filter(|c| !c.notes && !c.ai) else {
            return;
        };
        if let Some(q) = c.mine.clone() {
            self.send_home(
                &c.key,
                ClientFrame::Report {
                    recv_id: q.recv_id,
                    token: q.token,
                    text,
                },
            );
        }
        self.block(i, true);
    }

    /// Blocks or unblocks contact `i`. Blocking deletes our queue for them,
    /// so they cannot put a byte in it; unblocking makes a new one and tells
    /// them its address (ADR-023).
    pub fn block(&mut self, i: usize, on: bool) {
        let Some(c) = self.data.contacts.get_mut(i).filter(|c| !c.notes && !c.ai) else {
            return;
        };
        c.blocked = on;
        let key = c.key;
        if on {
            c.offer_pending = false;
            if let Some(q) = c.mine.take() {
                self.delete_queue(&key, &q);
            }
        }
        self.persist();
        if let Err(e) = self.sync_links() {
            self.note(e);
        }
        if !on {
            self.ensure_queue(key);
        }
    }

    /// Removes contact `i` and deletes our queue for them. Turning down a
    /// request is remembered, so it cannot simply ask again. An incognito
    /// contact takes its identity with it: a goodbye first (ADR-014).
    pub fn delete(&mut self, i: usize) {
        // ADR-046: Notes can be cleared, never deleted.
        let Some(c) = self.data.contacts.get(i).filter(|c| !c.notes) else {
            return;
        };
        if c.ai {
            let _ = self.delete_ai_at(i);
            return;
        }
        let (key, profile, quiet) = (c.key, c.profile, c.blocked || c.left);
        let slot = self.slot_for(&key);
        if profile.is_some() && !quiet && self.has_session(&key) && !self.is_request(&key) {
            let _ = self.transmit(&key, Body::Goodbye);
        }
        let was_request = self.is_request(&key);
        if let Some(q) = self.data.contacts[i].mine.clone() {
            self.delete_queue(&key, &q);
        }
        self.data.contacts.remove(i);
        if let Some(slot) = slot {
            self.core_at(slot).remove_contact(&key);
        }
        match profile {
            Some(p) => self.retire(&p),
            None if was_request && !self.data.rejected.contains(&key) => {
                if self.data.rejected.len() >= MAX_REJECTED {
                    self.data.rejected.remove(0);
                }
                self.data.rejected.push(key);
            }
            None => {}
        }
        self.persist();
        let _ = self.sync_links();
    }

    /// Contact `i`, if we may write to them.
    fn writable(&self, i: usize) -> Result<&Contact, String> {
        let c = self.data.contacts.get(i).ok_or("add a contact first")?;
        // ADR-046: always writable, never on the wire to anyone else.
        if c.notes || c.ai {
            return Ok(c);
        }
        // Our own devices (ADR-028) are no one to write to.
        if c.own {
            return Err("add a contact first".into());
        }
        if c.blocked {
            return Err("contact is blocked; unblock them to write".into());
        }
        if c.left {
            return Err("this contact left".into());
        }
        if self.needs_invite(c) {
            return Err(NEEDS_INVITE.into());
        }
        if self.removed() {
            return Err("this device was removed from your account".into());
        }
        // ADR-028: an app before devices hears only from the primary.
        if !self.is_primary() && !c.own && c.understands < proto::DEVICES_LEVEL {
            return Err("their app knows no second devices yet: write from your main one, or ask them to update".into());
        }
        Ok(c)
    }

    /// ADR-076. Match the identity itself, never a device or a pending request.
    pub fn signature_contact(&self, key: &Ed25519Key) -> Option<&Contact> {
        let c = self.data.contacts.get(self.index(key)?)?;
        if c.own || c.left || c.blocked || c.request_pending || c.theirs.is_none() || self.removed()
        {
            return None;
        }
        (self.core_at(self.slot_for(key)?).is_request(key) == Some(false)).then_some(c)
    }

    /// ADR-082: SSH keys in message `m` of chat `i`, from a verified contact
    /// or Notes; an accepted but unverified contact gets only the way to verify.
    pub fn ssh_offer(&self, i: usize, m: usize) -> crate::ssh::Offer {
        use crate::ssh::Offer;
        let Some(c) = self.data.contacts.get(i) else {
            return Offer::None;
        };
        let Some(msg) = c.messages.get(m) else {
            return Offer::None;
        };
        if c.ai || (msg.mine && !c.notes) {
            return Offer::None;
        }
        let keys = crate::ssh::find(&msg.text);
        if keys.is_empty() || (!c.notes && self.signature_contact(&c.key).is_none()) {
            Offer::None
        } else if c.notes || c.verified {
            Offer::Keys(keys)
        } else {
            Offer::Verify
        }
    }

    /// ADR-031 and ADR-032: pin a verified contact even if names change.
    pub fn verified_contact(&self, key: &Ed25519Key) -> Result<usize, String> {
        let i = self.index(key).ok_or("contact was removed")?;
        let c = self.writable(i)?;
        let accepted = self
            .slot_for(key)
            .is_some_and(|slot| self.core_at(slot).is_request(key) == Some(false));
        if !self.is_primary() || !c.verified || c.request_pending || !accepted {
            return Err(
                "this command needs the main device and an accepted, verified contact".into(),
            );
        }
        Ok(i)
    }

    /// Sends at most one unanswered pulse per contact without a chat entry.
    pub fn send_heartbeat(&mut self, key: &Ed25519Key) -> Result<(), String> {
        let i = self.verified_contact(key)?;
        let Some(to) = &self.data.contacts[i].theirs else {
            return Ok(());
        };
        let relay = to.relay_url.clone();
        if !self.live(key, &relay).is_some_and(|l| l.connected)
            || self.links.values().any(|l| l.heartbeats.contains_key(key))
        {
            return Ok(());
        }
        if !self.has_session(key) {
            self.claim(*key);
            return Ok(());
        }
        let id = self.transmit(key, Body::Heartbeat { sent_at: now() })?;
        if let Some(live) = self.live_mut(key, &relay) {
            live.heartbeats.insert(*key, id);
        }
        Ok(())
    }

    /// The latest direct pulse is private to the daemon, outside chat history.
    pub fn take_heartbeat(&mut self) -> Option<(Ed25519Key, u64)> {
        self.heartbeat.take()
    }

    /// Queues `text` to contact `i` and sends it as soon as there is a session.
    pub fn send(&mut self, i: usize, text: &str) -> Result<(), String> {
        let timer = self.writable(i)?.expires_in;
        self.send_text(i, text, None, timer)
    }

    /// Like `send`, with a timer of its own instead of the chat's: the
    /// scriptable `send --expires` (`expires_in` travels in every message).
    pub fn send_expiring(&mut self, i: usize, text: &str, expires_in: u32) -> Result<(), String> {
        self.send_text(i, text, None, Some(expires_in))
    }

    /// ADR-051: `value` for the secret question with `code` in chat `i`:
    /// gone from the contact's side in a minute, and from ours once sent.
    pub fn send_secret(&mut self, i: usize, code: &str, value: &str) -> Result<(), String> {
        let text = Zeroizing::new(format!("secret {code} {value}"));
        if data::secret_answer(&text).is_none() {
            return Err(format!(
                "a secret is 1 to {} bytes on one line",
                data::MAX_SECRET_BYTES
            ));
        }
        self.send_text(i, &text, None, Some(60))
    }

    /// ADR-077: `secret` for contact `i` to open once. Our side keeps only
    /// the line "Secret sent" once the relay has it.
    pub fn send_once(&mut self, i: usize, secret: &str) -> Result<(), String> {
        let c = self.writable(i)?;
        if c.notes || c.ai || c.own {
            return Err("a secret goes to a contact".into());
        }
        if c.understands < proto::ONCE_LEVEL {
            return Err(ONCE_OLDER.into());
        }
        if secret.is_empty() || secret.len() > proto::MAX_ONCE_BYTES {
            return Err(format!("a secret is 1 to {} bytes", proto::MAX_ONCE_BYTES));
        }
        let timer = c.expires_in;
        let id = getrandom::u64().map_err(|e| e.to_string())?;
        let at = now();
        self.data.contacts[i].messages.push(Msg {
            mine: true,
            text: data::ONCE_SENT.into(),
            at,
            expires_at: timer.map(|s| at + u64::from(s)),
            status: Status::Queued,
            id: Some(id),
            once: Some(data::Once::Held(secret.into())),
            file: None,
            poll: None,
            event: None,
            ..Default::default()
        });
        if !self.persist() {
            self.data.contacts[i]
                .messages
                .retain(|m| !(m.mine && m.id == Some(id)));
            return Err(self.take_note());
        }
        self.deliver(i);
        Ok(())
    }

    /// ADR-077: opens their secret `m` in chat `i`, once: the row keeps the
    /// line "Secret opened" and the state is saved without it.
    pub fn open_once(&mut self, i: usize, m: usize) -> Result<Zeroizing<String>, String> {
        let msg = self
            .data
            .contacts
            .get_mut(i)
            .and_then(|c| c.messages.get_mut(m))
            .filter(|msg| !msg.mine)
            .ok_or("no such message")?;
        let text = msg
            .spend_once(data::ONCE_OPENED)
            .ok_or("this secret was opened already")?;
        self.persist();
        Ok(text)
    }

    /// `text` as an answer to message `m` of chat `i` (ADR-025).
    pub fn reply(&mut self, i: usize, m: usize, text: &str) -> Result<(), String> {
        let target = self.target(i, m)?;
        let timer = self.writable(i)?.expires_in;
        self.send_text(i, text, Some(target), timer)
    }

    fn send_text(
        &mut self,
        i: usize,
        text: &str,
        reply_to: Option<Ref>,
        expires_in: Option<u32>,
    ) -> Result<(), String> {
        if text.len() > proto::MAX_TEXT_BYTES {
            return Err("message too long".into());
        }
        self.writable(i)?;
        let id = getrandom::u64().map_err(|e| e.to_string())?;
        let at = now();
        self.data.contacts[i].messages.push(Msg {
            mine: true,
            text: text.to_string(),
            at,
            expires_at: expires_in.map(|s| at + u64::from(s)),
            status: Status::Queued,
            file: None,
            poll: None,
            event: None,
            id: Some(id),
            reply_to,
            once: None,
            ..Default::default()
        });
        // Not saved means not sent: the caller keeps the text, and a retry
        // makes no second copy (audit 2026-12-06b, finding 2).
        if !self.persist() {
            self.data.contacts[i]
                .messages
                .retain(|m| !(m.mine && m.id == Some(id)));
            return Err(self.take_note());
        }
        self.deliver(i);
        Ok(())
    }

    /// Sends `text` to chat `i` at `at` (Unix seconds) instead of now (PLAN
    /// Q4). Kept only here; the relay sees a message only when it goes.
    pub fn send_later(&mut self, i: usize, text: &str, at: u64) -> Result<(), String> {
        let c = self.writable(i)?;
        if c.no_history {
            return Err("a chat without history keeps nothing for later".into());
        }
        let later = later(text, at)?;
        self.plan(|d| &mut d.contacts[i].later, later)
    }

    /// As `send_later`, for group `g`'s `#general` channel.
    pub fn send_group_later(&mut self, g: usize, text: &str, at: u64) -> Result<(), String> {
        self.send_group_later_in_channel(g, proto::GENERAL_CHANNEL, text, at)
    }

    /// As `send_group_later`, into one channel (ADR-074). Its id is kept even
    /// if the channel is removed before the time comes.
    pub fn send_group_later_in_channel(
        &mut self,
        g: usize,
        channel: [u8; 16],
        text: &str,
        at: u64,
    ) -> Result<(), String> {
        let mut later = later(text, at)?;
        later.channel = channel;
        self.check_group_channel_write(g, channel)?;
        self.plan(|d| &mut d.groups[g].later, later)
    }

    /// Reminds us of message `id` of chat `i` at `at` (PLAN Q4): listed
    /// with what waits to go later, kept only here, never sent.
    pub fn remind(&mut self, i: usize, id: u64, at: u64) -> Result<(), String> {
        let c = self.data.contacts.get(i).ok_or("no such chat")?;
        if c.no_history {
            return Err("a chat without history keeps nothing for later".into());
        }
        let l = reminder(&c.messages, id, at)?;
        self.plan(|d| &mut d.contacts[i].later, l)
    }

    /// As `remind`, in group `g`.
    pub fn remind_group(&mut self, g: usize, id: u64, at: u64) -> Result<(), String> {
        let group = self.data.groups.get(g).ok_or("no such group")?;
        let l = reminder(&group.messages, id, at)?;
        self.plan(|d| &mut d.groups[g].later, l)
    }

    /// Puts `l` on the list `list` picks; not saved means not planned.
    fn plan(
        &mut self,
        list: impl Fn(&mut Data) -> &mut Vec<data::Later>,
        l: data::Later,
    ) -> Result<(), String> {
        queue(list(&mut self.data), l.clone());
        if self.persist() {
            return Ok(());
        }
        let list = list(&mut self.data);
        if let Some(p) = list.iter().position(|x| *x == l) {
            list.remove(p);
        }
        Err("cannot save: nothing was planned".into())
    }

    /// When the reminders not pointed out yet come due, soonest first, in
    /// every chat and group: the alarms of an app frozen in the background
    /// (Android).
    pub fn reminders(&self) -> Vec<u64> {
        let contacts = self.data.contacts.iter().map(|c| &c.later);
        let groups = self.data.groups.iter().map(|g| &g.later);
        let mut at: Vec<u64> = contacts
            .chain(groups)
            .flatten()
            .filter(|l| l.remind && !l.rung)
            .map(|l| l.at)
            .collect();
        at.sort_unstable();
        at
    }

    /// Drops message `n` waiting to go later in chat `i`.
    pub fn cancel_later(&mut self, i: usize, n: usize) -> Result<(), String> {
        let c = self.data.contacts.get_mut(i).ok_or("no such chat")?;
        let gone = drop_later(&mut c.later, n)?;
        self.unplanned(|d| &mut d.contacts[i].later, n, gone)
    }

    /// As `cancel_later`, in group `g`.
    pub fn cancel_group_later(&mut self, g: usize, n: usize) -> Result<(), String> {
        let group = self.data.groups.get_mut(g).ok_or("no such group")?;
        let gone = drop_later(&mut group.later, n)?;
        self.unplanned(|d| &mut d.groups[g].later, n, gone)
    }

    /// Saves a list `gone` was taken from at `n`; not saved, it is put back:
    /// a cancel the disk did not take would come back at the next start.
    fn unplanned(
        &mut self,
        list: impl Fn(&mut Data) -> &mut Vec<data::Later>,
        n: usize,
        gone: data::Later,
    ) -> Result<(), String> {
        if self.persist() {
            return Ok(());
        }
        list(&mut self.data).insert(n, gone);
        Err("cannot save: it is still planned".into())
    }

    /// What waits to go later and is due: sent now, in order. One that
    /// cannot go (a blocked chat, a group left) is dropped with a note. A
    /// reminder that came due is pointed out once. Call it again whenever.
    pub fn send_due(&mut self) {
        let t = now();
        // Rung reminders, and dropped messages that could not go, are saved here.
        let mut dirty = false;
        for i in 0..self.data.contacts.len() {
            let c = &mut self.data.contacts[i];
            if let Some(at) = ring_due(&mut c.later, &c.messages, t) {
                dirty = true;
                self.happened.push(Happened::Reminder { key: c.key, at });
            }
            // One at a time: each send saves its removal with its outbox entry.
            while let Some(l) = next_due(&mut self.data.contacts[i].later, t) {
                if let Err(e) = self.send(i, &l.text) {
                    // A chat that still takes messages failed only to save:
                    // the message waits for the next try (audit 2026-12-06b, 3).
                    if self.writable(i).is_ok() {
                        queue(&mut self.data.contacts[i].later, l);
                        break;
                    }
                    self.note(format!("a message for later was not sent: {e}"));
                    dirty = true;
                }
            }
        }
        for g in 0..self.data.groups.len() {
            let group = &mut self.data.groups[g];
            if let Some(at) = ring_due(&mut group.later, &group.messages, t) {
                dirty = true;
                let group = group.id;
                self.happened.push(Happened::GroupReminder { group, at });
            }
            // ADR-074: a removed channel does not take the send. Its entry
            // stays in `later`, on disk, with its text and id for the user to
            // take back or cancel; it is not silently moved to `#general`.
            // Audit 2026-12-12, finding 3: never taken out, so no save loses it.
            loop {
                let group = &self.data.groups[g];
                // Audit 2026-12-13, finding 5: a timed mute holds sends for
                // later; they go once it ends instead of failing and vanishing.
                let muted = Self::member_muted(group, &self.identity_key(), t);
                let Some(n) = group.later.iter().position(|l| {
                    !l.remind
                        && !muted
                        && l.at <= t
                        // ADR-074 I16: a send for later waits out slow mode.
                        && group.slow_wait(l.channel, self.identity_key(), t).is_none()
                        && (l.channel == proto::GENERAL_CHANNEL
                            || group.left
                            || (group.channel_write_open(&l.channel)
                                && !group.restricted(l.channel, self.identity_key())))
                }) else {
                    break;
                };
                let l = self.data.groups[g].later.remove(n);
                match self.send_group_with_channel(g, &l.text, None, l.channel) {
                    Ok(_) => {}
                    // Not saved: it waits for the next try.
                    Err(GroupScriptError::State(_)) => {
                        queue(&mut self.data.groups[g].later, l);
                        break;
                    }
                    Err(e) => {
                        self.note(format!("a message for later was not sent: {}", e.message()));
                        dirty = true;
                    }
                }
            }
        }
        if dirty {
            self.persist();
        }
    }

    /// Whether chat `i` can answer, edit, delete and react (ADR-025): their
    /// app has said it reads these.
    pub fn rich(&self, i: usize) -> bool {
        // ADR-046: Notes answers to no older app.
        let c = &self.data.contacts[i];
        c.notes || c.ai || c.understands >= RICH_LEVEL
    }

    /// Message `m` of chat `i` as something to point at (ADR-025).
    fn target(&self, i: usize, m: usize) -> Result<Ref, String> {
        self.writable(i)?;
        if !self.rich(i) {
            return Err(OLDER_APP.into());
        }
        let msg = self.data.contacts[i]
            .messages
            .get(m)
            .ok_or("no such message")?;
        if msg.once.is_some() {
            return Err("a secret cannot be answered, changed or pinned".into());
        }
        match msg.id {
            Some(id) if !msg.deleted => Ok(Ref {
                id,
                theirs: !msg.mine,
            }),
            _ => Err("this message cannot be pointed at".into()),
        }
    }

    /// Queues `body` about our message `m` of chat `i`, unless the message
    /// itself has not gone yet.
    fn own_change(&mut self, i: usize, m: usize, body: Body) -> Result<(), String> {
        if self.target(i, m)?.theirs {
            return Err("only your own messages can be changed".into());
        }
        let c = &mut self.data.contacts[i];
        // An AI provider gets no edits; the message keeps the new text.
        if c.messages[m].status != Status::Queued && !c.ai {
            c.outbox.push(body);
        }
        Ok(())
    }

    /// New text for our message `m` of chat `i` (ADR-025).
    pub fn edit_message(&mut self, i: usize, m: usize, text: &str) -> Result<(), String> {
        if text.len() > proto::MAX_TEXT_BYTES {
            return Err("message too long".into());
        }
        if text.trim().is_empty() {
            return Err("an edit cannot be empty; delete the message instead".into());
        }
        let id = self.target(i, m)?.id;
        let body = Body::Edit {
            id,
            text: text.to_string(),
        };
        let was = self.data.contacts[i].clone();
        self.own_change(i, m, body)?;
        let msg = &mut self.data.contacts[i].messages[m];
        // Still queued: it goes out with the new text, as a first version.
        msg.edited = msg.status != Status::Queued;
        msg.replace_text(text.to_string());
        self.save_or_restore(i, was)?;
        self.deliver(i);
        Ok(())
    }

    /// Deletes our message `m` of chat `i` for both sides (ADR-025).
    pub fn delete_message(&mut self, i: usize, m: usize) -> Result<(), String> {
        let id = self.target(i, m)?.id;
        let was = self.data.contacts[i].clone();
        self.own_change(i, m, Body::Delete { id })?;
        let messages = &mut self.data.contacts[i].messages;
        match messages[m].status {
            // Never sent: as if it never was.
            Status::Queued => drop(messages.remove(m)),
            _ => messages[m].wipe(),
        }
        self.save_or_restore(i, was)?;
        self.ai_payloads.remove(&id);
        self.deliver(i);
        Ok(())
    }

    /// Audit 2026-12-13, finding 4: an unsaved change is put back and
    /// reported, or a restart would undo what the user was told was done.
    fn save_or_restore(&mut self, i: usize, was: Contact) -> Result<(), String> {
        if self.persist() {
            return Ok(());
        }
        self.data.contacts[i] = was;
        Err(self.take_note())
    }

    /// Clears chat `i`'s history on this device: the contact and our other
    /// devices keep theirs. What is on its way stays: a message not sent
    /// yet, a document still coming in. Dropped messages are wiped.
    pub fn clear_chat(&mut self, i: usize) -> Result<(), String> {
        let c = self.data.contacts.get_mut(i).ok_or("no such chat")?;
        let was = c.clone();
        c.messages.retain(on_its_way);
        c.unread = 0;
        // Not saved: put it back, or a restart would bring it back anyway
        // (audit 2026-12-07, finding 2).
        if !self.persist() {
            self.data.contacts[i] = was;
            return Err(self.take_note());
        }
        Ok(())
    }

    /// Deletes messages `rows` of chat `i` on this device only, as
    /// `clear_chat` does: what is on its way stays. How many went.
    pub fn delete_here(&mut self, i: usize, rows: &[usize]) -> Result<usize, String> {
        let c = self.data.contacts.get_mut(i).ok_or("no such chat")?;
        let was = c.clone();
        let n = drop_rows(&mut c.messages, rows);
        self.save_or_restore(i, was)?;
        Ok(n)
    }

    /// As `delete_here`, for group `g`, with their reactions.
    pub fn delete_group_here(&mut self, g: usize, rows: &[usize]) -> Result<usize, String> {
        let own = self.identity_key();
        let group = self.data.groups.get_mut(g).ok_or("no such group")?;
        let was = group.clone();
        let n = drop_rows(&mut group.messages, rows);
        group.prune_dropped(own, now());
        if !self.persist() {
            self.data.groups[g] = was;
            return Err(self.take_note());
        }
        Ok(n)
    }

    /// As `clear_chat`, for group `g`, with its reactions.
    pub fn clear_group_history(&mut self, g: usize) -> Result<(), String> {
        let own = self.identity_key();
        let group = self.data.groups.get_mut(g).ok_or("no such group")?;
        let was = group.clone();
        group.messages.retain(on_its_way);
        group.prune_dropped(own, now());
        group.unread = 0;
        group.channel_unread.clear();
        group.modlog.clear();
        group.modlog_dropped = 0;
        if !self.persist() {
            self.data.groups[g] = was;
            return Err(self.take_note());
        }
        Ok(())
    }

    /// Our reaction to message `m` of chat `i`, or none (ADR-025).
    pub fn react(&mut self, i: usize, m: usize, reaction: Option<u8>) -> Result<(), String> {
        if reaction.is_some_and(|r| r >= proto::REACTIONS) {
            return Err("no such reaction".into());
        }
        let target = self.target(i, m)?;
        let c = &mut self.data.contacts[i];
        c.messages[m].my_reaction = reaction;
        if !c.ai {
            c.outbox.push(Body::React { target, reaction });
        }
        self.persist();
        self.deliver(i);
        Ok(())
    }

    /// Whether chat `i` takes pins now (ADR-064): for the menu items.
    pub fn can_pin(&self, i: usize) -> bool {
        self.pin_checks(i).is_ok()
    }

    /// Chat `i` takes pins: writable, a person, and their app reads them (ADR-064).
    fn pin_checks(&self, i: usize) -> Result<(), String> {
        let c = self.writable(i)?;
        if c.notes || c.ai {
            return Err("pinning does nothing in this chat".into());
        }
        if c.understands < proto::PINS_LEVEL {
            return Err(OLDER_APP.into());
        }
        Ok(())
    }

    /// Pins message `m` of chat `i` for both sides (ADR-064).
    pub fn pin_message(&mut self, i: usize, m: usize) -> Result<(), String> {
        self.pin_checks(i)?;
        let target = self.target(i, m)?;
        self.queue_pin(i, Some(target))
    }

    /// Takes the pin of chat `i` off (ADR-064).
    pub fn unpin(&mut self, i: usize) -> Result<(), String> {
        self.pin_checks(i)?;
        if self.data.contacts[i].pin.and_then(|p| p.target).is_none() {
            return Err("nothing is pinned".into());
        }
        self.queue_pin(i, None)
    }

    /// The pin write goes to the contact and is applied here at once: a chat
    /// has no echo to wait for (ADR-064, section 4).
    fn queue_pin(&mut self, i: usize, target: Option<Ref>) -> Result<(), String> {
        let contact = self.data.contacts[i].key;
        let own = self.me_for(&self.data.contacts[i]);
        let last = self.data.contacts[i].pin.map_or(0, |p| p.at);
        let at = now().max(last.checked_add(1).ok_or("the pin ordering is exhausted")?);
        let new = data::Pin {
            at,
            by: data::QuoteAuthor::Mine,
            target: target.map(|r| {
                (
                    r.id,
                    if r.theirs {
                        data::QuoteAuthor::Member(contact)
                    } else {
                        data::QuoteAuthor::Mine
                    },
                )
            }),
        };
        let c = &mut self.data.contacts[i];
        data::apply_pin(&mut c.pin, new, &own);
        c.outbox.push(Body::Pin {
            target,
            author: None,
            at,
        });
        self.persist();
        self.deliver(i);
        Ok(())
    }

    /// The pinned message of chat `i`, while it is here and not deleted
    /// (ADR-064, section 5).
    pub fn pin_view(&self, i: usize) -> Option<data::MsgKey> {
        let c = self.data.contacts.get(i)?;
        let row = data::pinned_row(&c.messages, c.pin.as_ref()?)?;
        Some(data::MsgKey::of(&c.messages[row]))
    }

    /// The pin's target in chat `i` even when the bar hides: for "Unpin".
    pub fn has_pin(&self, i: usize) -> bool {
        self.data
            .contacts
            .get(i)
            .is_some_and(|c| c.pin.and_then(|p| p.target).is_some())
    }

    /// Queues a document to contact `i` (ADR-017); its chunks go out at the
    /// pace `send_chunks` allows.
    /// ADR-037: what the safety-number QR code of contact `i` holds. Capitals
    /// and digits only, so the code stays small (QR alphanumeric mode).
    pub fn safety_code(&self, i: usize) -> Option<String> {
        let c = self.data.contacts.get(i)?;
        let number = termchat_core::safety_number(&self.me_for(c), &c.key);
        Some(format!("{SAFETY_CODE}{}", number.replace(' ', "")))
    }

    /// ADR-037: a code scanned from the other screen. Equal: contact `i` is
    /// verified here and true. Anything else: false and nothing changes.
    pub fn verify_by_code(&mut self, i: usize, scanned: &str) -> bool {
        let scanned = scanned.trim();
        // Scanned text comes from outside: `get`, never a slice that could
        // split a character.
        let same = self.safety_code(i).is_some_and(|code| {
            let at = SAFETY_CODE.len();
            scanned
                .get(..at)
                .is_some_and(|start| start.eq_ignore_ascii_case(SAFETY_CODE))
                && scanned.get(at..) == code.get(at..)
        });
        if same {
            self.edit(i, |c| c.verified = true);
        }
        same
    }

    /// File name and plain text of chat `i`, for an export the person asked for.
    pub fn export_chat(&self, i: usize) -> Option<(String, String)> {
        let c = self.data.contacts.get(i)?;
        let them = clean(&self.name(c));
        let who = |m: &Msg| if m.mine { "you".into() } else { them.clone() };
        let title = format!("termchat.app chat with {them}");
        let name = safe_name(&format!("termchat-{them}-{}.txt", &utc_minute(now())[..10]));
        Some((name, export_text(&title, &c.messages, who)))
    }

    /// The same for group `g`, with each author's name.
    pub fn export_group(&self, g: usize) -> Option<(String, String)> {
        let group = self.data.groups.get(g)?;
        let who = |m: &Msg| match (m.mine, m.author) {
            (true, _) => "you".into(),
            (false, Some(k)) => group
                .display_name_of(&k)
                .unwrap_or_else(|| "someone".into()),
            (false, None) => "someone".into(),
        };
        let name = clean(group.name());
        let title = format!("termchat.app group {name}");
        let file = safe_name(&format!("termchat-{name}-{}.txt", &utc_minute(now())[..10]));
        Some((file, export_text(&title, &group.messages, who)))
    }

    /// Sends what `forwardable` gave into chat `i`, as a new message of ours:
    /// no mark of where it came from.
    pub fn forward(&mut self, i: usize, what: data::Forward) -> Result<(), String> {
        match what {
            data::Forward::Text(text) => self.send(i, &text),
            data::Forward::File(name, bytes) => self.send_file(i, &name, bytes),
        }
    }

    /// The same into group `g`.
    pub fn forward_group(&mut self, g: usize, what: data::Forward) -> Result<(), String> {
        self.forward_group_in_channel(g, proto::GENERAL_CHANNEL, what)
    }

    /// ADR-074: the same into one channel of group `g`; never silently moved.
    pub fn forward_group_in_channel(
        &mut self,
        g: usize,
        channel: [u8; 16],
        what: data::Forward,
    ) -> Result<(), String> {
        match what {
            data::Forward::Text(text) => self.send_group_in_channel(g, channel, &text),
            data::Forward::File(name, bytes) => {
                self.send_group_file_in_channel(g, channel, &name, bytes)
            }
        }
    }

    fn file_target(&self, i: usize) -> Result<&Contact, String> {
        if self.gone || self.leaving.is_some() {
            return Err("this account is closing".into());
        }
        let c = self.writable(i)?;
        // shortcut: Notes keep text only for now; documents in Notes need a
        // copy kept here to save (mine are dropped once sent). ADR-046 later.
        if c.notes {
            return Err("documents in Notes are not supported yet".into());
        }
        if c.ai {
            return Err("only text can go to the AI contact".into());
        }
        // ADR-043: an offer nobody has asked for yet does not hold the line.
        let busy = |m: &Msg| {
            m.mine
                && m.file
                    .as_ref()
                    .is_some_and(|f| f.held() && f.large.as_ref().is_none_or(|l| l.wanted))
        };
        if c.messages.iter().any(busy) {
            return Err("wait until the previous file is sent".into());
        }
        Ok(c)
    }

    pub fn send_file(&mut self, i: usize, name: &str, bytes: Vec<u8>) -> Result<(), String> {
        if bytes.len() > proto::MAX_FILE_BYTES as usize {
            let file = self.prepare_large_file(i, name, bytes.len())?.seal(bytes)?;
            return self.offer_large_file(i, file);
        }
        self.file_target(i)?;
        let name = name.trim();
        proto::check_file_name(name).map_err(|_| "this file name cannot be sent")?;
        if bytes.is_empty() {
            return Err("the file is empty".into());
        }
        let file = FileMsg::new(name, bytes.len() as u32, Some(bytes), None)?;
        self.queue_file(i, file)
    }

    /// Audit 2026-12-12, finding 6: a document the disk did not take is not
    /// queued, as `send_text` does.
    fn queue_file(&mut self, i: usize, file: FileMsg) -> Result<(), String> {
        let c = &self.data.contacts[i];
        let (key, expires_in) = (c.key, c.expires_in);
        let msg = Msg::outgoing_file(file, expires_in);
        self.data.contacts[i].messages.push(msg);
        if !self.persist() {
            self.data.contacts[i].messages.pop();
            return Err("could not save the document before sending".into());
        }
        match self.has_session(&key) {
            true => self.send_chunks(),
            false => self.claim(key),
        }
        Ok(())
    }

    /// Chunks we may send now: on the parts' budget if `fast` (ADR-047).
    fn tokens(&mut self, fast: bool) -> &mut f64 {
        match fast {
            true => &mut self.large_budget.0,
            false => &mut self.chunk_budget.0,
        }
    }

    /// Sends queued file chunks as the budget allows (ADR-017), one file per
    /// contact at a time. The last chunk's relay answer marks the file sent.
    fn send_chunks(&mut self) {
        large::refill(&mut self.chunk_budget, FILE_EVERY, FILE_BURST);
        self.held = Some(Vec::new());
        let mut sent = false;
        for i in 0..self.data.contacts.len() {
            let c = &self.data.contacts[i];
            let (key, expires_in) = (c.key, c.expires_in);
            let queued = |m: &Msg| {
                m.status == Status::Queued && m.file.as_ref().is_some_and(|f| f.large.is_none())
            };
            let Some(m) = c.messages.iter().position(queued) else {
                continue;
            };
            if c.blocked || c.left || !self.has_session(&key) {
                continue;
            }
            let fast = self.faster(i);
            if fast {
                large::refill(
                    &mut self.large_budget,
                    large::FASTER_EVERY,
                    large::FASTER_BURST,
                );
            }
            while *self.tokens(fast) >= 1.0 {
                let Some(f) = self.data.contacts[i].messages[m].file.as_mut() else {
                    break;
                };
                let Some(body) = f.next_chunk(expires_in) else {
                    break;
                };
                let file = f.id;
                // Counted before the send, so a restart never repeats a chunk.
                f.done += 1;
                let last = f.complete();
                *self.tokens(fast) -= 1.0;
                sent = true;
                // ADR-028: every device of theirs; ours hear of the first chunk.
                let first = matches!(body, Body::File { index: 0, .. });
                let result = self.transmit_each(&key, body, first);
                let msg = &mut self.data.contacts[i].messages[m];
                match result {
                    Ok(id) if last => msg.status = Status::Sending(id),
                    Ok(id) => {
                        self.chunks.insert(id, (key, file));
                        continue;
                    }
                    Err(e) => msg.status = Status::Failed(e),
                }
                if let Some(f) = msg.file.as_mut() {
                    f.data = None;
                }
                break;
            }
        }
        sent |= self.send_parts();
        self.release_held(sent);
        // ADR-027 amendment: documents in groups, from the same budget.
        self.send_group_chunks();
    }

    /// A chunk of our file to `key` was refused for good: the rest cannot
    /// make it whole, so it stops (ADR-020).
    fn file_failed(&mut self, key: &Ed25519Key, id: u32, why: String) {
        let Some(i) = self.index(key) else { return };
        // That document, not the first one still held (audit 2026-11-30 F5).
        let sending = |m: &Msg| m.mine && m.file.as_ref().is_some_and(|f| f.id == id && f.held());
        let Some(m) = self.data.contacts[i].messages.iter().position(sending) else {
            return;
        };
        let msg = &mut self.data.contacts[i].messages[m];
        // ADR-043: the receiver hears too, or it waits for parts that never come.
        if msg.file.as_ref().is_some_and(|f| f.large.is_some()) {
            return self.stop_large(i, m, true, Some(why));
        }
        msg.status = Status::Failed(why);
        for f in msg.file.iter_mut() {
            f.data = None;
            f.large
                .iter_mut()
                .for_each(|l| (l.held, l.stopped) = (false, true));
        }
        self.persist();
        self.sweep_spool();
    }

    /// Name and bytes of a received file `m` of contact `i` that is whole and
    /// not yet saved or discarded.
    /// Audit 2026-11-25, finding 3: the row of received document `id` now.
    /// Rows move as older messages expire, so a dialog keeps the id.
    pub fn file_row(&self, i: usize, id: u32) -> Option<usize> {
        file_row(&self.data.contacts.get(i)?.messages, id)
    }

    /// `file_row` in group `g`.
    pub fn group_file_row(&self, g: usize, id: u32) -> Option<usize> {
        file_row(&self.data.groups.get(g)?.messages, id)
    }

    pub fn file_bytes(&self, i: usize, m: usize) -> Option<(String, Vec<u8>)> {
        let (name, mut read) = self.document_read(i, m)?;
        Some((name, std::mem::take(&mut *read.read()?)))
    }

    /// ADR-044: the bytes of received image `m` of contact `i`, to decode
    /// with `picture::decode` off the interface thread.
    pub fn image_bytes(&self, i: usize, m: usize) -> Result<Vec<u8>, String> {
        self.image_read(i, m)?
            .read()
            .map(|mut bytes| std::mem::take(&mut *bytes))
            .ok_or_else(|| "no image to show".into())
    }

    pub fn image_read(&self, i: usize, m: usize) -> Result<DocumentRead, String> {
        let msg = self.data.contacts.get(i).and_then(|c| c.messages.get(m));
        if !msg.is_some_and(|msg| !msg.mine && msg.file.as_ref().is_some_and(FileMsg::viewable)) {
            return Err("no image to show".into());
        }
        Ok(self.document_read(i, m).ok_or("no image to show")?.1)
    }

    /// The newest received file of contact `i` that waits to be saved.
    pub fn unsaved_file(&self, i: usize) -> Option<usize> {
        let c = self.data.contacts.get(i)?;
        c.messages.iter().rposition(|m| {
            !m.mine
                && m.file
                    .as_ref()
                    .is_some_and(|f| (f.complete() && f.held()) || f.offered())
        })
    }

    /// Forgets the bytes of received file `m`; the line stays in the chat.
    pub fn discard_file(&mut self, i: usize, m: usize) {
        let msg = self
            .data
            .contacts
            .get_mut(i)
            .and_then(|c| c.messages.get_mut(m));
        if let Some(f) = msg.filter(|m| !m.mine).and_then(|m| m.file.as_mut()) {
            if f.large.is_some() {
                return self.drop_large(i, m);
            }
            f.data = None;
            self.persist();
        }
    }

    /// Writes received file `m` into `dir` under a name not taken yet, mode
    /// 0600, then forgets its bytes (ADR-017). Never overwrites a file.
    pub fn save_file(&mut self, i: usize, m: usize, dir: &Path) -> Result<PathBuf, String> {
        let (name, bytes) = self.file_bytes(i, m).ok_or("no file to save")?;
        let path = data::save_new(dir, &safe_name(&name), &bytes)
            .map_err(|e| format!("cannot save: {e}"))?;
        self.discard_file(i, m);
        Ok(path)
    }

    /// Switches Tor on or off and reconnects every identity; returns what to tell the user.
    pub fn toggle_tor(&mut self) -> String {
        if !self.data.tor && self.data.onion_url.is_none() {
            return "This relay has no onion URL, so Tor is not available.".into();
        }
        self.data.tor = !self.data.tor;
        if let Err(e) = self.relink() {
            self.data.tor = !self.data.tor;
            return e;
        }
        self.persist();
        match self.data.tor {
            true => {
                "Tor on: connecting only through Tor. The first connection takes 10-30 s.".into()
            }
            false => "Tor off: the relay and your provider now see your IP address.".into(),
        }
    }

    /// One connection per identity for all its contacts, or one per contact
    /// (ADR-023, section 7). Queues stay; only the connections change.
    pub fn set_shared_link(&mut self, on: bool) -> Result<String, String> {
        self.data.shared_link = on;
        if let Err(e) = self.relink() {
            self.data.shared_link = !on;
            self.relink()?;
            return Err(e);
        }
        self.persist();
        Ok(match on {
            true => "One connection for all contacts: less battery, but the relay sees which queues are yours.".into(),
            false => "A connection per contact: the relay cannot link your queues by connection.".into(),
        })
    }

    /// Every encrypted frame handed to a link was accepted or refused by its
    /// relay. A one-shot command (ADR-024) waits for this before it exits:
    /// a frame lost then leaves a hole in the peer's sequence, or a contact
    /// who never hears our queue.
    pub fn all_answered(&self) -> bool {
        // A dropped link answers nothing soon: waiting on it only stalls the exit.
        self.links
            .values()
            .all(|l| !l.connected || l.relay.unanswered() == 0)
    }

    /// Starts every link now instead of spread over 0-30 s (ADR-014): for a
    /// one-shot command (ADR-024), which is gone before a spread link comes.
    pub fn connect_now(&mut self) -> Result<(), String> {
        self.relink()
    }

    /// Every link is connected, not only the main identity's.
    pub fn all_connected(&self) -> bool {
        self.links.values().all(|l| l.connected)
    }

    /// Reconnects every link with the current settings.
    fn relink(&mut self) -> Result<(), String> {
        self.links.clear();
        self.connected = false;
        self.sync_links()
    }

    /// Replaces the bridge lines, one per line; empty turns bridges off
    /// (ADR-015). `Ok` says what happens now.
    pub fn set_bridges(&mut self, text: &str) -> Result<String, String> {
        let mut lines = Vec::new();
        let mut kinds: Vec<String> = Vec::new();
        let all = text.split(['\r', '\n']).map(str::trim);
        for (n, line) in all.filter(|l| !l.is_empty()).enumerate() {
            let line = line.trim_start_matches("Bridge ").trim();
            let Some(kind) = crate::bridge_transport(line) else {
                return Err(format!(
                    "line {}: not a bridge line termchat.app can use ({})",
                    n + 1,
                    crate::TRANSPORTS.join(", ")
                ));
            };
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
            // Pasting the same list twice must not double it.
            if !lines.iter().any(|l| l == line) {
                lines.push(line.to_string());
            }
        }
        if !lines.is_empty() && !cfg!(feature = "tor") {
            return Err("this build has no Tor support".into());
        }
        if lines != self.data.bridges {
            // Arti keeps the bridge lines in its folder in the clear. Stop
            // every link and move to a new folder; the old one is erased
            // below, once its client lets go.
            self.links.clear();
            crate::forget_tor();
            self.data.tor_generation += 1;
            let old = std::mem::replace(&mut self.data.bridges, lines);
            if let Err(e) = self.relink() {
                // Back to the old bridges, which worked: never off Tor.
                self.data.bridges = old;
                self.relink()?;
                return Err(e);
            }
        }
        self.persist();
        data::prune_tor_dirs(&self.path, self.data.tor_generation);
        let n = self.data.bridges.len();
        Ok(match (n, pt_program(&self.data)) {
            (0, _) => "No bridges: Tor connects directly to the Tor network.".into(),
            (_, None) => format!(
                "{n} bridge(s) saved, but lyrebird was not found: install it, or set its path."
            ),
            _ if !self.data.tor => format!("{n} bridge(s) saved; they are used once Tor is on."),
            _ => format!(
                "{n} bridge(s) ({}): Tor now enters only through them. The first connection can take a few minutes.",
                kinds.join(", ")
            ),
        })
    }

    /// The bridges, without their secrets: transport and address.
    pub fn bridges(&self) -> Vec<String> {
        let shown = |l: &String| l.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
        self.data.bridges.iter().map(shown).collect()
    }

    /// The main device has no backup yet. A linked device never needs one:
    /// a lost one is removed and another is linked (ADR-028).
    pub fn needs_backup(&self) -> bool {
        self.is_primary() && !self.data.backed_up
    }

    /// Writes a backup of the identities and contacts (no messages) to `to`.
    /// A duress password gives the copy its own erasing slot (ADR-003, amendment 2).
    pub fn backup(
        &mut self,
        to: &Path,
        password: &str,
        duress: Option<&str>,
    ) -> Result<(), String> {
        self.backup_inner(to, password, duress, true)
    }

    /// Android writes a temporary file first; it becomes the user's backup
    /// only after the shell copies it to the chosen document. Such a file is
    /// registered for wipe but must not yet make ADR-070 migration eligible.
    pub fn backup_staged(
        &mut self,
        to: &Path,
        password: &str,
        duress: Option<&str>,
    ) -> Result<(), String> {
        self.backup_inner(to, password, duress, false)
    }

    fn backup_inner(
        &mut self,
        to: &Path,
        password: &str,
        duress: Option<&str>,
        count_now: bool,
    ) -> Result<(), String> {
        if !self.is_primary() {
            return Err(
                "back up on your main device; a lost linked device is simply linked again".into(),
            );
        }
        if let Some(why) = password::weakness(password, &[&self.data.nickname]) {
            return Err(why);
        }
        // The state file is rewritten on the next save: a backup there is lost
        // (audit 2026-12-06, finding 2).
        if data::same_file(to, &self.path) {
            return Err("pick another file: that one holds the app's own data".into());
        }
        let duress = duress.filter(|d| !d.is_empty());
        if let Some(duress) = duress {
            if password::distance(password, duress) < DURESS_DISTANCE {
                return Err(format!(
                    "must differ from the backup password by at least {DURESS_DISTANCE} characters"
                ));
            }
            if let Some(why) = password::weakness(duress, &[password, &self.data.nickname]) {
                return Err(why);
            }
        }
        let mut key =
            create_file_key(password.as_bytes(), KdfParams::DEFAULT).map_err(|e| e.to_string())?;
        if let Some(duress) = duress {
            set_duress(&mut key, Some(duress.as_bytes())).map_err(|e| e.to_string())?;
        }
        let mut copy = self.data.clone();
        copy.backed_up = true;
        copy.strip_conversations();
        let states = (1..self.cores.len())
            .map(|s| self.core_at(s).without_sessions().export())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let app = copy.to_json(&states).map_err(|e| e.to_string())?;
        let bytes = self
            .core()
            .without_sessions()
            .save(&key, &app)
            .map_err(|e| e.to_string())?;
        data::write_atomic(to, &bytes).map_err(|e| e.to_string())?;
        if count_now {
            self.data.backed_up = true;
            self.persist();
        }
        data::remember_backup(&self.path, to, &bytes)
            .map_err(|e| format!("backup written, but a wipe will not know it: {e}"))
    }

    fn check_current(&self, current: &str) -> Result<(), String> {
        match device_state::load_state(&self.path, current.as_bytes(), self.device.as_ref()) {
            Ok(_) => Ok(()),
            Err(device_state::StateOpenError::Core(_)) => Err("current password is wrong".into()),
            Err(device_state::StateOpenError::Message(m)) => Err(m),
        }
    }

    /// Sets the duress password, or turns it off with `None`. `Ok` says what happened.
    pub fn set_duress(&mut self, current: &str, duress: Option<&str>) -> Result<String, String> {
        self.check_current(current)?;
        let mut key = self.key.clone();
        let Some(duress) = duress else {
            set_duress(&mut key, None).map_err(|e| e.to_string())?;
            self.save_under(key)?;
            return Ok("Duress password turned off.".into());
        };
        if password::distance(current, duress) < DURESS_DISTANCE {
            return Err(format!(
                "must differ from your password by at least {DURESS_DISTANCE} characters"
            ));
        }
        if let Some(why) = password::weakness(duress, &[current, &self.data.nickname]) {
            return Err(why);
        }
        set_duress(&mut key, Some(duress.as_bytes())).map_err(|e| e.to_string())?;
        self.save_under(key)?;
        Ok("Duress password set. Entering it at unlock erases everything.".into())
    }

    pub fn change_password(&mut self, current: &str, new: &str) -> Result<(), String> {
        self.check_current(current)?;
        if let Some(why) = password::weakness(new, &[current, &self.data.nickname]) {
            return Err(why);
        }
        if new == current {
            return Err("that is the current password".into());
        }
        // The duress password itself is unknown here, only its slot.
        if termchat_core::opens_duress(&self.key, new.as_bytes()).map_err(|e| e.to_string())? {
            return Err("that is your duress password".into());
        }
        // ADR-070 amendment 1: in version 1 an old copy with the old password
        // would still know the DEK, so it changes too. Version 2 keeps it: an
        // old copy there needs the platform key anyway (section 7).
        let key = if store::key_version(&self.key) == 1 {
            store::fresh_dek(&self.key, new.as_bytes())
        } else {
            let mut key = self.key.clone();
            termchat_core::rekey(&mut key, new.as_bytes()).map(|()| key)
        }
        .map_err(|e| e.to_string())?;
        self.save_under(key)
    }

    /// Saves under a changed file key and keeps it only if the state file
    /// took it: after an error the next routine save must not switch the
    /// password (audit 2026-12-06, finding 1).
    fn save_under(&mut self, key: FileKey) -> Result<(), String> {
        // ADR-070: in version 2 the public state header and body do not
        // change for a password/duress operation. The re-encrypted side file
        // is the commit point; writing it atomically is enough.
        if store::key_version(&key) == 2 {
            self.write_device_file(&key)?;
            self.key = key;
            return Ok(());
        }
        let old = std::mem::replace(&mut self.key, key);
        if self.persist() {
            return Ok(());
        }
        let why = self.take_note();
        // The rename can land before a later step (the folder's sync) fails.
        if std::fs::read(&self.path).is_ok_and(|f| store::written_with(&self.key, &f)) {
            return Ok(());
        }
        self.key = old;
        Err(why)
    }

    /// Adds a contact from an invite string and starts the handshake; its
    /// index. `incognito` talks to them from a new identity of its own
    /// (ADR-014). Their relay may be another one (ADR-023, decision 4).
    pub fn add(&mut self, invite: &str, incognito: bool) -> Result<usize, String> {
        let invite = Invite::decode(invite).map_err(|e| match e {
            proto::Error::UnsupportedVersion => {
                "this invite is from an older version; ask them for a new one".to_string()
            }
            e => format!("invalid invite: {e}"),
        })?;
        if !self.peer_addr_ok(&invite.relay_url, invite.onion_url.as_deref()) {
            return Err("invalid invite: its relay address cannot be used".into());
        }
        if self.data.tor && invite.onion_url.is_none() {
            return Err("their relay has no onion address, and Tor is on".into());
        }
        let key = invite.identity.ed25519;
        if self.slot_of(&key).is_some() {
            return Err("that is your own invite".into());
        }
        let existing = self.index(&key);
        if incognito && existing.is_some() {
            return Err("already a contact: incognito works only for someone new".into());
        }
        if let Some(i) = existing
            && self.data.contacts[i].theirs.is_some()
            && self.has_session(&key)
        {
            return Err("already a contact".into());
        }
        let slot = match (incognito, existing) {
            (true, _) => self.new_profile("", None)?,
            (false, Some(i)) => self
                .slot_for(&self.data.contacts[i].key)
                .ok_or(MISSING_PROFILE)?,
            (false, None) => 0,
        };
        let added = self.core_at(slot).add_contact(&invite.identity);
        if let Err(e) = added {
            if incognito {
                let p = self.data.profiles[slot - 1].key;
                self.retire(&p);
            }
            return Err(format!("invalid invite: {e}"));
        }
        // A contact asking again (a lost request, or the move to queues,
        // ADR-023): old sessions cannot write to an invite queue, which reads
        // only pre-key messages. Their name and history stay.
        self.core_at(slot).forget_sessions(&key);
        // Adding their invite is how a rejection is taken back.
        self.data.rejected.retain(|k| *k != key);
        let i = match existing {
            Some(i) => i,
            None => self.data.push_person(Contact {
                key,
                added_at: now(),
                profile: (slot > 0).then(|| self.data.profiles[slot - 1].key),
                next_client_id: getrandom::u64().unwrap_or(0) >> 2,
                ..Default::default()
            }),
        };
        let c = &mut self.data.contacts[i];
        c.request_pending = true;
        c.invite_code = Some(invite.code);
        c.theirs = None;
        c.their_invite = Some(Addr {
            relay_url: invite.relay_url,
            onion_url: invite.onion_url,
            send_id: invite.queue,
        });
        // They learn our queue right after the request.
        c.offer_pending = c.mine.is_some();
        self.persist();
        self.sync_links()?;
        self.ensure_queue(key);
        self.claim(key);
        Ok(i)
    }

    /// The local name, or else the nickname they chose; empty if neither.
    fn base_name(&self, c: &Contact) -> String {
        let nick = self
            .slot_for(&c.key)
            .and_then(|s| self.core_at(s).nickname(&c.key).map(str::to_owned));
        clean(&c.petname.clone().or(nick).unwrap_or_default())
    }

    /// The one contact `query` names, for the command line (ADR-024): its
    /// name as shown here, the name without the fingerprint part, or the
    /// start of the fingerprint (at least 5 digits, spaces ignored). More
    /// than one match is an error, so a message never goes to the wrong one.
    pub fn find(&self, query: &str) -> Result<usize, String> {
        let q = query.trim();
        let digits: String = q.chars().filter(|c| !c.is_whitespace()).collect();
        let by_fingerprint = digits.len() >= 5 && digits.chars().all(|c| c.is_ascii_digit());
        let lower = q.to_lowercase();
        let hits: Vec<usize> = (0..self.data.people())
            .filter(|&i| {
                let c = &self.data.contacts[i];
                match by_fingerprint {
                    true => termchat_core::fingerprint(&c.key)
                        .chars()
                        .filter(|c| !c.is_whitespace())
                        .collect::<String>()
                        .starts_with(&digits),
                    false => {
                        !lower.is_empty()
                            && (self.name(c).to_lowercase() == lower
                                || self.base_name(c).to_lowercase() == lower)
                    }
                }
            })
            .collect();
        match hits.as_slice() {
            [i] => Ok(*i),
            [] => Err(format!("no contact called \"{}\"", clean(q))),
            many => Err(format!(
                "\"{}\" matches {} contacts ({}); use more of the fingerprint",
                clean(q),
                many.len(),
                many.iter()
                    .map(|&i| self.name(&self.data.contacts[i]))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }

    /// Messages that arrived since the last call, and what the contact did
    /// to messages since (ADR-025), for `termchat recv` (ADR-024): oldest
    /// first, each with its contact's index, and marked as taken. A file
    /// counts once it is whole. A request not yet accepted shows nothing, as
    /// in the apps (ADR-007).
    pub fn take_new(&mut self, from: Option<usize>) -> Vec<(usize, Msg, Fetched)> {
        let mut out = Vec::new();
        for i in 0..self.data.people() {
            if from.is_some_and(|f| f != i) || self.is_request(&self.data.contacts[i].key) {
                continue;
            }
            for m in &mut self.data.contacts[i].messages {
                let whole = m.file.as_ref().is_none_or(|f| f.complete());
                if m.unfetched && whole {
                    m.unfetched = false;
                    out.push((i, m.clone(), Fetched::Message));
                }
                let changes = std::mem::take(&mut m.changes);
                for (happened, what) in [
                    (changes.edit, Fetched::Edit),
                    (changes.delete, Fetched::Delete),
                    (changes.react, Fetched::React),
                    (changes.delivered, Fetched::Delivered),
                    (changes.read, Fetched::Read),
                ] {
                    if happened {
                        out.push((i, m.clone(), what));
                    }
                }
            }
        }
        if !out.is_empty() {
            self.persist();
        }
        out.sort_by_key(|(_, m, _)| m.at);
        out
    }

    /// What the contact is called here. Names are chosen by the peer, so an
    /// unverified contact, or one whose name collides with another contact or with
    /// ours, also shows the start of its fingerprint: "Alice·48213" (ADR-007).
    pub fn name(&self, c: &Contact) -> String {
        if c.notes {
            return "Notes".into();
        }
        if c.ai {
            return c
                .petname
                .as_deref()
                .map(clean)
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "AI".into());
        }
        let base = |c: &Contact| self.base_name(c);
        let fp = termchat_core::fingerprint(&c.key);
        let name = base(c);
        if name.is_empty() {
            return fp[..5].to_string();
        }
        // O(contacts) per name, O(n²) per frame; cache if lists grow large.
        let collides = name == clean(&self.data.nickname)
            || self
                .data
                .contacts
                .iter()
                .any(|o| o.key != c.key && base(o) == name);
        match !c.verified || collides || mixed_scripts(&name) {
            true => format!("{name}·{}", &fp[..5]),
            false => name,
        }
    }

    /// Where the relay should wake us for `who`'s queue (one of our
    /// identities, or a contact); `None` stops it. Every queue has its own
    /// endpoint, or the relay could link them by it (ADR-012, ADR-023).
    pub fn set_push(&mut self, who: &Ed25519Key, endpoint: Option<String>) {
        let Some(push) = self.push_mut(who) else {
            return;
        };
        *push = endpoint;
        self.persist();
        self.tell_push(who);
    }

    fn tell_push(&mut self, who: &Ed25519Key) {
        let (Some(q), Some(endpoint)) = (
            self.queue_of(who).cloned(),
            self.push_mut(who).map(|p| p.clone()),
        ) else {
            return;
        };
        self.send_home(
            who,
            ClientFrame::SetPush {
                recv_id: q.recv_id,
                token: q.token,
                endpoint,
            },
        );
    }

    /// This version's notes were not opened yet, or a newer one is out.
    pub fn news_unread(&self) -> bool {
        self.update.is_some() || self.data.news_seen != env!("CARGO_PKG_VERSION")
    }

    /// Marks this version's notes as read.
    pub fn news_seen(&mut self) {
        self.data.news_seen = env!("CARGO_PKG_VERSION").into();
        self.persist();
    }

    /// Archived first (owner, 2026-11-22), then pinned, then most recent.
    pub fn resort(&mut self) {
        // ADR-046 amendment 1: Notes stays last among the people, so they
        // keep one run of indices and the apps draw Notes apart, on top.
        self.data.contacts.sort_by_key(|c| {
            (
                c.own,
                c.notes,
                !c.archived,
                !c.pinned,
                std::cmp::Reverse(c.last_at()),
            )
        });
    }
}

/// One notice per chat, redrawn only when the count changes: the tracker reports
/// the same gap with every later message, and a file is many messages.
/// ADR-030 amendment 1: the line for chat `c`, with the likeliest reason.
fn show_missed(c: &mut Contact, missed: u64, away: Option<(u64, u64)>) {
    let reason = missing_reason(last_heard(&c.messages), c.queue_lost_at, away, true);
    show_missed_in(&mut c.messages, &mut c.missed, missed, reason);
}

/// When the newest message from them before this second came: the gap lies
/// between it and now.
pub(crate) fn last_heard(messages: &[Msg]) -> u64 {
    let now = now();
    messages
        .iter()
        .filter(|m| !m.mine && m.status != Status::System && m.at < now)
        .map(|m| m.at)
        .max()
        .unwrap_or(0)
}

/// ADR-030 amendment 1, section 5: the first reason that fits, by time only.
pub(crate) fn missing_reason(
    heard: u64,
    lost: Option<u64>,
    away: Option<(u64, u64)>,
    chat: bool,
) -> &'static str {
    match () {
        _ if chat && lost.is_some_and(|at| at > heard) => "the relay lost this chat's queue",
        _ if away.is_some_and(|(_, to)| to > heard) => {
            "you were offline longer than the relay keeps messages (14 days)"
        }
        _ => "reason unknown: the relay or the network may have lost them",
    }
}

/// The same for a group (ADR-030, section 6) or a chat.
pub(crate) fn show_missed_in(messages: &mut Vec<Msg>, shown: &mut u64, missed: u64, why: &str) {
    show_count(messages, shown, missed, MISSING_SUFFIX, &format!(": {why}"));
}

/// ADR-030 amendment 1: authentic messages this version could not read.
pub(crate) fn show_unreadable_in(messages: &mut Vec<Msg>, shown: &mut u64, n: u64) {
    show_count(messages, shown, n, UNREADABLE_SUFFIX, UNREADABLE_TAIL);
}

/// One system line "⚠ N{marker}{tail}", replaced when `n` changes.
fn show_count(messages: &mut Vec<Msg>, shown: &mut u64, n: u64, marker: &str, tail: &str) {
    if n == *shown {
        return;
    }
    *shown = n;
    // Lines from before amendment 1 end with the marker; later ones go on.
    messages.retain(|m| !(m.status == Status::System && m.text.contains(marker)));
    if n > 0 {
        // The number comes from the peer's `seq`; do not let it look alarming on purpose.
        let n = match n {
            0..=9999 => n.to_string(),
            _ => "over 9999".to_string(),
        };
        messages.push(Msg {
            mine: false,
            text: format!("⚠ {n}{marker}{tail}"),
            at: now(),
            expires_at: None,
            status: Status::System,
            file: None,
            poll: None,
            event: None,
            unfetched: false,
            once: None,
            ..Default::default()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ADR-056: a puzzle only after a refusal, over Tor, on a relay of 0.50.0 on.
    #[test]
    fn a_puzzle_is_asked_only_after_a_refusal_over_tor() {
        let later = CREATE_WAIT * 2;
        let new = Some(PUZZLE_RELAY);
        assert_eq!(ask_queue(later, true, new), ClientFrame::GetPuzzle);
        for (wait, tor, relay) in [
            (CREATE_WAIT, true, new),
            (later, false, new),
            (later, true, Some((0, 49, 9))),
            (later, true, None),
        ] {
            assert_eq!(ask_queue(wait, tor, relay), ClientFrame::CreateQueue);
        }
    }

    /// Review 2026-11c, findings 3 and 7: what a peer may name as a relay.
    #[test]
    fn a_peer_cannot_point_us_at_this_machine_or_a_plain_socket() {
        let ours = "wss://relay.termchat.app/";
        assert!(peer_addr_ok(ours, "wss://relay.example/", None));
        assert!(peer_addr_ok(
            ours,
            "wss://relay.example/",
            Some("ws://abc.onion/")
        ));
        assert!(!peer_addr_ok(ours, "ws://relay.example/", None));
        assert!(!peer_addr_ok(ours, "ws://127.0.0.1:6379/", None));
        assert!(!peer_addr_ok(ours, "ws://localhost/admin?x=1", None));
        assert!(!peer_addr_ok(
            ours,
            "wss://relay.example/",
            Some("ws://relay.example/")
        ));
        // Our own relay on this machine (tests, a relay beside us): fine.
        assert!(peer_addr_ok(
            "ws://127.0.0.1:8090/",
            "ws://127.0.0.1:8091/",
            None
        ));
    }

    #[test]
    fn a_gap_shows_one_notice_that_follows_the_count() {
        let mut c = Contact::default();
        let notices =
            |c: &Contact| -> Vec<String> { c.messages.iter().map(|m| m.text.clone()).collect() };
        let unknown = "⚠ 1 message(s) missing so far: reason unknown: the relay or the network may have lost them";
        show_missed(&mut c, 1, None);
        for _ in 0..10 {
            show_missed(&mut c, 1, None);
        }
        assert_eq!(notices(&c), [unknown]);
        show_missed(&mut c, 2, None);
        assert_eq!(notices(&c)[0], unknown.replace("⚠ 1", "⚠ 2"));
        show_missed(&mut c, 0, None);
        assert!(c.messages.is_empty());
        // A line from before amendment 1 is replaced too.
        let mut old = Msg::default();
        old.text = "⚠ 3 message(s) missing so far".into();
        old.status = Status::System;
        c.messages.push(old);
        c.missed = 3;
        show_unreadable_in(&mut c.messages, &mut c.unreadable, 2);
        show_missed(&mut c, 1, None);
        assert_eq!(
            notices(&c),
            [
                "⚠ 2 message(s) could not be read, probably a newer format. Update termchat.app",
                unknown
            ]
        );
    }

    /// Audit 2026-12-08, finding 3: a reminder of a message whose timer ran
    /// out goes without ringing, whatever order the timers run in.
    #[test]
    fn an_expired_message_rings_no_reminder() {
        let mut m = Msg::default();
        m.id = Some(5);
        m.expires_at = Some(100);
        let later = data::Later {
            at: 90,
            remind: true,
            of: Some(5),
            ..Default::default()
        };
        let mut list = vec![later.clone()];
        assert_eq!(ring_due(&mut list, std::slice::from_ref(&m), 120), None);
        assert!(list.is_empty());
        let mut list = vec![later];
        assert_eq!(ring_due(&mut list, &[m], 95), Some(90));
    }

    /// ADR-030 amendment 1, section 5: the first reason that fits, by time.
    #[test]
    fn the_missing_reason_goes_by_what_happened_since_last_heard() {
        let unknown = "reason unknown: the relay or the network may have lost them";
        let lost = "the relay lost this chat's queue";
        let away = "you were offline longer than the relay keeps messages (14 days)";
        assert_eq!(missing_reason(100, None, None, true), unknown);
        assert_eq!(missing_reason(100, Some(50), Some((10, 90)), true), unknown);
        assert_eq!(missing_reason(100, Some(150), Some((10, 200)), true), lost);
        assert_eq!(missing_reason(100, Some(150), Some((10, 200)), false), away);
        assert_eq!(missing_reason(100, None, Some((10, 200)), true), away);
        let msg = |at, mine| {
            let mut m = Msg::default();
            m.at = at;
            m.mine = mine;
            m
        };
        let mut m = msg(5, false);
        let (mine, now) = (msg(9, true), msg(now(), false));
        assert_eq!(last_heard(&[m.clone(), mine, now]), 5);
        m.status = Status::System;
        assert_eq!(last_heard(&[m]), 0);
    }

    /// Audit 2026-11-25, finding 3: a document is found by its id after an
    /// older message expired, never by the row it had.
    #[test]
    fn a_document_is_found_by_id_after_rows_move() {
        let doc = |id, mine| {
            let mut m = Msg::default();
            m.mine = mine;
            let mut f = FileMsg::default();
            f.id = id;
            m.file = Some(f);
            m
        };
        let mut msgs = vec![doc(1, false), doc(2, false), doc(3, true)];
        assert_eq!(file_row(&msgs, 2), Some(1));
        msgs.remove(0);
        assert_eq!(file_row(&msgs, 2), Some(0));
        assert_eq!(file_row(&msgs, 1), None);
        assert_eq!(file_row(&msgs, 3), None, "only documents we received");
    }

    #[test]
    fn spans_round_down() {
        assert_eq!(span(59 * 60), "59m");
        assert_eq!(span(2 * 3600), "2h");
        assert_eq!(span(3 * 86_400 + 5), "3d");
        assert_eq!(age(now()), "now");
    }

    /// ADR-064: a chat with an older app never gets a pin; one that reads
    /// them pins, unpins and orders the writes ahead of the last one.
    #[tokio::test]
    async fn a_pin_waits_for_an_app_that_reads_it() {
        let (mut e, dir) = offline("pinlevel");
        let mut bob = contact(5, "Bob");
        bob.their_invite = Some(Addr {
            relay_url: "ws://127.0.0.1:9/".into(),
            onion_url: None,
            send_id: [1; 16],
        });
        let i = e.data.push_person(bob);
        e.data.contacts[i].understands = proto::PINS_LEVEL - 1;
        e.data.contacts[i].messages.push(Msg {
            mine: false,
            text: "hi".into(),
            at: now(),
            expires_at: None,
            status: Status::Received,
            file: None,
            poll: None,
            event: None,
            unfetched: false,
            id: Some(7),
            once: None,
            ..Default::default()
        });
        assert!(e.pin_message(i, 0).is_err());
        assert!(e.data.contacts[i].outbox.is_empty());
        assert_eq!(e.data.contacts[i].pin, None);
        e.data.contacts[i].understands = proto::PINS_LEVEL;
        e.pin_message(i, 0).unwrap();
        let pin = e.data.contacts[i].pin.unwrap();
        assert_eq!(
            pin.target,
            Some((7, crate::data::QuoteAuthor::Member([5; 32])))
        );
        assert!(matches!(
            e.data.contacts[i].outbox.last(),
            Some(Body::Pin {
                target: Some(_),
                author: None,
                ..
            })
        ));
        let pin_at = pin.at;
        e.unpin(i).unwrap();
        let pin = e.data.contacts[i].pin.unwrap();
        assert_eq!(pin.target, None);
        assert!(pin.at > pin_at, "the unpin orders after the pin");
        assert!(matches!(
            e.data.contacts[i].outbox.last(),
            Some(Body::Pin { target: None, at, .. }) if *at == pin.at
        ));
        assert!(e.unpin(i).is_err(), "nothing pinned any more");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ADR-065/062: two authors may use one group message id; the pin row
    /// keeps the target author from the exact row, and a repeated echo does
    /// not repeat the row.
    #[tokio::test]
    async fn a_group_pin_row_keeps_the_author_apart_from_the_id() {
        let (mut e, dir) = offline("pinmodlog");
        let own = e.me();
        let (alice, bob) = ([2; 32], [3; 32]);
        let member = |key, reader| termchat_core::proto::RosterMember {
            ed25519: key,
            curve25519: key,
            nickname: "m".into(),
            reader,
        };
        e.data.groups.push(crate::data::Group {
            roster: Some(termchat_core::proto::Roster {
                group: [7; 16],
                no: 1,
                admin: own,
                name: "g".into(),
                members: vec![
                    member(own, [1; 16]),
                    member(alice, [2; 16]),
                    member(bob, [3; 16]),
                ],
                expires_in: None,
                signature: [0; 64],
            }),
            ..Default::default()
        });
        let g = 0;
        for author in [alice, bob] {
            e.data.groups[g].messages.push(Msg {
                mine: false,
                text: "same id".into(),
                at: now(),
                expires_at: None,
                status: Status::Received,
                file: None,
                poll: None,
                event: None,
                unfetched: false,
                author: Some(author),
                id: Some(3),
                once: None,
                ..Default::default()
            });
        }
        e.pin_group_message(g, 1).unwrap();
        let body = e.data.groups[g].outbox.last().cloned().unwrap();
        assert!(matches!(
            body,
            Body::Pin { target: Some(r), author: Some(a), .. }
                if r.id == 3 && r.theirs && a == bob
        ));
        e.group_body(g, e.me(), body.clone());
        e.group_body(g, e.me(), body);
        let rows: Vec<_> = e.data.groups[g]
            .modlog
            .iter()
            .filter(|row| matches!(row.event, crate::data::ModLogEvent::MessagePinned { .. }))
            .collect();
        assert_eq!(rows.len(), 1, "the echo is written exactly once");
        assert!(matches!(
            rows[0].event,
            crate::data::ModLogEvent::MessagePinned { by, target, .. }
                if by == own && target == (3, bob)
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ADR-064: the main admin pins and unpins in a group, the undo is kept
    /// while the write waits, and a roster taking the role away drops what
    /// never went out.
    #[tokio::test]
    async fn a_groups_pin_and_its_rollback() {
        let (mut e, dir) = offline("pingroup");
        let own = e.me();
        e.data.groups.push(crate::data::Group {
            roster: Some(termchat_core::proto::Roster {
                group: [7; 16],
                no: 0,
                admin: own,
                name: "g".into(),
                members: Vec::new(),
                expires_in: None,
                signature: [0; 64],
            }),
            ..Default::default()
        });
        let g = 0;
        assert!(e.can_pin_group(g));
        e.data.groups[g].messages.push(Msg {
            mine: true,
            text: "hello".into(),
            at: now(),
            expires_at: None,
            status: Status::Sent,
            file: None,
            poll: None,
            event: None,
            unfetched: false,
            id: Some(3),
            once: None,
            ..Default::default()
        });
        e.pin_group_message(g, 0).unwrap();
        let pin = e.data.groups[g].pin.unwrap();
        assert_eq!(pin.target, Some((3, crate::data::QuoteAuthor::Mine)));
        assert!(matches!(
            e.data.groups[g].outbox.last(),
            Some(Body::Pin { target: Some(r), author: Some(a), .. }) if r.id == 3 && !r.theirs && *a == own
        ));
        assert_eq!(e.data.groups[g].pin_undo, Some(None));
        assert!(e.group_pin_view(g).is_some());
        // A member is not the main admin.
        e.data.groups[g].roster.as_mut().unwrap().admin = [4; 32];
        assert!(!e.can_pin_group(g));
        assert!(e.pin_group_message(g, 0).is_err());
        // The role gone: the unsent pin leaves the outbox, the register goes
        // back to nothing, and a sent one would have stayed.
        e.drop_pins_if_not_main(g);
        assert!(
            e.data.groups[g]
                .outbox
                .iter()
                .all(|b| !matches!(b, Body::Pin { .. }))
        );
        assert_eq!(e.data.groups[g].pin, None);
        assert_eq!(e.data.groups[g].pin_undo, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ADR-064, section 5: the bar follows the message, not the register;
    /// unknown, deleted and cleared targets hide it, and in a group the same
    /// id from two authors picks the one the pin names.
    #[test]
    fn a_pin_resolves_its_target_live() {
        let msg = |id, mine, key: u8, text: &str| Msg {
            mine,
            text: text.into(),
            at: now(),
            expires_at: None,
            status: Status::Sent,
            file: None,
            poll: None,
            event: None,
            unfetched: false,
            id: Some(id),
            author: if mine { None } else { Some([key; 32]) },
            once: None,
            ..Default::default()
        };
        let mut msgs = vec![msg(9, false, 1, "ann"), msg(9, false, 2, "bob")];
        let pin = crate::data::Pin {
            at: 1,
            by: crate::data::QuoteAuthor::Member([1; 32]),
            target: Some((9, crate::data::QuoteAuthor::Member([2; 32]))),
        };
        let row = crate::data::pinned_row(&msgs, &pin).unwrap();
        assert_eq!(msgs[row].text, "bob", "the same id, the other author");
        // Unknown target: no row. Deleted: no row. Unpin: no row.
        let mut unknown = pin;
        unknown.target = Some((42, crate::data::QuoteAuthor::Member([2; 32])));
        assert_eq!(crate::data::pinned_row(&msgs, &unknown), None);
        msgs[1].deleted = true;
        assert_eq!(crate::data::pinned_row(&msgs, &pin), None);
        msgs[1].deleted = false;
        assert!(crate::data::pinned_row(&msgs, &pin).is_some());
        msgs.clear();
        assert_eq!(crate::data::pinned_row(&msgs, &pin), None);
        let unpinned = crate::data::Pin {
            target: None,
            ..pin
        };
        assert_eq!(crate::data::pinned_row(&msgs, &unpinned), None);
        // In a chat their messages carry no author key: any of theirs matches.
        let mut chat = vec![{
            let mut m = msg(5, false, 9, "theirs");
            m.author = None;
            m
        }];
        let chat_pin = crate::data::Pin {
            target: Some((5, crate::data::QuoteAuthor::Member([3; 32]))),
            ..pin
        };
        assert_eq!(crate::data::pinned_row(&chat, &chat_pin), Some(0));
        chat[0].mine = true;
        assert_eq!(crate::data::pinned_row(&chat, &chat_pin), None);
    }

    #[test]
    fn names_mixing_scripts_are_flagged() {
        assert!(mixed_scripts("\u{0410}lice")); // Cyrillic А, then Latin
        assert!(mixed_scripts("b\u{03BF}b")); // Greek ο between Latin b
        assert!(!mixed_scripts("Alice 42"));
        assert!(!mixed_scripts("Ёжик 🦔"));
        assert!(!mixed_scripts("Ζωή"));
    }

    #[test]
    fn message_text_keeps_lines_but_not_bidi_overrides() {
        assert_eq!(clean_text("a\u{202E}b\nc\u{0007}d"), "ab\ncd");
    }

    #[tokio::test]
    async fn fallback_key_rotates_by_age_whatever_the_relay_says() {
        let dir = std::env::temp_dir().join(format!("termchat-fallback-{}", std::process::id()));
        let setup = Setup {
            relay_url: "ws://127.0.0.1:9/",
            onion_url: None,
            tor: false,
            nickname: "alice",
            password: "correct horse battery staple violin",
        };
        let mut e = Engine::setup(&dir.join("state"), &setup).unwrap();
        let me = e.me();
        e.data.invite_queue = Some(Queue {
            relay_url: setup.relay_url.into(),
            onion_url: None,
            recv_id: [1; 16],
            send_id: [2; 16],
            token: [3; 32],
        });
        let link = Link {
            who: me,
            relay: setup.relay_url.into(),
        };
        // The relay never admits the fallback key was used.
        let count = |e: &mut Engine| {
            let frame = ServerFrame::KeyCount {
                recv_id: [1; 16],
                one_time_left: 50,
                fallback_used: false,
            };
            e.on_relay((link.clone(), Event::Frame(frame)));
        };
        count(&mut e);
        let made = e.data.fallback_since;
        assert!(e.data.fallback_published && made.is_some());
        // Young and unused: it stays.
        count(&mut e);
        assert_eq!(
            (e.data.fallback_since, e.data.old_fallback_since),
            (made, None)
        );

        // Eight days old: replaced, and the one before it is kept for now.
        let old = Some(now() - 8 * 86_400);
        e.data.fallback_since = old;
        count(&mut e);
        assert!(e.data.fallback_since >= made && e.data.old_fallback_since.is_some());
        // Old again while the previous key is still kept: no second rotation.
        e.data.fallback_since = old;
        count(&mut e);
        e.tick();
        assert_eq!(e.data.fallback_since, old);

        // The previous key is forgotten, and the relay says nothing at all:
        // the timer replaces the key, but only while connected.
        e.data.old_fallback_since = None;
        e.tick();
        assert_eq!(e.data.fallback_since, old);
        e.links.get_mut(&link).unwrap().connected = true;
        e.tick();
        assert!(e.data.fallback_since >= made && e.data.old_fallback_since.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    pub(super) fn offline(name: &str) -> (Box<Engine>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("termchat-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let setup = Setup {
            relay_url: "ws://127.0.0.1:9/",
            onion_url: None,
            tor: false,
            nickname: "me",
            password: "correct horse battery staple violin",
        };
        (Engine::setup(&dir.join("state"), &setup).unwrap(), dir)
    }

    pub(super) fn contact(key: u8, petname: &str) -> Contact {
        Contact {
            key: [key; 32],
            petname: Some(petname.into()),
            verified: true,
            ..Contact::default()
        }
    }

    #[test]
    fn a_mention_is_the_whole_nickname_in_any_case() {
        assert!(mentions("@Ann look", "ann"));
        assert!(mentions("hi @ann, look", "Ann"));
        assert!(mentions("for @Ann Lee.", "Ann Lee"));
        assert!(mentions("@ann", "ann"));
        assert!(!mentions("@anna look", "ann"));
        assert!(!mentions("ann look", "ann"));
        assert!(!mentions("@ann_b", "ann"));
        assert!(!mentions("@", ""));
    }

    #[tokio::test]
    async fn a_message_for_later_goes_when_due_and_not_before() {
        let (mut e, dir) = offline("later");
        let i = e.index(&NOTES_KEY).unwrap();
        assert!(e.send_later(i, "past", now() - 1).is_err());
        assert!(e.send_later(i, "  ", now() + 60).is_err());
        e.send_later(i, "in a day", now() + 86_400).unwrap();
        e.send_later(i, "in an hour", now() + 3_600).unwrap();
        let texts = |e: &Engine| -> Vec<String> {
            e.data.contacts[i]
                .later
                .iter()
                .map(|l| l.text.clone())
                .collect()
        };
        assert_eq!(texts(&e), ["in an hour", "in a day"]);
        e.send_due();
        assert!(
            !e.data.contacts[i]
                .messages
                .iter()
                .any(|m| m.text == "in an hour")
        );
        e.data.contacts[i].later[0].at = now();
        e.send_due();
        assert!(
            e.data.contacts[i]
                .messages
                .iter()
                .any(|m| m.text == "in an hour")
        );
        assert_eq!(texts(&e), ["in a day"]);
        e.cancel_later(i, 0).unwrap();
        assert!(e.data.contacts[i].later.is_empty() && e.cancel_later(i, 0).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_reminder_rings_once_stays_listed_and_goes_with_its_message() {
        let (mut e, dir) = offline("remind");
        let i = e.index(&NOTES_KEY).unwrap();
        e.send(i, "call the bank").unwrap();
        e.send(i, "fades").unwrap();
        let id = |e: &Engine, n: usize| e.data.contacts[i].messages[n].id.unwrap();
        let last = e.data.contacts[i].messages.len() - 1;
        e.data.contacts[i].messages[last].expires_at = Some(now() + 60);
        assert!(e.remind(i, id(&e, last), now() + 60).is_err());
        assert!(e.remind(i, id(&e, last - 1), now() - 1).is_err());
        e.remind(i, id(&e, last - 1), now() + 3_600).unwrap();
        // No copy of the text: it is read from the message.
        let l = &e.data.contacts[i].later[0];
        assert!(l.text.is_empty());
        assert_eq!(later_text(l, &e.data.contacts[i].messages), "call the bank");
        let sent = e.data.contacts[i].messages.len();
        assert_eq!(e.reminders(), [e.data.contacts[i].later[0].at]);
        e.happened.clear();
        e.send_due();
        assert!(e.happened.is_empty());
        e.data.contacts[i].later[0].at = now();
        e.send_due();
        e.send_due();
        let rang = e.happened.iter();
        assert_eq!(
            rang.filter(|h| matches!(h, Happened::Reminder { .. }))
                .count(),
            1
        );
        // Never sent, still listed until dismissed, and nothing to wake for.
        assert_eq!(e.data.contacts[i].messages.len(), sent);
        assert!(e.data.contacts[i].later[0].rung);
        assert!(e.reminders().is_empty());
        e.data.contacts[i].messages[last - 1].wipe();
        e.send_due();
        assert!(e.data.contacts[i].later.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_group_thread_reply_points_at_its_root() {
        let (mut e, dir) = offline("group-thread-reply");
        let g = e.create_group("ops").unwrap();
        let author = [3; 32];
        let msg = |id, mine, at, reply_to| {
            let mut m = Msg::default();
            m.mine = mine;
            m.text = format!("m{id}");
            m.at = at;
            m.status = Status::Received;
            m.id = Some(id);
            m.reply_to = reply_to;
            m.author = (!mine).then_some(author);
            m
        };
        e.data.groups[g].messages.push(msg(1, false, 1, None));
        e.data.groups[g].messages.push(msg(
            2,
            false,
            2,
            Some(Ref {
                id: 1,
                theirs: true,
            }),
        ));
        e.data.groups[g].messages.push(msg(
            3,
            true,
            3,
            Some(Ref {
                id: 2,
                theirs: true,
            }),
        ));
        crate::data::bind_quotes(&mut e.data.groups[g].messages);
        let index = e.group_threads(g).unwrap();
        assert_eq!(index.replies(0), [1, 2]);
        e.reply_group_in_thread(g, 2, "in thread").unwrap();
        let sent = e.data.groups[g].messages.last().unwrap();
        assert_eq!(
            sent.reply_to,
            Some(Ref {
                id: 1,
                theirs: true
            })
        );
        // A deleted root keeps its thread open to answers.
        e.data.groups[g].messages[0].wipe();
        e.reply_group_in_thread(g, 1, "still in thread").unwrap();
        let sent = e.data.groups[g].messages.last().unwrap();
        assert_eq!(sent.reply_to.map(|r| r.id), Some(1));
        // A message nobody answered yet starts its own thread.
        e.data.groups[g].messages.push(msg(5, false, 5, None));
        let lone = e.data.groups[g].messages.len() - 1;
        e.reply_group_in_thread(g, lone, "first answer").unwrap();
        let sent = e.data.groups[g].messages.last().unwrap();
        assert_eq!(sent.reply_to.map(|r| r.id), Some(5));
        // A cleared history takes the threads with it.
        e.clear_group_history(g).unwrap();
        assert!(e.group_threads(g).unwrap().is_empty());
        let gone = e.data.groups[g].messages.len();
        assert!(e.reply_group_in_thread(g, gone, "no thread").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn due_messages_leave_the_list_one_at_a_time() {
        let at = |at, remind| data::Later {
            at,
            text: format!("{at}"),
            remind,
            ..Default::default()
        };
        let mut list = vec![at(1, true), at(2, false), at(3, false), at(9, false)];
        // Each send saves its own removal: the second waits in the list meanwhile.
        assert_eq!(next_due(&mut list, 5).map(|l| l.at), Some(2));
        assert_eq!(list.iter().map(|l| l.at).collect::<Vec<_>>(), [1, 3, 9]);
        assert_eq!(next_due(&mut list, 5).map(|l| l.at), Some(3));
        assert!(next_due(&mut list, 5).is_none());
    }

    #[tokio::test]
    async fn the_moderation_log_names_namesakes_as_the_contact_list_does() {
        // Audit 2026-12-07, finding 7.
        let (mut e, dir) = offline("modlog-names");
        e.data.push_person(contact(1, "Alex"));
        e.data.push_person(contact(2, "Alex"));
        let mut group = data::Group::default();
        group.modlog_push(
            1,
            data::ModLogEvent::Added {
                by: Some([1; 32]),
                member: [2; 32],
                roster: 1,
            },
        );
        e.data.groups.push(group);
        let row = &e.group_modlog(0)[0];
        let (a, b) = (e.index(&[1; 32]).unwrap(), e.index(&[2; 32]).unwrap());
        assert_eq!(row.actor, e.name(&e.data.contacts[a]));
        assert_eq!(
            row.subject.as_deref(),
            Some(e.name(&e.data.contacts[b]).as_str())
        );
        assert_ne!(row.actor, row.subject.clone().unwrap());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn clearing_a_chat_keeps_only_what_is_on_its_way() {
        use data::{FileMsg, Msg};
        let (mut e, dir) = offline("clear");
        e.data.push_person(contact(9, "bob"));
        let i = e.data.contacts.len() - 1;
        let msg = |text: &str, status| {
            let mut m = Msg::default();
            m.text = text.into();
            m.status = status;
            m
        };
        let mut coming = msg("half.bin", Status::Received);
        coming.file = Some(FileMsg {
            id: 1,
            name: "half.bin".into(),
            size: 40_000,
            done: 1,
            picture: false,
            data: Some(vec![1; 16_000]),
            large: None,
        });
        let c = &mut e.data.contacts[i];
        c.messages = vec![
            msg("read long ago", Status::Received),
            msg("sent", Status::Sent),
            msg("not sent yet", Status::Queued),
            coming,
        ];
        c.unread = 3;
        // A failed save clears nothing (audit 2026-12-07, finding 2).
        e.broken_disk = true;
        assert!(e.clear_chat(i).is_err());
        assert_eq!(e.data.contacts[i].messages.len(), 4);
        e.broken_disk = false;
        e.clear_chat(i).unwrap();
        let c = &e.data.contacts[i];
        let left: Vec<&str> = c.messages.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(left, ["not sent yet", "half.bin"]);
        assert_eq!(c.unread, 0);
        assert!(e.clear_chat(99).is_err());

        // Picked messages go the same way: the queued one stays.
        e.data.contacts[i].messages = vec![
            msg("one", Status::Received),
            msg("two", Status::Sent),
            msg("three", Status::Queued),
            msg("four", Status::Received),
        ];
        assert_eq!(e.delete_here(i, &[0, 2, 3]), Ok(2));
        let left: Vec<&str> = e.data.contacts[i]
            .messages
            .iter()
            .map(|m| m.text.as_str())
            .collect();
        assert_eq!(left, ["two", "three"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Audit 2026-12-06, finding 1: a password change the disk did not take
    /// is undone, so the next save keeps the old password.
    #[tokio::test]
    async fn password_change_that_was_not_saved_is_undone() {
        let (mut e, dir) = offline("rekey-unsaved");
        let old = "correct horse battery staple violin";
        let new = "purple elephant jumps quietly over";
        e.broken_disk = true;
        assert!(e.change_password(old, new).is_err());
        assert!(
            e.set_duress(old, Some("lantern orbit cactus melody rain"))
                .is_err()
        );
        e.broken_disk = false;
        assert!(e.persist());
        let file = std::fs::read(dir.join("state")).unwrap();
        assert!(store::open(old.as_bytes(), &file).is_ok());
        assert!(store::open(new.as_bytes(), &file).is_err());
        assert!(!termchat_core::opens_duress(&e.key, b"lantern orbit cactus melody rain").unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Audit 2026-12-06, finding 2: a backup onto the state file itself is refused.
    #[tokio::test]
    async fn backup_onto_the_state_file_is_refused() {
        let (mut e, dir) = offline("backup-self");
        let pw = "correct horse battery staple violin";
        let before = std::fs::read(dir.join("state")).unwrap();
        let odd = dir.join(".").join("state");
        assert!(
            e.backup(&odd, "other mellow canyon pebble drift", None)
                .is_err()
        );
        assert_eq!(std::fs::read(dir.join("state")).unwrap(), before);
        assert!(e.needs_backup());
        assert!(store::open(pw.as_bytes(), &before).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Audit 2026-12-06b, finding 2: a note the disk did not take is not
    /// sent and leaves no copy behind for a retry to double.
    #[tokio::test]
    async fn a_message_that_was_not_saved_is_not_sent() {
        let (mut e, dir) = offline("send-unsaved");
        let n = e.notes().unwrap();
        e.broken_disk = true;
        assert!(e.send(n, "lost?").is_err());
        assert!(
            e.data.contacts[n]
                .messages
                .iter()
                .all(|m| m.text != "lost?")
        );
        e.broken_disk = false;
        e.send(n, "lost?").unwrap();
        let copies = e.data.contacts[n]
            .messages
            .iter()
            .filter(|m| m.text == "lost?")
            .count();
        assert_eq!(copies, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Audit 2026-12-06b, finding 3: a message for later that came due while
    /// the disk failed waits for the next try instead of vanishing.
    #[tokio::test]
    async fn a_due_message_survives_a_failed_save() {
        let (mut e, dir) = offline("due-unsaved");
        let g = e.create_group("ops").unwrap();
        e.send_group_later(g, "later", now() + 60).unwrap();
        e.data.groups[g].later[0].at = now() - 1;
        e.broken_disk = true;
        e.send_due();
        assert_eq!(e.data.groups[g].later.len(), 1, "still planned");
        e.broken_disk = false;
        e.send_due();
        assert!(e.data.groups[g].later.is_empty());
        assert!(e.data.groups[g].messages.iter().any(|m| m.text == "later"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Audit 2026-12-13, finding 9: a reminder stays with its author's
    /// message when another author reuses the id.
    #[test]
    fn a_reminder_follows_its_author_not_its_id() {
        let row = |text: &str, author: Option<Ed25519Key>| {
            let mut m = Msg::default();
            (m.id, m.text, m.author) = (Some(7), text.into(), author);
            m
        };
        let mut msgs = vec![row("first", Some([1; 32])), row("second", Some([2; 32]))];
        let l = reminder(&msgs, 7, now() + 60).unwrap();
        assert_eq!(later_text(&l, &msgs), "first");
        msgs[0].wipe();
        assert_eq!(later_text(&l, &msgs), "", "not the other author's");
        let old = data::Later {
            of: Some(7),
            remind: true,
            ..Default::default()
        };
        let both = vec![row("a", Some([1; 32])), row("b", Some([2; 32]))];
        assert_eq!(later_text(&old, &both), "", "ambiguous old reminder");
        assert_eq!(later_text(&old, &both[1..]), "b");
    }

    /// Audit 2026-12-13, finding 5: a send for later waits out a mute.
    #[tokio::test]
    async fn a_due_message_waits_out_a_mute() {
        let (mut e, dir) = offline("due-muted");
        let g = e.create_group("ops").unwrap();
        e.send_group_later(g, "later", now() + 60).unwrap();
        e.data.groups[g].later[0].at = now() - 1;
        let me = e.identity_key();
        e.data.groups[g].mutes.push(crate::data::MuteWrite {
            member: me,
            by: me,
            list_no: 0,
            at: now(),
            until: Some(now() + 3600),
        });
        e.send_due();
        assert_eq!(e.data.groups[g].later.len(), 1, "held, not dropped");
        e.data.groups[g].mutes.clear();
        e.send_due();
        assert!(e.data.groups[g].later.is_empty());
        assert!(e.data.groups[g].messages.iter().any(|m| m.text == "later"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Audit 2026-12-13, finding 4: an edit or delete that could not be
    /// saved is put back and reported, not shown as done.
    #[tokio::test]
    async fn an_unsaved_edit_or_delete_is_undone_and_reported() {
        let (mut e, dir) = offline("edit-unsaved");
        let g = e.create_group("ops").unwrap();
        e.send_group(g, "before").unwrap();
        e.data.groups[g].messages[0].status = Status::Sent;
        e.broken_disk = true;
        assert!(e.edit_group_message(g, 0, "after").is_err());
        assert!(e.delete_group_message(g, 0).is_err());
        assert!(e.delete_group_here(g, &[0]).is_err());
        let m = &e.data.groups[g].messages[0];
        assert!(m.text == "before" && !m.deleted && !m.edited);
        assert!(e.data.groups[g].outbox.is_empty());
        e.broken_disk = false;
        e.edit_group_message(g, 0, "after").unwrap();
        assert_eq!(e.data.groups[g].messages[0].text, "after");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Audit 2026-12-10 R1: while the disk still names a spooled file, a
    /// sweep from memory must not shred it.
    #[tokio::test]
    async fn a_failed_save_keeps_spool_files() {
        let (mut e, dir) = offline("spool-unsaved");
        let spool = data::spool_dir(&e.path);
        std::fs::create_dir_all(&spool).unwrap();
        let file = spool.join("held");
        std::fs::write(&file, b"bytes").unwrap();
        e.broken_disk = true;
        e.persist();
        e.sweep_spool();
        assert!(file.exists(), "kept while saves fail");
        e.broken_disk = false;
        assert!(e.persist());
        e.sweep_spool();
        assert!(!file.exists(), "gone once the disk agrees");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Audit 2026-11-30 F7: a plan the disk did not take is no plan.
    #[tokio::test]
    async fn send_later_that_was_not_saved_is_not_planned() {
        let (mut e, dir) = offline("later-unsaved");
        let g = e.create_group("ops").unwrap();
        e.broken_disk = true;
        assert!(e.send_group_later(g, "later", now() + 60).is_err());
        assert!(e.data.groups[g].later.is_empty());
        e.broken_disk = false;
        e.send_group_later(g, "later", now() + 60).unwrap();
        assert_eq!(e.data.groups[g].later.len(), 1);
        // G3: nor is a cancel.
        e.broken_disk = true;
        assert!(e.cancel_group_later(g, 0).is_err());
        assert_eq!(e.data.groups[g].later.len(), 1);
        e.broken_disk = false;
        e.cancel_group_later(g, 0).unwrap();
        assert!(e.data.groups[g].later.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn group_polls_keep_only_authenticated_valid_votes_and_wipe_with_the_message() {
        use proto::{Ref, Roster, RosterMember};

        let (mut e, dir) = offline("group-polls");
        let g = e.create_group("trip").unwrap();
        let (author, voter, stranger) = ([7; 32], [8; 32], [9; 32]);
        let group = &mut e.data.groups[g];
        group.roster = Some(Roster {
            group: group.id,
            admin: author,
            no: 1,
            name: "trip".into(),
            members: [author, voter]
                .into_iter()
                .map(|who| RosterMember {
                    ed25519: who,
                    curve25519: [0; 32],
                    nickname: "member".into(),
                    reader: [0; 16],
                })
                .collect(),
            expires_in: None,
            signature: [0; 64],
        });
        let candidate = |id, expires_in| Body::Poll {
            id,
            sent_at: 0,
            expires_in,
            question: "Which day?".into(),
            options: vec!["Today".into(), "Tomorrow".into()],
            multi: false,
        };
        let vote_for = |id, seq, choices| Body::Vote {
            target: Ref { id, theirs: true },
            author,
            choices,
            seq,
        };
        let vote = |seq, choices| vote_for(1, seq, choices);
        e.group_body(g, voter, vote(50, vec![0]));
        e.group_body(g, voter, Body::PollClose { id: 1 });
        e.group_body(g, author, candidate(1, None));
        assert_eq!(e.group_poll(g, 0).unwrap().voters, 0);
        e.group_body(g, stranger, vote(50, vec![0]));
        e.group_body(g, voter, vote(50, vec![2]));
        e.group_body(g, voter, vote(50, vec![0, 1]));
        assert_eq!(e.group_poll(g, 0).unwrap().voters, 0);
        e.group_body(g, voter, vote(1, vec![0]));
        assert_eq!(e.group_poll(g, 0).unwrap().options[0].voters.len(), 1);
        e.group_body(g, voter, vote(2, vec![1]));
        e.group_body(g, voter, vote(1, vec![0]));
        assert_eq!(e.group_poll(g, 0).unwrap().options[1].voters.len(), 1);
        e.group_body(g, voter, vote(3, vec![]));
        e.group_body(g, voter, vote(2, vec![1]));
        assert_eq!(e.group_poll(g, 0).unwrap().voters, 0);
        e.group_body(g, voter, Body::PollClose { id: 1 });
        assert!(!e.group_poll(g, 0).unwrap().closed);
        e.group_body(g, voter, vote(4, vec![0]));
        e.group_body(g, author, Body::PollClose { id: 1 });
        e.group_body(g, voter, vote(5, vec![]));
        let closed = e.group_poll(g, 0).unwrap();
        assert!(closed.closed);
        assert_eq!(closed.voters, 1);
        e.group_body(
            g,
            author,
            Body::Edit {
                id: 1,
                text: "replacement".into(),
            },
        );
        assert_eq!(e.data.groups[g].messages[0].text, "Which day?");

        // The serialized history includes the closed poll and winning ballot.
        let saved = serde_json::to_string(&e.data.groups[g]).unwrap();
        let restored: data::Group = serde_json::from_str(&saved).unwrap();
        assert_eq!(
            restored.messages[0].poll.as_ref().unwrap().ballots[0].seq,
            4
        );
        let older: Msg = serde_json::from_str(
            r#"{"mine":false,"text":"x","at":1,"expires_at":null,"status":"Received"}"#,
        )
        .unwrap();
        assert!(older.poll.is_none());

        e.group_body(g, author, Body::Delete { id: 1 });
        assert!(e.group_poll(g, 0).is_none());
        assert!(e.data.groups[g].messages[0].deleted);
        assert!(e.data.groups[g].messages[0].text.is_empty());
        e.group_body(g, author, candidate(2, Some(60)));
        e.group_body(g, voter, vote_for(2, 1, vec![1]));
        assert_eq!(e.group_poll(g, 1).unwrap().voters, 1);
        let expiring = &mut e.data.groups[g].messages[1];
        assert_eq!(expiring.expires_at, Some(expiring.at + 60));
        expiring.expires_at = Some(now());
        e.expire();
        assert_eq!(e.data.groups[g].messages.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn group_events_keep_ordered_rsvps_changes_reminders_and_expiry() {
        use proto::{EventUpdate, Ref, Roster, RosterMember};

        let (mut e, dir) = offline("group-events");
        let g = e.create_group("trip").unwrap();
        let (author, voter, third) = ([7; 32], [8; 32], [9; 32]);
        let group = &mut e.data.groups[g];
        group.roster = Some(Roster {
            group: group.id,
            admin: author,
            no: 1,
            name: "trip".into(),
            members: [author, voter, third]
                .into_iter()
                .map(|who| RosterMember {
                    ed25519: who,
                    curve25519: [0; 32],
                    nickname: format!("m{}", who[0]),
                    reader: [0; 16],
                })
                .collect(),
            expires_in: None,
            signature: [0; 64],
        });
        let start = now() + 3600;
        let event = |id, starts_at, expires_in| Body::Event {
            id,
            sent_at: 0,
            expires_in,
            title: "Picnic".into(),
            starts_at,
            duration: Some(1800),
            place: Some("park".into()),
        };
        let rsvp_for = |id, author, seq, answer| Body::Rsvp {
            target: Ref { id, theirs: true },
            author,
            answer,
            seq,
        };
        e.group_body(g, voter, rsvp_for(1, author, 1, proto::RSVP_GOING));
        e.group_body(g, author, event(1, start, None));
        assert_eq!(e.group_event(g, 0).unwrap().going.len(), 0);
        e.group_body(g, voter, rsvp_for(1, author, 1, proto::RSVP_GOING));
        e.group_body(g, third, rsvp_for(1, author, 1, proto::RSVP_MAYBE));
        e.group_body(g, voter, rsvp_for(1, author, 2, proto::RSVP_CANT_GO));
        e.group_body(g, voter, rsvp_for(1, author, 1, proto::RSVP_GOING));
        let view = e.group_event(g, 0).unwrap();
        assert_eq!(view.cant_go.len(), 1);
        assert_eq!(view.maybe.len(), 1);
        assert_eq!(view.going.len(), 0);

        // A member who is not the author cannot move or cancel it.
        e.group_body(
            g,
            voter,
            Body::EventChange {
                id: 1,
                seq: 1,
                change: EventUpdate::Cancel,
            },
        );
        assert!(!e.group_event(g, 0).unwrap().cancelled);
        // An event title is not edited like a message.
        e.group_body(
            g,
            author,
            Body::Edit {
                id: 1,
                text: "Other".into(),
            },
        );
        assert_eq!(e.data.groups[g].messages[0].text, "Picnic");

        e.remind_event(g, 0, 900).unwrap();
        assert_eq!(e.group_event(g, 0).unwrap().reminder, Some(900));
        e.remind_event(g, 0, 900).unwrap();
        assert_eq!(e.group_event(g, 0).unwrap().reminder, None);
        e.remind_event(g, 0, 900).unwrap();
        assert_eq!(e.data.groups[g].later.len(), 1);
        assert_eq!(e.data.groups[g].later[0].at, start - 900);
        let moved = start + 1200;
        e.group_body(
            g,
            author,
            Body::EventChange {
                id: 1,
                seq: 1,
                change: EventUpdate::Time {
                    starts_at: moved,
                    duration: None,
                },
            },
        );
        let view = e.group_event(g, 0).unwrap();
        assert!(view.changed);
        assert_eq!(view.starts_at, moved);
        assert_eq!(view.duration, None);
        assert_eq!(e.data.groups[g].later[0].at, moved - 900);

        e.group_body(
            g,
            author,
            Body::EventChange {
                id: 1,
                seq: 2,
                change: EventUpdate::Cancel,
            },
        );
        assert!(e.group_event(g, 0).unwrap().cancelled);
        assert!(e.data.groups[g].later.is_empty());
        e.group_body(g, voter, rsvp_for(1, author, 3, proto::RSVP_GOING));
        assert_eq!(e.group_event(g, 0).unwrap().going.len(), 0);
        e.group_body(
            g,
            author,
            Body::EventChange {
                id: 1,
                seq: 3,
                change: EventUpdate::Time {
                    starts_at: moved,
                    duration: Some(600),
                },
            },
        );
        let view = e.group_event(g, 0).unwrap();
        assert!(!view.cancelled);
        assert_eq!(
            view.cant_go.len(),
            1,
            "old answers stay; ignored ones do not return"
        );

        // A withdrawal keeps its sequence, so an older or ignored answer cannot return.
        e.group_body(g, voter, rsvp_for(1, author, 4, proto::RSVP_WITHDRAW));
        e.group_body(g, voter, rsvp_for(1, author, 3, proto::RSVP_GOING));
        let view = e.group_event(g, 0).unwrap();
        assert_eq!(view.cant_go.len(), 0);
        assert_eq!(view.going.len(), 0);
        // A key outside the roster and an answer to an unknown event do nothing.
        e.group_body(g, [10; 32], rsvp_for(1, author, 1, proto::RSVP_GOING));
        e.group_body(g, third, rsvp_for(99, author, 1, proto::RSVP_GOING));
        assert_eq!(e.group_event(g, 0).unwrap().going.len(), 0);

        // Equal ids from two authors name different events.
        e.group_body(g, voter, event(1, start, None));
        assert_eq!(e.data.groups[g].messages.len(), 2);
        e.group_body(g, third, rsvp_for(1, voter, 1, proto::RSVP_GOING));
        assert_eq!(e.group_event(g, 0).unwrap().going.len(), 0);
        assert_eq!(e.group_event(g, 1).unwrap().going.len(), 1);

        e.group_body(g, author, Body::Delete { id: 1 });
        assert!(e.data.groups[g].messages[0].deleted);
        assert!(e.group_event(g, 0).is_none());
        assert!(e.data.groups[g].messages[0].text.is_empty());
        assert!(e.group_event(g, 1).is_some());

        e.group_body(g, author, event(2, start, Some(60)));
        e.group_body(g, voter, rsvp_for(2, author, 1, proto::RSVP_GOING));
        let row = e.data.groups[g].messages.len() - 1;
        assert_eq!(e.group_event(g, row).unwrap().going.len(), 1);
        e.data.groups[g].messages[row].expires_at = Some(now());
        e.expire();
        assert_eq!(e.data.groups[g].messages.len(), 2);

        let older: Msg = serde_json::from_str(
            r#"{"mine":false,"text":"x","at":1,"expires_at":null,"status":"Received"}"#,
        )
        .unwrap();
        assert!(older.event.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn group_script_requires_the_exact_ack_and_saves_before_handoff() {
        use data::Msg;

        let (mut e, dir) = offline("group-script");
        let g = e.create_group("ops").unwrap();
        let group = e.data.groups[g].id;
        let link = Link {
            who: group::link_who(&group),
            relay: e.data.relay_url.clone(),
        };
        let admin_id = [1; 16];
        e.on_group_frame(
            g,
            ServerFrame::GroupCreated {
                group_id: admin_id,
                send_id: [2; 16],
                token: [3; 32],
            },
        );
        e.on_group_frame(
            g,
            ServerFrame::ReaderAdded {
                group_id: admin_id,
                recv_id: [4; 16],
                send_id: [5; 16],
                token: [6; 32],
            },
        );
        assert!(e.group_access(g));

        e.broken_disk = true;
        assert!(matches!(
            e.send_group_text(g, "disk failure"),
            Err(GroupScriptError::State(_))
        ));
        assert!(e.data.groups[g].messages.iter().all(|m| !m.mine));
        e.broken_disk = false;

        let id = e.send_group_text(g, "queued while offline").unwrap();
        e.links.get_mut(&link).unwrap().connected = true;
        // ADR-042, amendment 3: the backlog is read before anything is written.
        e.group_read.insert(group);
        e.broken_disk = true;
        let client_id = e.data.groups[g].next_client_id;
        e.flush_group(g);
        assert!(matches!(
            e.group_text_accepted(&group, id),
            Err(GroupScriptError::State(_))
        ));
        assert_eq!(e.links[&link].relay.unanswered(), 0);
        e.on_group_frame(g, ServerFrame::Accepted { client_id });
        assert!(matches!(
            e.group_text_accepted(&group, id),
            Err(GroupScriptError::State(_))
        ));
        e.broken_disk = false;

        let client_id = e.data.groups[g].next_client_id;
        let id = e.send_group_text(g, "only this frame").unwrap();
        assert_eq!(
            e.data.groups[g]
                .messages
                .iter()
                .find(|m| m.id == Some(id))
                .unwrap()
                .channel,
            proto::GENERAL_CHANNEL,
            "scripts always write to #general"
        );
        e.on_group_frame(
            g,
            ServerFrame::Accepted {
                client_id: client_id + 1,
            },
        );
        assert!(e.group_text_accepted(&group, id).unwrap().is_none());
        e.on_group_frame(g, ServerFrame::Accepted { client_id });
        assert!(e.group_text_accepted(&group, id).unwrap().is_some());
        e.data.groups[g].messages.retain(|m| m.id != Some(id));
        assert!(matches!(
            e.group_text_accepted(&group, id),
            Err(GroupScriptError::State(_))
        ));

        let from = [7; 32];
        let incoming = Msg {
            at: now(),
            text: "current edit".into(),
            author: Some(from),
            id: Some(1),
            status: Status::Received,
            file: None,
            poll: None,
            event: None,
            group_unfetched: true,
            once: None,
            ..Msg::default()
        };
        let mut deleted = incoming.clone();
        deleted.id = Some(2);
        deleted.wipe();
        let mut expired = incoming.clone();
        expired.id = Some(3);
        expired.expires_at = Some(now());
        let mut own = incoming.clone();
        own.id = Some(4);
        own.mine = true;
        let mut legacy = incoming.clone();
        legacy.id = Some(5);
        legacy.group_unfetched = false;
        legacy.unfetched = true;
        let mut next = incoming.clone();
        next.id = Some(6);
        next.text = "next batch".into();
        next.channel = [9; 16];
        e.data.groups[g]
            .messages
            .extend([incoming, deleted, expired, own, legacy, next]);
        e.broken_disk = true;
        assert!(matches!(
            e.take_group_texts(g, 1),
            Err(GroupScriptError::State(_))
        ));
        e.broken_disk = false;
        let (got, more) = e.take_group_texts(g, 1).unwrap();
        assert!(more);
        assert_eq!(
            got.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
            ["current edit"]
        );
        let (got, more) = e.take_group_texts(g, 1).unwrap();
        assert!(!more);
        assert_eq!(got[0].text, "next batch");
        assert_eq!(got[0].channel, [9; 16], "scripts read every channel");
        assert!(e.take_group_texts(g, 1).unwrap().0.is_empty());
        drop(e);
        let Unlocked::Open(mut e) =
            Engine::unlock(&dir.join("state"), b"correct horse battery staple violin").unwrap()
        else {
            panic!("state wiped");
        };
        assert!(e.take_group_texts(g, 1).unwrap().0.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_scanned_safety_code_verifies_only_when_it_matches() {
        let (mut e, dir) = offline("safety-qr");
        let mut c = contact(1, "bob");
        c.verified = false;
        e.data.push_person(c);
        e.data.push_person(contact(2, "carol"));
        let code = e.safety_code(0).unwrap();
        assert!(
            code.starts_with("TERMCHAT-SAFETY:") && code.len() == 16 + 60,
            "{code}"
        );
        assert!(code[16..].bytes().all(|b| b.is_ascii_digit()));
        let carol = e.safety_code(1).unwrap();
        for wrong in [
            carol.as_str(),
            "TERMCHAT-SAFETY:123",
            "termchat:invite",
            "",
            "TERMCHAT-SAFETY:\u{1f600}",
        ] {
            assert!(!e.verify_by_code(0, wrong), "{wrong}");
            assert!(!e.data.contacts[0].verified);
        }
        assert!(!e.verify_by_code(1, &code), "a mismatch never unverifies");
        assert!(e.data.contacts[1].verified);
        let lower = format!("termchat-safety:{}\n", &code[16..]);
        assert!(e.verify_by_code(0, &lower));
        assert!(e.data.contacts[0].verified);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn utc_dates_without_a_calendar_library() {
        assert_eq!(utc_minute(0), "1970-01-01 00:00 UTC");
        assert_eq!(utc_minute(951_782_400), "2000-02-29 00:00 UTC");
        assert_eq!(utc_minute(1_794_913_363), "2026-11-17 11:02 UTC");
    }

    #[tokio::test]
    async fn exports_are_plain_text_with_a_warning() {
        let (mut e, dir) = offline("export");
        let mut c = contact(1, "bob");
        let line = |mine, text: &str, at| {
            let mut m = Msg::default();
            m.mine = mine;
            m.text = text.into();
            m.at = at;
            m
        };
        c.messages.push(line(false, "hello\nsecond line", 0));
        c.messages.push(line(true, "hi \u{1b}[31mthere", 60));
        let mut gone = line(false, "secret", 120);
        gone.wipe();
        c.messages.push(gone);
        let mut notice = line(false, "⚠ 1 message missing", 180);
        notice.status = Status::System;
        c.messages.push(notice);
        e.data.push_person(c);
        let (name, text) = e.export_chat(0).unwrap();
        assert!(
            name.starts_with("termchat-bob-") && name.ends_with(".txt"),
            "{name}"
        );
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].starts_with("termchat.app chat with bob, exported "));
        assert!(lines[1].contains("not encrypted"));
        assert_eq!(lines[3], "1970-01-01 00:00 UTC  bob: hello");
        assert_eq!(lines[4], "  second line");
        assert!(lines[5].starts_with("1970-01-01 00:01 UTC  you: hi "));
        assert!(!text.contains('\u{1b}'), "no control characters");
        assert_eq!(lines[6], "1970-01-01 00:02 UTC  bob: (deleted)");
        assert_eq!(lines.len(), 7, "notices stay out");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn archived_chats_lead_then_pinned_ones() {
        let (mut e, dir) = offline("pin");
        let said = |at| {
            let mut m = Msg::default();
            m.at = at;
            m
        };
        for (key, name, at, pinned, archived) in [
            (1, "old", 10, false, false),
            (2, "new", 30, false, false),
            (3, "pinned", 5, true, false),
            (4, "archived", 40, false, true),
        ] {
            let mut c = contact(key, name);
            c.messages.push(said(at));
            c.pinned = pinned;
            c.archived = archived;
            e.data.push_person(c);
        }
        e.resort();
        // ADR-046: Notes, pinned too, is left out here.
        let people = e.data.contacts.iter().filter(|c| !c.notes);
        let order: Vec<u8> = people.map(|c| c.key[0]).collect();
        assert_eq!(order, [4, 3, 2, 1]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ADR-072, test 5: when one key unlocks a batch, each text decides its
    /// own alert; the newest text cannot speak for the whole batch.
    #[tokio::test]
    async fn early_group_messages_are_filtered_one_by_one() {
        for (name, texts, want) in [
            ("mention-first", vec!["@me first", "plain later"], 1),
            ("mention-last", vec!["plain first", "@me last"], 1),
        ] {
            let (mut e, dir) = offline(&format!("early-{name}"));
            let mut sender = Client::default();
            let identity = sender.identity();
            let me = e.me();
            let g = e.create_group("ops").unwrap();
            let gid = e.data.groups[g].id;
            {
                let group = &mut e.data.groups[g];
                let roster = group.roster.as_mut().unwrap();
                roster.members.push(proto::RosterMember {
                    ed25519: identity.ed25519,
                    curve25519: identity.curve25519,
                    nickname: "ann".into(),
                    reader: [8; 16],
                });
                roster.members.push(proto::RosterMember {
                    ed25519: me,
                    curve25519: me,
                    nickname: "me".into(),
                    reader: [9; 16],
                });
                group.muted_until = Some(u64::MAX);
            }
            sender.group_start(gid, now()).unwrap();
            let key = sender.group_key(&gid).unwrap().to_vec();
            for (n, text) in texts.iter().enumerate() {
                let body = Body::Message {
                    id: n as u64 + 1,
                    sent_at: now(),
                    expires_in: None,
                    reply_to: None,
                    text: (*text).into(),
                };
                let bytes = sender.group_encrypt(gid, body).unwrap();
                e.data.groups[g].early.push(bytes);
            }
            e.happened.clear();
            e.group_key_from(
                identity.ed25519,
                Body::GroupKey {
                    group: gid,
                    key: proto::SecretBytes(key),
                },
            );
            e.quiet_muted(0);
            let alerts = e
                .happened
                .iter()
                .filter(|h| matches!(h, Happened::GroupAlert { group, .. } if *group == gid))
                .count();
            assert_eq!(alerts, want, "{name}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    fn mention_group(e: &mut Engine) -> (usize, Ed25519Key, Ed25519Key, Ed25519Key, Ed25519Key) {
        let (main, helper, moderator, ordinary) = ([1; 32], [2; 32], [3; 32], [4; 32]);
        let me = e.me();
        let gid = [7; 16];
        let members = [main, helper, moderator, ordinary, me];
        let roster_members = members
            .iter()
            .enumerate()
            .map(|(n, key)| proto::RosterMember {
                ed25519: *key,
                curve25519: *key,
                nickname: if *key == me {
                    "me".into()
                } else {
                    format!("m{n}")
                },
                reader: [(n + 1) as u8; 16],
            })
            .collect();
        let admins = vec![main, helper];
        let admin_list = proto::AdminList {
            group: gid,
            no: 1,
            signer: main,
            admins,
            resign: None,
            signature: [0; 64],
        };
        let moderator_list = proto::ModeratorList {
            group: gid,
            no: 1,
            signer: main,
            admin_signature: [0; 64],
            moderators: vec![moderator],
            signature: [0; 64],
        };
        e.data.groups.push(data::Group {
            id: gid,
            roster: Some(proto::Roster {
                group: gid,
                no: 1,
                admin: main,
                name: "ops".into(),
                members: roster_members,
                expires_in: None,
                signature: [0; 64],
            }),
            admins: vec![admin_list],
            moderators: vec![moderator_list],
            muted_until: Some(u64::MAX),
            ..Default::default()
        });
        (e.data.groups.len() - 1, main, helper, moderator, ordinary)
    }

    fn group_body_alerts(e: &mut Engine, g: usize, device: Ed25519Key, body: Body) -> bool {
        e.happened.clear();
        e.group_body(g, device, body);
        e.quiet_muted(0);
        let gid = e.data.groups[g].id;
        e.happened
            .iter()
            .any(|h| matches!(h, Happened::GroupAlert { group, .. } if *group == gid))
    }

    fn say_group(e: &mut Engine, g: usize, device: Ed25519Key, id: u64, text: &str) -> bool {
        group_body_alerts(
            e,
            g,
            device,
            Body::Message {
                id,
                sent_at: now(),
                expires_in: None,
                reply_to: None,
                text: text.into(),
            },
        )
    }

    /// ADR-072, test 2: only the main admin and helper admins wake everyone;
    /// the word keeps the nickname boundary rule.
    #[tokio::test]
    async fn wake_all_breaks_mute_only_for_admins() {
        let (mut e, dir) = offline("wake-all-admins");
        let (g, main, helper, moderator, ordinary) = mention_group(&mut e);
        assert_eq!(e.data.groups[g].moderator_keys(), [moderator]);
        let mut id = 0;
        for (who, text) in [
            (main, "@all look"),
            (main, "@HERE look"),
            (helper, "@all look"),
            (helper, "@here look"),
        ] {
            id += 1;
            assert!(say_group(&mut e, g, who, id, text), "{text}");
        }
        for who in [ordinary, moderator] {
            id += 1;
            assert!(!say_group(&mut e, g, who, id, "@all look"));
        }
        let other = [5; 32];
        let me = e.me();
        e.data.groups[g].member_devices.push((
            me,
            proto::DeviceList {
                identity: me,
                no: 1,
                devices: vec![
                    proto::Device {
                        ed25519: me,
                        curve25519: me,
                        proof: [0; 64],
                    },
                    proto::Device {
                        ed25519: other,
                        curve25519: other,
                        proof: [0; 64],
                    },
                ],
                signature: [0; 64],
            },
            vec![(other, [6; 16])],
        ));
        id += 1;
        assert!(!say_group(&mut e, g, other, id, "@me look"));
        for text in [
            "@allison look",
            "@all2 look",
            "@here2 look",
            "@all-access look",
        ] {
            id += 1;
            assert!(!say_group(&mut e, g, main, id, text), "{text}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ADR-072, test 4: do not disturb beats every mention; polls and events
    /// never use the mention exception, while unread still counts.
    #[tokio::test]
    async fn label_device_tie_and_restart() {
        let (mut e, dir) = offline("labels-device");
        let (g, main, _, _, member) = mention_group(&mut e);
        let me = e.me();
        let other = [9; 32];
        let group = &mut e.data.groups[g];
        group.member_devices.push((
            main,
            proto::DeviceList {
                identity: main,
                no: 1,
                devices: vec![proto::Device {
                    ed25519: other,
                    curve25519: other,
                    proof: [0; 64],
                }],
                signature: [0; 64],
            },
            vec![(other, [8; 16])],
        ));
        e.group_body(g, main, labels(5, main, member));
        e.group_body(g, other, labels(5, other, me));
        e.group_body(g, main, labels(5, main, member));
        let mut bad = labels(6, other, member);
        if let Body::GroupLabels { labels, .. } = &mut bad {
            labels[0].members.clear();
        }
        e.group_body(g, other, bad);
        assert_eq!(e.data.groups[g].labels_of(&me).next(), Some("backend"));
        let group = &mut e.data.groups[g];
        group.admins[0].admins[0] = me;
        group.reader = Some(proto::ReaderGrant {
            recv_id: [0; 16],
            send_id: [1; 16],
            token: [2; 32],
        });
        assert!(Labels::copy_for(&e, g, &other).is_some());
        e.data.groups[g].labels_sent.push(other);
        assert!(Labels::copy_for(&e, g, &other).is_none());
        e.reshare_after_restart(other);
        assert!(Labels::copy_for(&e, g, &other).is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    fn labels(seq: u64, device: Ed25519Key, member: Ed25519Key) -> Body {
        Body::GroupLabels {
            group: [7; 16],
            seq,
            device,
            labels: vec![proto::GroupLabel {
                name: "backend".into(),
                members: vec![member],
            }],
        }
    }

    #[tokio::test]
    async fn labels_require_bound_main_and_log_only_broadcast_diffs() {
        let (mut e, dir) = offline("label-log");
        let (g, main, helper, moderator, ordinary) = mention_group(&mut e);
        let me = e.me();
        for sender in [helper, moderator, ordinary, [55; 32]] {
            e.group_body(g, sender, labels(1, sender, me));
        }
        e.group_body(g, main, labels(1, ordinary, me));
        e.group_body(g, main, labels(now() + PIN_CLOCK_AHEAD + 60, main, me));
        let mut wrong = labels(1, main, me);
        if let Body::GroupLabels { group, .. } = &mut wrong {
            *group = [8; 16];
        }
        e.group_body(g, main, wrong);
        assert!(e.data.groups[g].labels.is_none());
        e.take_register(g, main, labels(2, main, ordinary), false);
        e.take_register(g, main, labels(3, main, me), false);
        e.take_register(g, main, labels(2, main, ordinary), false);
        assert!(e.data.groups[g].modlog.is_empty());
        assert!(!group_body_alerts(&mut e, g, main, labels(3, main, me)));
        e.take_register(g, main, labels(4, main, ordinary), false);
        e.group_body(g, main, labels(3, main, me));
        assert_eq!(e.data.groups[g].modlog.len(), 1);
        assert!(e.data.groups[g].messages.is_empty());
        assert_eq!(e.data.groups[g].unread, 0);
        assert!(say_group(&mut e, g, ordinary, 1, "@BACKEND!"));
        assert!(!say_group(
            &mut e,
            g,
            ordinary,
            2,
            "@backend-x @backend2 @backend_"
        ));
        e.group_body(g, main, labels(4, main, ordinary));
        assert_eq!(e.data.groups[g].modlog.len(), 3);
        assert!(!say_group(&mut e, g, ordinary, 3, "@backend"));
        let group = &mut e.data.groups[g];
        let roster = group.roster.as_mut().unwrap();
        let removed = roster.members.remove(3);
        roster.members.last_mut().unwrap().nickname = "Backend".into();
        assert!(group.labels_of(&ordinary).next().is_none());
        assert_eq!(group.display_name_of(&me).unwrap(), "Backend");
        group.roster.as_mut().unwrap().members.push(removed);
        assert_eq!(group.labels_of(&ordinary).next(), Some("backend"));
        assert!(group.display_name_of(&me).unwrap().starts_with("Backend·"));
        assert!(say_group(&mut e, g, ordinary, 4, "@backend"));
        e.data.groups[g].admins[0].admins.swap(0, 1);
        e.group_body(g, main, labels(5, main, me));
        assert_eq!(e.data.groups[g].modlog.len(), 3);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn label_saves_coalesce_and_rollback_to_heard_after_restart() {
        let (mut e, dir) = offline("label-undo");
        let (g, main, _, _, member) = mention_group(&mut e);
        let me = e.me();
        assert!(e.set_member_labels(g, &me, "ops").is_err());
        e.data.groups[g].admins[0].admins[0] = me;
        for bad in ["Me", "all", "x, X", "a,"] {
            assert!(e.set_member_labels(g, &me, bad).is_err());
        }
        e.set_member_labels(g, &me, "ops").unwrap();
        e.set_member_labels(g, &member, " ops, design ").unwrap();
        assert_eq!(e.data.groups[g].outbox.len(), 1);
        assert_eq!(e.data.groups[g].labels_of(&member).count(), 2);
        let json = serde_json::to_string(&e.data.groups[g]).unwrap();
        e.data.groups[g] = serde_json::from_str(&json).unwrap();
        assert!(matches!(e.data.groups[g].labels_undo, Some(None)));
        e.group_body(g, me, labels(1, me, member));
        assert_eq!(e.data.groups[g].labels_of(&member).count(), 2);
        let mut backup: data::Data =
            serde_json::from_str(&serde_json::to_string(&e.data).unwrap()).unwrap();
        backup.strip_conversations();
        assert_eq!(backup.groups[g].labels_of(&member).next(), Some("backend"));
        assert!(backup.groups[g].labels_undo.is_none() && backup.groups[g].labels_heard.is_some());
        e.data.groups[g].admins[0].admins[0] = main;
        e.drop_pins_if_not_main(g);
        assert_eq!(e.data.groups[g].labels_of(&member).next(), Some("backend"));
        assert!(e.data.groups[g].outbox.is_empty());
        e.data.groups[g].admins[0].admins[0] = me;
        e.set_member_labels(g, &member, "").unwrap();
        e.data.groups[g].outbox.clear();
        e.data.groups[g].labels_undo = None;
        Labels::requeue_unheard(&mut e);
        Labels::requeue_unheard(&mut e);
        assert_eq!(e.data.groups[g].outbox.len(), 1);
        assert!(Labels::copy_for(&e, g, &member).is_none());
        e.set_member_labels(g, &me, "ops").unwrap();
        assert!(Labels::copy_for(&e, g, &member).is_some());
        e.data.push_person(contact(4, "ordinary"));
        e.data.contacts[0].understands = 16;
        assert!(Labels::copy_for(&e, g, &member).is_none());
        e.data.contacts[0].understands = 17;
        assert!(Labels::copy_for(&e, g, &member).is_some());
        e.data.groups[g].labels_sent.push(member);
        assert!(Labels::copy_for(&e, g, &member).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
    #[tokio::test]
    async fn do_not_disturb_suppresses_every_group_mention() {
        let (mut e, dir) = offline("group-mention-dnd");
        let (g, main, _, _, ordinary) = mention_group(&mut e);
        e.set_status_enabled(true);
        e.set_my_status(true, None, Some(now() + 60)).unwrap();
        let unread = e.data.groups[g].unread;
        assert!(!say_group(&mut e, g, ordinary, 1, "@me look"));
        assert!(!say_group(&mut e, g, main, 2, "@all look"));
        e.group_body(g, main, labels(1, main, e.me()));
        assert!(!say_group(&mut e, g, ordinary, 5, "@backend"));
        assert_eq!(e.data.groups[g].unread, unread + 3);

        e.clear_my_status().unwrap();
        let poll = Body::Poll {
            id: 3,
            sent_at: now(),
            expires_in: None,
            question: "@backend vote".into(),
            options: vec!["yes".into(), "no".into()],
            multi: false,
        };
        assert!(!group_body_alerts(&mut e, g, main, poll));
        let event = Body::Event {
            id: 4,
            sent_at: now(),
            expires_in: None,
            title: "@backend meet".into(),
            starts_at: now() + 3600,
            duration: None,
            place: None,
        };
        assert!(!group_body_alerts(&mut e, g, main, event));
        assert_eq!(e.data.groups[g].unread, unread + 5);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn unread_skips_muted_chats_groups_and_channels() {
        let (mut e, dir) = offline("badge");
        assert_eq!(e.unread(), 0);
        e.data.push_person(contact(1, "alice"));
        e.data.contacts[0].unread = 3;
        let (g, ..) = mention_group(&mut e);
        e.data.groups[g].add_channel_unread(proto::GENERAL_CHANNEL);
        e.data.groups[g].add_channel_unread([7; 16]);
        assert_eq!(e.unread(), 3);
        e.data.contacts[0].muted_until = Some(u64::MAX);
        assert_eq!(e.unread(), 0);
        e.data.groups[g].muted_until = None;
        assert_eq!(e.unread(), 2);
        e.set_channel_mute(g, proto::GENERAL_CHANNEL, Some(u64::MAX))
            .unwrap();
        assert_eq!(e.unread(), 1);
        e.data.contacts[0].muted_until = Some(1);
        assert_eq!(e.unread(), 4);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn muted_chats_and_groups_stay_quiet() {
        let (mut e, dir) = offline("mute");
        e.data.push_person(contact(1, "loud"));
        e.data.push_person(contact(2, "quiet"));
        let (g, _, _, _, ordinary) = mention_group(&mut e);
        e.data.contacts[1].muted_until = Some(u64::MAX);
        let loud = Happened::Alert {
            key: [1; 32],
            request: false,
        };
        e.happened = vec![
            loud.clone(),
            Happened::Alert {
                key: [2; 32],
                request: false,
            },
            Happened::Alert {
                key: [2; 32],
                request: true,
            },
        ];
        e.quiet_muted(0);
        assert_eq!(
            e.happened,
            [
                loud,
                Happened::Alert {
                    key: [2; 32],
                    request: true
                }
            ],
            "a request still alerts"
        );
        e.data.contacts[1].muted_until = Some(now() - 1);
        e.happened = vec![Happened::Alert {
            key: [2; 32],
            request: false,
        }];
        e.quiet_muted(0);
        assert_eq!(e.happened.len(), 1, "an expired mute is off");

        assert!(!say_group(&mut e, g, ordinary, 1, "look"));
        e.data.groups[g].muted_until = None;
        assert!(say_group(&mut e, g, ordinary, 2, "look"));
        e.data.groups[g].muted_until = Some(u64::MAX);

        let hour = next_mute(None).unwrap() - now();
        assert!((3599..=3600).contains(&hour));
        let day = next_mute(next_mute(None)).unwrap() - now();
        assert!((86_399..=86_400).contains(&day));
        assert_eq!(next_mute(next_mute(next_mute(None))), Some(u64::MAX));
        assert_eq!(next_mute(Some(u64::MAX)), None);
        assert_eq!(mute_label(Some(u64::MAX)), "always");
        assert_eq!(mute_label(None), "off");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn direct_receipts_keep_authorship_and_heartbeats_stay_out_of_chat() {
        let (mut e, dir) = offline("heartbeat");
        let me = e.core().identity();
        let key = e.core().prekeys(0, true).fallback.unwrap();
        let mut server = Client::default();
        let mut linked = Client::default();
        for peer in [&mut server, &mut linked] {
            e.core().add_contact(&peer.identity()).unwrap();
            peer.add_contact(&me).unwrap();
            peer.start_session(&me.ed25519, &key).unwrap();
        }
        let server_key = server.identity().ed25519;
        let other = [9; 32];
        let address = Addr {
            relay_url: e.home(),
            onion_url: None,
            send_id: [7; 16],
        };
        let device = |client: &Client| {
            let identity = client.identity();
            proto::Device {
                ed25519: identity.ed25519,
                curve25519: identity.curve25519,
                proof: client.device_proof(&server_key),
            }
        };
        let mut devices = proto::DeviceList {
            identity: server_key,
            no: 1,
            devices: vec![device(&server), device(&linked)],
            signature: [0; 64],
        };
        devices.signature = server.sign_devices(&devices).unwrap();
        e.data.push_person(Contact {
            key: server_key,
            verified: true,
            theirs: Some(address.clone()),
            their_devices: Some(devices),
            ..Contact::default()
        });
        e.data.push_person(contact(9, "other"));
        let pulse = |client: &mut Client, sent_at| {
            client
                .encrypt(&me.ed25519, Body::Heartbeat { sent_at })
                .unwrap()
        };

        let mut ignore = |_, _: &str| {};
        assert!(e.receive(me.ed25519, &pulse(&mut server, 1), &mut ignore));
        assert!(e.receive(other, &pulse(&mut server, 2), &mut ignore));
        assert!(e.receive(server_key, &pulse(&mut linked, 3), &mut ignore));
        assert_eq!(e.take_heartbeat(), None, "wrong queue or device");
        let live = pulse(&mut server, 4);
        assert!(e.receive(server_key, &live, &mut ignore));
        assert_eq!(e.take_heartbeat(), Some((server_key, 4)));
        let notes = |e: &Engine| {
            e.happened
                .iter()
                .filter(|h| matches!(h, Happened::Note(_)))
                .count()
        };
        let before = notes(&e);
        assert!(e.receive(server_key, &live, &mut ignore));
        assert_eq!(e.take_heartbeat(), None, "repeated delivery");
        assert_eq!(notes(&e), before, "a repeat after a lost ack is silent");
        assert_eq!(e.data.contacts[0].unread, 0);
        assert!(e.take_new(None).is_empty());
        assert!(
            !e.happened
                .iter()
                .any(|h| matches!(h, Happened::Alert { .. }))
        );

        e.sync_links().unwrap();
        e.live_mut(&server_key, &address.relay_url)
            .unwrap()
            .connected = true;
        let before = e.data.contacts[0].next_client_id;
        e.send_heartbeat(&server_key).unwrap();
        e.send_heartbeat(&server_key).unwrap();
        assert_eq!(e.data.contacts[0].next_client_id, before + 1);

        e.edit(0, |c| c.verified = false);
        assert!(e.send_heartbeat(&server_key).is_err());
        assert!(e.receive(server_key, &pulse(&mut server, 5), &mut ignore));
        assert_eq!(e.take_heartbeat(), None, "verification was removed");

        let reply = "yes 0123456789abcdef";
        let text = |text: &str| Body::Text {
            text: text.into(),
            sent_at: now(),
            expires_in: None,
        };
        // As the daemon reads: an observer waits for texts (ADR-053).
        e.observing = true;
        let mut observed = Vec::new();
        let mut receive = |queue, client: &mut Client, body| {
            let envelope = client.encrypt(&me.ed25519, body).unwrap();
            // Acked now or with the next save (ADR-053); only texts are heard.
            e.receive(queue, &envelope, &mut |key, text| {
                observed.push((key, text.to_owned()));
            });
            envelope
        };
        receive(me.ed25519, &mut server, text(reply));
        receive(other, &mut server, text(reply));
        receive(server_key, &mut linked, text(reply));
        receive(
            server_key,
            &mut server,
            Body::Copy {
                contact: server_key,
                body: Box::new(text(reply)),
            },
        );
        receive(
            server_key,
            &mut server,
            Body::Message {
                id: 42,
                sent_at: now(),
                expires_in: None,
                reply_to: None,
                text: "question".into(),
            },
        );
        receive(
            server_key,
            &mut server,
            Body::Edit {
                id: 42,
                text: reply.into(),
            },
        );
        let replay = receive(server_key, &mut server, text(reply));
        assert!(e.receive(server_key, &replay, &mut |_, _| panic!(
            "duplicate did not stay suppressed"
        )));
        assert_eq!(
            observed,
            [(server_key, "question".into()), (server_key, reply.into())]
        );

        let recv_id = [8; 16];
        e.data.contacts[0].mine = Some(Queue {
            relay_url: e.home(),
            recv_id,
            send_id: [9; 16],
            token: [10; 32],
            onion_url: None,
        });
        let wrong_link = Link {
            who: server_key,
            relay: "ws://127.0.0.1:10/".into(),
        };
        let envelope = server.encrypt(&me.ed25519, text(reply)).unwrap();
        e.on_frame(
            &wrong_link,
            ServerFrame::Deliver {
                recv_id,
                relay_id: 1,
                envelope,
            },
            &mut |_, _| panic!("another relay is not the contact's own queue"),
        );

        // Replacing the state path with a directory prevents saving after decryption.
        e.path = dir.join("not-a-directory");
        std::fs::create_dir(&e.path).unwrap();
        let unsaved = server.encrypt(&me.ed25519, text(reply)).unwrap();
        assert!(!e.receive(server_key, &unsaved, &mut |_, _| panic!(
            "unsaved reply observed"
        )));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn the_command_line_finds_exactly_one_contact() {
        let (mut e, dir) = offline("find");
        for (k, n) in [(1, "Alice"), (2, "Bob"), (3, "Bob"), (4, "server-01")] {
            e.data.push_person(contact(k, n));
        }
        assert_eq!(e.find("alice"), Ok(0), "case does not matter");
        assert_eq!(e.find("  server-01 "), Ok(3));
        // Shown in groups of five; typed with or without the spaces.
        let fp = termchat_core::fingerprint(&[1; 32]);
        assert_eq!(e.find(&fp[..5]), Ok(0), "by fingerprint");
        assert_eq!(e.find(&fp[..11]), Ok(0), "with the space");
        assert_eq!(e.find(&fp[..11].replace(' ', "")), Ok(0), "without it");
        // Two Bobs: the shown names carry their fingerprints, either works.
        let many = e.find("Bob").unwrap_err();
        assert!(many.contains("2 contacts"), "{many}");
        let bob2 = e.name(&e.data.contacts[2].clone());
        assert_eq!(e.find(&bob2), Ok(2));
        assert!(e.find("Carol").is_err());
        assert!(e.find("").is_err(), "nothing is not everything");
        assert!(
            e.find("1234").is_err(),
            "four digits are a name, not a fingerprint"
        );
        assert!(
            !e.find("evil\u{1b}[2J").unwrap_err().contains('\u{1b}'),
            "the query is cleaned before it is shown"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn recv_takes_each_new_message_once_and_files_only_whole() {
        let (mut e, dir) = offline("take");
        e.data.push_person(contact(1, "Alice"));
        e.data.push_person(contact(2, "Bob"));
        let msg = |text: &str, at, unfetched| Msg {
            mine: false,
            text: text.into(),
            at,
            expires_at: None,
            status: Status::Received,
            file: None,
            poll: None,
            event: None,
            unfetched,
            once: None,
            ..Default::default()
        };
        e.data.contacts[0].messages.push(msg("old", 1, false));
        e.data.contacts[0].messages.push(msg("second", 3, true));
        e.data.contacts[1].messages.push(msg("first", 2, true));
        let mut file = msg("half.pdf", 4, true);
        file.file = Some(FileMsg {
            id: 1,
            name: "half.pdf".into(),
            size: 32_000,
            done: 1,
            picture: false,
            data: Some(vec![0; 16_000]),
            large: None,
        });
        e.data.contacts[1].messages.push(file);

        let texts = |got: &[(usize, Msg, Fetched)]| -> Vec<(usize, String)> {
            got.iter().map(|(i, m, _)| (*i, m.text.clone())).collect()
        };
        assert_eq!(texts(&e.take_new(Some(1))), [(1, "first".into())]);
        assert_eq!(texts(&e.take_new(None)), [(0, "second".into())]);
        assert!(e.take_new(None).is_empty(), "once each");
        // The file comes once its last chunk is in.
        if let Some(f) = e.data.contacts[1].messages[1].file.as_mut() {
            f.done = 2;
        }
        assert_eq!(texts(&e.take_new(None)), [(1, "half.pdf".into())]);

        // A state file from before ADR-024 has no field: all of it counts as taken.
        let json = r#"{"mine":false,"text":"x","at":1,"expires_at":null,"status":"Received"}"#;
        let old: Msg = serde_json::from_str(json).unwrap();
        assert!(!old.unfetched);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Audit 2026-11-30 F5: a refusal stops the document it was for.
    #[tokio::test]
    async fn a_refused_chunk_stops_its_own_document_only() {
        let (mut e, dir) = offline("refused-chunk");
        e.data.push_person(contact(1, "Alice"));
        let file = |id, name: &str| FileMsg {
            id,
            name: name.into(),
            size: 10,
            done: 0,
            picture: false,
            data: Some(vec![0; 10]),
            large: None,
        };
        let msgs = &mut e.data.contacts[0].messages;
        msgs.push(Msg::outgoing_file(file(1, "first.pdf"), None));
        msgs.push(Msg::outgoing_file(file(2, "second.pdf"), None));
        e.file_failed(&[1; 32], 2, "refused".into());
        let held: Vec<bool> = e.data.contacts[0]
            .messages
            .iter()
            .map(|m| m.file.as_ref().is_some_and(FileMsg::held))
            .collect();
        assert_eq!(held, [true, false]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn received_file_names_are_made_safe_to_save() {
        for (from, to) in [
            ("report.pdf", "report.pdf"),
            ("Отчёт 2026.pdf", "Отчёт 2026.pdf"),
            (".zshenv", "_.zshenv"),
            (".bash_profile", "_.bash_profile"),
            ("a.txt:evil", "a.txt_evil"),
            ("what?*.txt", "what__.txt"),
            ("CON", "_CON"),
            ("nul.txt", "_nul.txt"),
            ("com1.log", "_com1.log"),
            ("common.log", "common.log"),
            ("name. . ", "name"),
            (" . ", "_"),
            ("a\u{202E}fdp.exe", "afdp.exe"),
        ] {
            assert_eq!(safe_name(from), to, "{from:?}");
        }
    }

    #[test]
    fn plain_ws_only_for_local_or_onion() {
        for ok in [
            "wss://relay.example.org/",
            "ws://localhost:8080/",
            "ws://127.0.0.1:8080",
            "ws://[::1]:8080/",
        ] {
            assert!(relay_url_ok(ok), "{ok}");
        }
        for bad in [
            "ws://relay.example.org/",
            "ws://10.0.0.5:8080/",
            "ws://localhost.evil.org/",
            "http://localhost/",
            "",
            // The host after `@`, `?` or `#` is what the transport connects to.
            "ws://localhost:8080@evil.org/",
            "ws://[::1]@evil.org/",
            "ws://evil.org#.onion",
            "ws://evil.org?x=.onion",
            "ws://evil.org/.onion",
            // Onion addresses go in their own field, used only through Tor.
            "ws://abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrstuv.onion/",
            "wss://abcdefghijklmnopqrstuvwxyz234567abcdefghijklmnopqrstuv.onion/",
        ] {
            assert!(!relay_url_ok(bad), "{bad}");
        }
        assert_eq!(ws_host("ws://x.onion/.onion/").as_deref(), Some("x.onion"));
        assert_eq!(
            ws_host("ws://evil.org/x.onion").as_deref(),
            Some("evil.org")
        );
    }
    #[tokio::test]
    async fn a_removed_ai_key_that_is_not_saved_is_an_error() {
        let (mut e, dir) = offline("audit-ai");
        let i = e.add_ai("http://127.0.0.1:11434/v1", "example").unwrap();
        e.replace_ai_key_at(i, "dummy".into()).unwrap();
        e.broken_disk = true;
        let result = e.remove_ai_key_at(i);
        assert!(!e.ai_settings_at(i).unwrap().key_stored);
        let Unlocked::Open(loaded) =
            Engine::unlock(&dir.join("state"), b"correct horse battery staple violin").unwrap()
        else {
            panic!()
        };
        assert!(loaded.ai_settings_at(i).unwrap().key_stored);
        assert!(result.is_err(), "reported success but key still stored");
    }
    #[tokio::test]
    async fn a_document_that_is_not_saved_is_not_queued() {
        let (mut e, _) = offline("audit-dm");
        let mut c = contact(9, "offline");
        c.theirs = Some(Addr {
            relay_url: e.home(),
            onion_url: None,
            send_id: [1; 16],
        });
        e.data.push_person(c);
        let i = e.index(&[9; 32]).unwrap();
        e.broken_disk = true;
        let r = e.send_file(i, "sample.bin", vec![1; 32]);
        assert!(e.save_failed);
        assert!(r.is_err(), "returned success without saving direct file");
    }
}
