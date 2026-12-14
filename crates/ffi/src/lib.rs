//! What the Android app sees of `termchat-engine` (ADR-011): an `Account`
//! with plain methods, and a `Listener` the engine calls back.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use termchat_core::proto::{Ed25519Key, Invite};
use termchat_engine::ai::Preset as EngineAiPreset;
use termchat_engine::data::{Contact, Forward, Group, Msg, MsgKey, Status};
use termchat_engine::engine::{self, Setup};
// Audit 2026-12-14 #8: passwords and secrets from the app are wiped here once used.
use termchat_engine::{Engine, Happened, Unlocked};
use tokio::runtime::Runtime;
use tokio::task::JoinHandle;
use zeroize::Zeroizing;

mod markdown;
pub use markdown::{
    MarkEdit, MarkdownBlock, MarkdownSpan, apply_mark, convert_block, parse_markdown,
};

uniffi::setup_scaffolding!();

/// How often the relay's events are taken in.
/// Polling, 200 ms of latency; await the channel if that shows.
const POLL: Duration = Duration::from_millis(200);
/// A document named by its id that no message holds any more.
const GONE: &str = "this file is gone";

fn runtime() -> &'static Runtime {
    static RT: OnceLock<Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap_or_else(|e| panic!("cannot start tokio: {e}"))
    })
}

/// Reaches Kotlin as an exception whose message is the text.
#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum TermchatError {
    #[error("{0}")]
    Failed(String),
}

impl From<String> for TermchatError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

type Result<T> = std::result::Result<T, TermchatError>;

/// What the app shows after something happened (`Happened` in the engine).
#[derive(uniffi::Enum)]
pub enum Event {
    /// A new message or contact request from contact `index`.
    Alert { index: Option<u32>, request: bool },
    /// One line for a status bar or a toast.
    Note { text: String },
    /// Worth a dialog.
    Notice { text: String },
    /// Everything is erased; go to the first-run screen with this note.
    Wiped { note: String },
    /// A wipe could not tell the relay: show `why`, then ask "wipe anyway?".
    WipeAnyway { why: String },
    /// An incognito invite asked for earlier is ready (ADR-023).
    Invite { text: String },
    /// A new message in group `index` (ADR-027); `in_view`: in the channel
    /// open now (ADR-074).
    GroupAlert { index: Option<u32>, in_view: bool },
    /// PLAN Q4: a reminder came due there, muted or not; `at`: when it was
    /// due, so one already pointed out while locked is not again.
    Reminder { place: Option<Place>, at: u64 },
}

#[uniffi::export(with_foreign)]
pub trait Listener: Send + Sync {
    fn on_event(&self, event: Event);
    /// Something in the account changed: contacts, messages or the link.
    fn on_change(&self);
}

/// ADR-070: the platform's device-bound AEAD wrapper. Kotlin owns Android
/// Keystore; Rust owns the fixed state-file format. `None` is an undifferentiated
/// platform failure, so key bytes never travel in exception text.
#[uniffi::export(with_foreign)]
pub trait StateWrapper: Send + Sync {
    /// Encrypts `plaintext` with public `aad`; returns `iv | ciphertext | tag`.
    fn wrap(&self, aad: Vec<u8>, plaintext: Vec<u8>) -> Option<Vec<u8>>;
    /// Reverses `wrap`; `None` for a missing, foreign or corrupt wrapper.
    fn unwrap(&self, aad: Vec<u8>, payload: Vec<u8>) -> Option<Vec<u8>>;
    /// Deletes the platform key, best effort, on every wipe.
    fn delete(&self);
}

struct ForeignDeviceWrapper(Arc<dyn StateWrapper>);

impl termchat_engine::DeviceWrapper for ForeignDeviceWrapper {
    fn wrap(&self, aad: &[u8], plaintext: &[u8]) -> std::result::Result<Vec<u8>, String> {
        self.0
            .wrap(aad.to_vec(), plaintext.to_vec())
            .ok_or_else(|| "device wrapper failed".into())
    }

    fn unwrap(&self, aad: &[u8], payload: &[u8]) -> std::result::Result<Vec<u8>, String> {
        self.0
            .unwrap(aad.to_vec(), payload.to_vec())
            .ok_or_else(|| "device wrapper failed".into())
    }

    fn delete(&self) {
        self.0.delete();
    }
}

fn device_wrapper(wrapper: Arc<dyn StateWrapper>) -> Arc<dyn termchat_engine::DeviceWrapper> {
    Arc::new(ForeignDeviceWrapper(wrapper))
}

/// UnifiedPush instance of the main identity's invite queue: the connector's
/// default (ADR-014). Every other queue has its own instance (ADR-023).
const MAIN_INSTANCE: &str = "default";

/// The member of group `g` with this fingerprint.
fn member_key(e: &Engine, g: usize, fingerprint: &str) -> std::result::Result<[u8; 32], String> {
    e.data.groups[g]
        .members()
        .iter()
        .find(|m| termchat_core::fingerprint(&m.ed25519) == fingerprint)
        .map(|m| m.ed25519)
        .ok_or_else(|| String::from("not in this group"))
}

/// A chat or group that moved while a document waited to go.
const MOVED: &str = "the chat changed meanwhile: send it again";

fn hex<const N: usize>(key: &[u8; N]) -> String {
    key.iter().map(|b| format!("{b:02x}")).collect()
}

/// A channel id in the hex form the views carry.
fn channel_key(id: &str) -> std::result::Result<[u8; 16], String> {
    let hex = id.as_bytes();
    if hex.len() != 32 {
        return Err("no such channel".into());
    }
    let digit = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    };
    let mut out = [0; 16];
    for (n, b) in out.iter_mut().enumerate() {
        let hi = digit(hex[n * 2]).ok_or_else(|| String::from("no such channel"))?;
        let lo = digit(hex[n * 2 + 1]).ok_or_else(|| String::from("no such channel"))?;
        *b = hi << 4 | lo;
    }
    Ok(out)
}

/// ADR-074: one active or former group channel for the selector.
#[derive(uniffi::Record)]
pub struct ChannelView {
    /// Opaque id as 32 lowercase hex characters; zero is `#general`.
    pub id: String,
    /// Active name; a former channel without a known name shows a short id prefix.
    pub name: String,
    pub unread: u32,
    pub muted_until: Option<u64>,
    /// The channel itself is open for writing. False for former channels;
    /// group access and a write timeout are still checked when sending.
    pub write_open: bool,
    pub admins_only: bool,
    pub replies_only: bool,
    /// ADR-074 I16: the slow mode that holds us here in seconds, zero when
    /// none does; then the seconds before our next post, if we must wait.
    pub slow: u16,
    pub slow_wait: Option<u64>,
    /// It was removed; rows remain under this id in the former view.
    pub former: bool,
}

/// ADR-074 I16: one channel's rules as the main admin's form shows them.
#[derive(uniffi::Record)]
pub struct ChannelRulesView {
    pub slow: u16,
    /// Speakers' fingerprints, as `MemberView.fingerprint`.
    pub speakers: Vec<String>,
    /// Members who may be speakers; empty unless only admins post here.
    pub choices: Vec<String>,
    /// Members whose app shows no speakers' posts, and members whose
    /// app we do not know.
    pub older: u32,
    pub unknown: u32,
}

fn channel_view(e: &Engine, g: usize, channel: engine::ChannelInfo) -> ChannelView {
    let replies_only = e.group_replies_only(g, channel.id);
    let (slow, slow_wait) = e.group_slow(g, channel.id).unwrap_or_default();
    ChannelView {
        slow,
        slow_wait,
        id: hex(&channel.id),
        name: channel.name,
        unread: u32::try_from(channel.unread).unwrap_or(u32::MAX),
        muted_until: channel.mute_until,
        write_open: channel.write_open,
        admins_only: channel.admins_only,
        replies_only,
        former: channel.former,
    }
}

/// ADR-046 amendment 1: a tag in Notes and how many notes carry it.
#[derive(uniffi::Record)]
pub struct TagCount {
    pub tag: String,
    pub count: u32,
}

/// ADR-045: an introduction waiting for our answer in a chat.
#[derive(uniffi::Record)]
pub struct IntroView {
    pub id: u64,
    /// `true`: they ask us to meet someone; `false`: they pass on an invite.
    pub ask: bool,
    pub nickname: String,
    pub fingerprint: String,
}

/// ADR-044 amendment 1: an image for the Android viewer, RGBA with alpha
/// premultiplied by the engine, at most `picture::MAX_SHOWN` on the longest side.
#[derive(uniffi::Record)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

fn picture(bytes: &[u8], max_pixels: u64) -> std::result::Result<Picture, String> {
    let mut p = termchat_engine::picture::decode_android(bytes, max_pixels)?;
    Ok(Picture {
        width: p.width,
        height: p.height,
        rgba: p.take_rgba(),
    })
}

/// Decode-only entry point for the isolated Android decoder: no account,
/// engine state, storage or network is touched.
#[uniffi::export]
pub fn decode_picture(bytes: Vec<u8>, max_pixels: u64) -> Result<Picture> {
    Ok(picture(&bytes, max_pixels)?)
}

/// ADR-044 amendment 1: the Android viewer's pixel limit for memory size.
/// `total_mem` is `ActivityManager.MemoryInfo.totalMem` in bytes. The 6 GiB
/// step is literal: a phone reporting 5.6 GiB (many nominal 6 GiB phones)
/// stays at 24 MP, so 40 MP is for memory that Android actually reports as
/// at least 6 GiB.
#[uniffi::export]
pub fn image_pixel_limit(low_ram: bool, total_mem: u64) -> u64 {
    if low_ram || total_mem < (3 << 30) {
        16_000_000
    } else if total_mem < (6 << 30) {
        24_000_000
    } else {
        termchat_engine::picture::MAX_PIXELS
    }
}

#[derive(uniffi::Enum)]
pub enum AiPreset {
    Custom,
    Ollama,
    OpenRouter,
    Gemini,
}

impl From<AiPreset> for EngineAiPreset {
    fn from(preset: AiPreset) -> Self {
        match preset {
            AiPreset::Custom => Self::Custom,
            AiPreset::Ollama => Self::Ollama,
            AiPreset::OpenRouter => Self::OpenRouter,
            AiPreset::Gemini => Self::Gemini,
        }
    }
}

/// ADR-065: one display-ready moderation row, newest first.
#[derive(uniffi::Record)]
pub struct ModLogRow {
    pub at: u64,
    pub actor: String,
    pub action: String,
    pub subject: Option<String>,
    pub uncertain: bool,
}

#[derive(uniffi::Record)]
pub struct AiSettingsView {
    pub index: u32,
    pub name: String,
    pub enabled: bool,
    pub base_url: String,
    pub model: String,
    pub key_stored: bool,
    pub in_flight: bool,
}

#[derive(uniffi::Record)]
pub struct AiFilePreviewView {
    pub token: u64,
    pub name: String,
    pub size: u32,
    pub image: bool,
    pub output_mime: Option<String>,
    pub output_size: Option<u32>,
    pub contact: String,
    pub host: String,
}

#[derive(uniffi::Record)]
pub struct ContactView {
    pub index: u32,
    pub name: String,
    pub fingerprint: String,
    pub unread: u32,
    pub verified: bool,
    /// ADR-046: the Notes chat, kept on your own devices.
    pub notes: bool,
    /// ADR-059: the local AI pseudo-contact.
    pub ai: bool,
    pub blocked: bool,
    pub left: bool,
    /// They asked; Accept or delete.
    pub request: bool,
    pub expires_in: Option<u32>,
    pub no_history: bool,
    pub last_at: u64,
    /// The name they know us by, if we talk to them from an incognito identity (ADR-014).
    pub incognito: Option<String>,
    /// From before anonymous queues: only a new invite brings them back (ADR-023).
    pub needs_invite: bool,
    /// Their app reads answers, edits, deletes and reactions (ADR-025).
    pub rich: bool,
    /// "off", "always" or the time left: no notification for its messages.
    pub mute: String,
    /// At the top of the list.
    pub pinned: bool,
    /// The local icon's name (`contact_icons`); `None`: the letter.
    pub icon: Option<String>,
    /// Above the others, under "Archived".
    pub archived: bool,
    /// Its link has not reached the relay yet: its messages wait (ADR-038).
    pub connecting: bool,
    /// ADR-068: their status, only with the Status setting on.
    pub status: Option<StatusView>,
    /// ADR-068: "Notify during do not disturb", ours alone.
    pub dnd_notify: bool,
}

/// ADR-068: a status as the apps show it; the text is plain and cleaned.
#[derive(uniffi::Record)]
pub struct StatusView {
    pub dnd: bool,
    pub text: Option<String>,
    /// Unix seconds; `None`: no end.
    pub until: Option<u64>,
    /// "do not disturb · text", either alone.
    pub label: String,
}

/// ADR-068: an end the form offers.
#[derive(uniffi::Record)]
pub struct StatusDuration {
    pub label: String,
    /// Seconds from now; `None`: no end.
    pub seconds: Option<u64>,
}

fn status_view(w: &termchat_engine::data::StatusWrite) -> StatusView {
    StatusView {
        dnd: w.dnd,
        text: engine::status_text(w),
        until: w.until,
        label: engine::status_label(w),
    }
}

/// A chat as a plain text file: its suggested name and the text.
#[derive(uniffi::Record)]
pub struct ExportView {
    pub name: String,
    pub text: String,
}

/// A chat or a group, for `forward`.

#[derive(uniffi::Record)]
pub struct EmojiPackView {
    pub name: String,
    pub author: String,
    pub version: u32,
    pub sprites: u32,
    pub hash: String,
    pub short_hash: String,
    pub canonical_size: u32,
    pub valid: bool,
}

#[derive(uniffi::Record)]
pub struct EmojiPackInstall {
    pub pack: EmojiPackView,
    pub added: bool,
}

#[derive(uniffi::Record)]
pub struct EmojiPackFile {
    pub name: String,
    pub data: Vec<u8>,
}

#[derive(uniffi::Record)]
pub struct EmojiChoiceView {
    pub reference: String,
    pub name: String,
    pub pack: Option<String>,
    pub rows: Vec<String>,
    pub shadowed: bool,
    /// ADR-069: from the group's own pack.
    pub group: bool,
}

/// ADR-069: how many members are known to be on an older app after the main
/// admin attached a pack, and how many are not known.
#[derive(uniffi::Record)]
pub struct GroupPackAttached {
    pub older: u32,
    pub unknown: u32,
}

#[derive(uniffi::Record)]
pub struct EmojiSpriteView {
    pub rows: Vec<String>,
}

fn pack_view(info: termchat_engine::emoji::PackInfo) -> EmojiPackView {
    EmojiPackView {
        name: info.name,
        author: info.author,
        version: info.version,
        sprites: info.sprites as u32,
        hash: hex(&info.hash),
        short_hash: info.short_hash,
        canonical_size: info.canonical_size as u32,
        valid: info.valid,
    }
}

fn choice_view(choice: termchat_engine::emoji::EmojiChoice) -> EmojiChoiceView {
    EmojiChoiceView {
        reference: choice.reference,
        name: choice.name,
        pack: choice.pack,
        rows: choice.rows,
        shadowed: choice.shadowed,
        group: choice.group,
    }
}

fn pack_hash(text: &str) -> std::result::Result<[u8; 64], String> {
    let byte = |pair: Option<&[u8]>| -> std::result::Result<u8, String> {
        let pair = pair.ok_or_else(|| "bad emoji pack hash".to_string())?;
        let digit = |b: u8| -> std::result::Result<u8, String> {
            match b {
                b'0'..=b'9' => Ok(b - b'0'),
                b'a'..=b'f' => Ok(b - b'a' + 10),
                b'A'..=b'F' => Ok(b - b'A' + 10),
                _ => Err("bad emoji pack hash".into()),
            }
        };
        Ok(digit(pair[0])? * 16 + digit(pair[1])?)
    };
    if text.len() != 128 {
        return Err("bad emoji pack hash".into());
    }
    let bytes = text.as_bytes();
    let mut out = [0; 64];
    for (i, out) in out.iter_mut().enumerate() {
        *out = byte(bytes.get(2 * i..2 * i + 2))?;
    }
    Ok(out)
}

#[derive(uniffi::Enum)]
pub enum Place {
    Chat { index: u32 },
    Group { index: u32 },
}

/// The text or still-held document a message can forward (ADR-017, ADR-059).
#[derive(uniffi::Enum)]
pub enum ForwardData {
    Text { text: String },
    File { name: String, data: Vec<u8> },
}

/// A message waiting to go later (PLAN Q4).
#[derive(uniffi::Record)]
pub struct LaterView {
    pub at: u64,
    pub text: String,
    /// A reminder of a message, never sent; `rung` once it came due.
    pub remind: bool,
    pub rung: bool,
    /// The message it reminds of, for Show; none for a send later.
    pub message: Option<MessageKey>,
    /// That message answers in a thread: Show opens the thread at it.
    pub thread_root: Option<MessageKey>,
    /// ADR-074: the channel a group send-later belongs to, as hex.
    pub channel: String,
}

/// Audit 2026-12-13, finding 10: time and text both, so a neighbour due in
/// the same second that moved up into row `n` is not the one cancelled.
fn still_planned(
    later: &[termchat_engine::data::Later],
    messages: &[Msg],
    n: u32,
    at: u64,
    text: &str,
) -> std::result::Result<(), String> {
    match later.get(n as usize) {
        Some(l) if l.at == at && termchat_engine::engine::later_text(l, messages) == text => Ok(()),
        _ => Err("the list changed; try again".into()),
    }
}

fn views(later: &[termchat_engine::data::Later], messages: &[Msg]) -> Vec<LaterView> {
    if later.is_empty() {
        return Vec::new();
    }
    let threads = engine::threads(messages);
    let key_of = |r: usize| msg_key(&messages[r]);
    later
        .iter()
        .map(|l| {
            let row = engine::find_reminded(messages, l)
                .and_then(|m| messages.iter().position(|x| std::ptr::eq(x, m)));
            LaterView {
                at: l.at,
                text: termchat_engine::engine::later_text(l, messages).to_string(),
                remind: l.remind,
                rung: l.rung,
                message: row.map(key_of),
                thread_root: row
                    .and_then(|row| threads.root(row).filter(|&root| root != row))
                    .map(key_of),
                channel: hex(&l.channel),
            }
        })
        .collect()
}

/// A message picked to delete: its `MessageView` id and side.
#[derive(uniffi::Record)]
pub struct Picked {
    pub id: u64,
    pub mine: bool,
}

/// Where the picked messages are now; in a group the id alone names one.
fn picked_rows(msgs: &[Msg], picked: &[Picked], group: bool) -> Vec<usize> {
    let hit = |m: &Msg, p: &Picked| m.id == Some(p.id) && (group || m.mine == p.mine);
    (0..msgs.len())
        .filter(|&n| !msgs[n].deleted && picked.iter().any(|p| hit(&msgs[n], p)))
        .collect()
}

/// A message named across time, from its `MessageView`: an answer, an edit,
/// a delete or a forward that waits on the person keeps this, since rows
/// move as older messages expire.
#[derive(uniffi::Record, Clone)]
pub struct MessageKey {
    pub id: Option<u64>,
    pub mine: bool,
    pub at: u64,
    /// A group message's author key: ids alone can collide (ADR-062).
    pub author: Option<Vec<u8>>,
}

/// The engine key of a cross-FFI key; a malformed author key means it is gone.
fn engine_key(k: &MessageKey) -> std::result::Result<MsgKey, String> {
    let author = k
        .author
        .as_deref()
        .map(<[u8; 32]>::try_from)
        .transpose()
        .map_err(|_| String::from("the message is gone"))?;
    Ok(MsgKey {
        id: k.id,
        mine: k.mine,
        at: k.at,
        author,
    })
}

/// Where message `k` is in `msgs` now.
fn row(msgs: &[Msg], k: MessageKey) -> std::result::Result<usize, String> {
    engine_key(&k)?
        .row(msgs)
        .ok_or_else(|| String::from("the message is gone"))
}

/// ADR-064: the pin of `msgs` as a view, or none while it hides.
fn pin_view(msgs: &[Msg], pin: Option<termchat_engine::data::Pin>) -> Option<PinView> {
    let row = termchat_engine::data::pinned_row(msgs, pin.as_ref()?)?;
    let m = &msgs[row];
    let threads = engine::threads(msgs);
    let key_of = |r: usize| msg_key(&msgs[r]);
    Some(PinView {
        key: key_of(row),
        thread_root: threads.root(row).filter(|&root| root != row).map(key_of),
        text: engine::clean_text(
            &m.file
                .as_ref()
                .map_or_else(|| m.text.clone(), |f| f.label()),
        ),
        channel: hex(&m.channel),
    })
}

fn forward_at(e: &Engine, from: &Place, msg: MessageKey) -> std::result::Result<Forward, String> {
    let at = |n: u32| usize::try_from(n).unwrap_or(usize::MAX);
    let msgs = match from {
        Place::Chat { index } => e.data.contacts.get(at(*index)).map(|c| &c.messages),
        Place::Group { index } => e.data.groups.get(at(*index)).map(|g| &g.messages),
    };
    msgs.and_then(|m| row(m, msg).ok().map(|n| &m[n]))
        .and_then(Msg::forwardable)
        .ok_or_else(|| String::from("nothing here to forward"))
}

#[derive(uniffi::Record)]
pub struct MessageView {
    pub save_blocks: Vec<markdown::SavedBlock>,
    pub mine: bool,
    /// What a pick for `delete_here` names it by, with `mine`: rows move
    /// as older messages expire. `None`: it cannot be picked.
    pub id: Option<u64>,
    pub text: String,
    pub at: u64,
    pub system: bool,
    /// "queued", "sending", "sent", "received", "system" or the failure.
    pub status: String,
    /// A document (ADR-017): its name; `text` then holds name, size, progress.
    pub file_name: Option<String>,
    /// A received document still waiting to be saved or discarded.
    pub file_unsaved: bool,
    /// The document's id: it names a received document in the calls that
    /// save, view or forget it, which outlive the row (audit 2026-11-25, 3).
    pub file_id: Option<u32>,
    /// ADR-043: a document offered to us, not asked for or declined yet.
    pub file_offered: bool,
    /// ADR-044: a received image that can be viewed now.
    pub file_picture: bool,
    /// It can be answered and reacted to (ADR-025).
    pub pointable: bool,
    /// Ours: on a device of theirs, and seen by them (ADR-041).
    pub delivered: bool,
    pub read: bool,
    /// Its text, or a received document still here, can go to another chat.
    pub forwardable: bool,
    /// PLAN Q4: it can carry a reminder: not deleted, not disappearing.
    pub remindable: bool,
    pub edited: bool,
    pub deleted: bool,
    /// In a group: who removed it through moderation, cleaned for display.
    pub removed_by: Option<String>,
    /// In a group: the local user may remove it through moderation.
    pub moderator_removable: bool,
    /// The source of the reply preview, or a note that the message is gone.
    pub quote: Option<String>,
    pub quote_markdown: bool,
    pub thread_replies: u32,
    pub thread_last_at: u64,
    pub thread_root: Option<MessageKey>,
    /// An answer inside a group thread: shown there, not in the group's list.
    pub in_thread: bool,
    /// Indices into `reactions()`.
    pub their_reaction: Option<u8>,
    pub my_reaction: Option<u8>,
    /// In a group: who wrote it, when not us (ADR-027).
    pub author: Option<String>,
    /// That author's key, for the `MessageKey` the app builds from this.
    pub author_key: Option<Vec<u8>>,
    /// The colour of that name, as an index into the theme's slots.
    pub author_slot: Option<u32>,
    /// In a group: each reaction once, with how many chose it.
    pub counts: Vec<ReactionCount>,
    /// ADR-032 amendment 1: a question from `ask` not answered yet: its
    /// "yes CODE" and "no CODE", for two buttons. Empty otherwise.
    pub answers: Vec<String>,
    /// ADR-051: a question from `ask-secret` not answered yet: its code, for
    /// Send secret and a No that sends "no CODE". Empty otherwise.
    pub secret_code: String,
    /// ADR-077: a secret from the contact that can be opened once now.
    pub once: bool,
    pub poll: Option<PollView>,
    pub event: Option<EventView>,
    /// ADR-074: the group channel id as 32 lowercase hex characters; zero
    /// outside groups and for `#general`.
    pub channel: String,
}

/// ADR-064: the pinned message of a chat or a group, for the bar above the
/// messages. Absent while the target is unknown, deleted or cleared.
#[derive(uniffi::Record)]
pub struct PinView {
    /// The pinned message, for scrolling to it.
    pub key: MessageKey,
    /// It is a thread's reply: tapping opens the thread at it (ADR-064).
    pub thread_root: Option<MessageKey>,
    pub text: String,
    /// ADR-074: the channel the pinned row belongs to, as hex.
    pub channel: String,
}

/// ADR-071: the stable identifier of the conversation a hit belongs to.
#[derive(uniffi::Enum)]
pub enum SearchHitChat {
    Contact { fingerprint: String },
    Group { id: String },
}

/// ADR-071: one display-ready hit in the snapshot. `row` is only a hint.
#[derive(uniffi::Record)]
pub struct SearchHitView {
    pub chat: SearchHitChat,
    pub chat_name: String,
    pub key: MessageKey,
    pub row: u32,
    pub at: u64,
    pub snippet: String,
    /// Display-ready author in a group; none in a one-to-one chat or Notes.
    pub author: Option<String>,
    /// ADR-074: the hit's group channel as hex; zero outside groups and in `#general`.
    pub channel: String,
}

/// ADR-071: where a hit is now, resolved by its stable key under the lock.
#[derive(uniffi::Record)]
pub struct MessageTargetView {
    pub place: Place,
    pub row: u32,
    /// The hit answers in this group thread: open the thread at the row.
    pub thread_root: Option<MessageKey>,
    /// ADR-074: the channel of the row found, as hex.
    pub channel: String,
}

fn search_hit_view(hit: engine::Hit) -> SearchHitView {
    let chat = match hit.chat {
        engine::HitChat::Contact(key) => SearchHitChat::Contact {
            fingerprint: termchat_core::fingerprint(&key),
        },
        engine::HitChat::Group(id) => SearchHitChat::Group { id: hex(&id) },
    };
    SearchHitView {
        chat,
        chat_name: hit.chat_name,
        key: view_key(hit.key),
        row: u32::try_from(hit.row).unwrap_or(u32::MAX),
        at: hit.at,
        snippet: hit.snippet,
        author: hit.author,
        channel: hex(&hit.channel),
    }
}

/// The current target of `key` in `msgs`; `hint` is trusted only after the
/// key comparison. `thread_root` is set only for an answer inside a thread.
fn message_target(
    msgs: &[Msg],
    threads: Option<&engine::ThreadIndex>,
    key: &MsgKey,
    hint: usize,
    place: Place,
) -> Option<MessageTargetView> {
    let row = engine::hit_row(msgs, key, hint)?;
    let in_thread = threads.is_some_and(|t| t.in_thread(row));
    let thread_root = threads
        .and_then(|t| t.root(row))
        .filter(|_| in_thread)
        .map(|root| msg_key(&msgs[root]));
    Some(MessageTargetView {
        place,
        row: u32::try_from(row).unwrap_or(u32::MAX),
        thread_root,
        channel: hex(&msgs[row].channel),
    })
}

#[derive(uniffi::Record)]
pub struct PollView {
    /// The poll author's identity, to distinguish polls with the same ID.
    pub author: String,
    pub options: Vec<PollOption>,
    pub voters: u32,
    pub multi: bool,
    pub closed: bool,
    pub active: bool,
}

#[derive(uniffi::Record)]
pub struct PollOption {
    pub text: String,
    pub voters: Vec<String>,
    /// Each voter's name colour slot, beside `voters` (`themes::name_slot`).
    pub slots: Vec<u32>,
    pub selected: bool,
}

#[derive(uniffi::Record)]
pub struct EventView {
    /// The event author's identity, to distinguish events with the same ID.
    pub author: String,
    pub starts_at: u64,
    pub duration: Option<u32>,
    pub place: Option<String>,
    pub changed: bool,
    pub cancelled: bool,
    pub active: bool,
    pub going: Vec<EventAnswer>,
    pub maybe: Vec<EventAnswer>,
    pub cant_go: Vec<EventAnswer>,
    pub own_answer: u8,
    /// Seconds before the start our waiting reminder rings, if one waits.
    pub reminder: Option<u64>,
}

#[derive(uniffi::Record)]
pub struct EventAnswer {
    pub name: String,
    pub slot: u32,
}

#[derive(uniffi::Record)]
pub struct ReactionCount {
    pub reaction: u8,
    pub count: u32,
}

/// A small private group (ADR-027).
#[derive(uniffi::Record)]
pub struct GroupView {
    pub index: u32,
    /// Stable while indices move: a call made later names the group by it.
    pub id: String,
    pub name: String,
    pub members: u32,
    pub unread: u32,
    /// We hold the group's admin token: we may invite (ADR-042).
    pub admin: bool,
    /// We are the main admin: we remove, name, set the timer, make admins.
    pub main_admin: bool,
    /// We are a moderator (ADR-042, amendment 5).
    pub moderator: bool,
    /// What leaving says: who runs the group after us (ADR-042).
    pub leave_note: String,
    /// We left or were removed: read-only.
    pub left: bool,
    /// The admin's disappearing timer, seconds.
    pub expires_in: Option<u32>,
    pub last_at: u64,
    /// As for a chat: "off", "always" or the time left.
    pub mute: String,
    /// As for a chat: the local icon's name, `None` for the letter.
    pub icon: Option<String>,
    /// Our own moderation timeout ends then (ADR-042, amendment 5).
    pub own_muted_until: Option<u64>,
    /// Its link has not reached the relay yet (ADR-038).
    pub connecting: bool,
}

/// One of our devices (ADR-028), the main one first.
#[derive(uniffi::Record)]
pub struct DeviceView {
    /// Seen only by our own devices; empty if none was given.
    pub label: String,
    pub fingerprint: String,
    pub main: bool,
    pub me: bool,
}

/// ADR-078: a live group join code and when it lapses, for display.
#[derive(uniffi::Record)]
pub struct GroupCodeView {
    pub text: String,
    pub expires_at: u64,
}

#[derive(uniffi::Record)]
pub struct MemberView {
    pub labels: Vec<String>,
    pub name: String,
    pub fingerprint: String,
    /// ADR-067: the member's group icon, an index into `contact_icons()`;
    /// `None` is really the letter fallback, never the local contact icon.
    pub icon: Option<u8>,
    /// An admin, main or helper (ADR-042).
    pub admin: bool,
    /// The main admin.
    pub main_admin: bool,
    /// A moderator (ADR-042, amendment 5).
    pub moderator: bool,
    /// Their active moderation timeout ends then.
    pub muted_until: Option<u64>,
    pub me: bool,
}

/// ADR-067: our own profile write in one group, as the form shows it.
#[derive(uniffi::Record)]
pub struct GroupProfileView {
    /// `None` or empty: the roster nickname.
    pub nickname: Option<String>,
    /// An index into `contact_icons()`; `None`: the letter fallback.
    pub icon: Option<u8>,
}

/// A group invite from contact `from`, to join or decline.
#[derive(uniffi::Record)]
pub struct GroupInviteView {
    pub index: u32,
    pub from: u32,
    pub name: String,
}

/// A contact the admin can invite, and whether they are invited already.
#[derive(uniffi::Record)]
pub struct InvitableView {
    pub index: u32,
    pub name: String,
    pub invited: bool,
}

/// How a reaction is drawn (ADR-025): lit pixels as x, y pairs in an 11×11
/// square, and its colour as an index into a theme's 17 colours.
#[derive(uniffi::Record)]
pub struct Reaction {
    pub name: String,
    pub pixels: Vec<u8>,
    pub slot: u32,
}

/// How long ago, short: "now", "5m", "2h", "3d".
/// ADR-061: an emoji picker tab's label, cut to a fixed width.
#[uniffi::export]
pub fn emoji_tab_label(pack: Option<String>) -> String {
    termchat_engine::emoji::tab_label(pack.as_deref())
}

#[uniffi::export]
pub fn age(at: u64) -> String {
    engine::age(at)
}

/// A duration, short and rounded down: "10m", "3h", "1d".
#[uniffi::export]
pub fn short_span(seconds: u64) -> String {
    engine::span(seconds)
}

/// How much later a message can go, or a reminder ring, in seconds (PLAN Q4).
/// ADR-074 I16: the slow-mode intervals the form offers, `0` for Off.
#[uniffi::export]
pub fn slow_modes() -> Vec<u16> {
    termchat_core::proto::SLOW_MODE_SECS.to_vec()
}

/// "30 s", "5 min", "1 h".
#[uniffi::export]
pub fn slow_label(secs: u16) -> String {
    engine::slow_label(secs)
}

#[uniffi::export]
pub fn later_choices() -> Vec<u64> {
    engine::LATER.to_vec()
}

/// A document's size as the history shows it.
#[uniffi::export]
pub fn size_text(bytes: u32) -> String {
    termchat_engine::data::size_text(bytes)
}

/// The largest document one can send (ADR-043).
#[uniffi::export]
pub fn max_document_bytes() -> u32 {
    termchat_core::proto::MAX_LARGE_FILE_BYTES
}

/// The largest document a group takes (ADR-027 amendment).
#[uniffi::export]
pub fn max_group_document_bytes() -> u32 {
    termchat_core::proto::MAX_FILE_BYTES
}

#[uniffi::export]
pub fn reactions() -> Vec<Reaction> {
    (0..termchat_core::proto::REACTIONS)
        .map(|r| Reaction {
            name: engine::REACTION_NAMES[usize::from(r)].into(),
            pixels: termchat_engine::reactions::pixels(r)
                .flat_map(|(x, y)| [x, y])
                .collect(),
            slot: termchat_engine::reactions::COLOURS[usize::from(r)] as u32,
        })
        .collect()
}

/// PLAN Q4: what a locked Android app does when its reminder alarm goes off.
#[derive(uniffi::Record, Debug, PartialEq)]
pub struct LockedAlarm {
    /// Say "Reminder" now.
    pub ring: bool,
    /// The latest reminder already said: the engine does not ring it again
    /// at the unlock.
    pub rung_until: u64,
    /// What still waits, soonest first: the next alarm is the first.
    pub later: Vec<u64>,
}

/// `saved`: the reminders' times (Unix seconds), soonest first, as kept for
/// a locked app; `rung_until`: the latest one said so far.
#[uniffi::export]
pub fn locked_alarm(saved: Vec<u64>, rung_until: u64, now: u64) -> LockedAlarm {
    let (due, later): (Vec<u64>, Vec<u64>) = saved.into_iter().partition(|&t| t <= now);
    LockedAlarm {
        ring: !due.is_empty(),
        rung_until: due.into_iter().max().unwrap_or(0).max(rung_until),
        later,
    }
}

/// Whether a reminder due at `at`, rung by the engine, is still to be said:
/// one said while the app was locked is not said again.
#[uniffi::export]
pub fn reminder_unsaid(at: u64, rung_until: u64) -> bool {
    at > rung_until
}

/// One of the apps' icons (engine `icons`): lit pixels as x, y pairs in an
/// 11×11 square. The app colours it.
#[derive(uniffi::Record)]
pub struct IconSprite {
    pub name: String,
    pub pixels: Vec<u8>,
}

#[uniffi::export]
pub fn icons() -> Vec<IconSprite> {
    termchat_engine::icons::ALL
        .iter()
        .map(|&i| IconSprite {
            name: i.name().into(),
            pixels: termchat_engine::icons::pixels(i)
                .flat_map(|(x, y)| [x, y])
                .collect(),
        })
        .collect()
}

/// A contact icon (engine `contact_icons`) on a 24×24 grid: polylines as
/// x, y pairs to stroke, and dots to fill. The app colours it.
#[derive(uniffi::Record)]
pub struct ContactIconDrawing {
    pub name: String,
    pub lines: Vec<Vec<f32>>,
    pub dots: Vec<f32>,
}

#[uniffi::export]
pub fn contact_icons() -> Vec<ContactIconDrawing> {
    termchat_engine::contact_icons::ALL
        .iter()
        .map(|&i| {
            let d = termchat_engine::contact_icons::drawing(i);
            ContactIconDrawing {
                name: i.name().into(),
                lines: d
                    .lines
                    .iter()
                    .map(|l| l.iter().flat_map(|&(x, y)| [x, y]).collect())
                    .collect(),
                dots: d.dots.iter().flat_map(|&(x, y)| [x, y]).collect(),
            }
        })
        .collect()
}

/// The name if this version draws it; anything else shows the letter.
fn known_icon(name: Option<&str>) -> Option<String> {
    name.and_then(termchat_engine::contact_icons::ContactIcon::from_name)
        .map(|i| i.name().to_string())
}

#[uniffi::export]
pub fn state_exists(dir: String) -> bool {
    state(&dir).exists()
}

/// Copies a backup in after its password opens it. `None` is the duress one:
/// everything is gone (ADR-003, amendment 1); otherwise it is open at once.
#[uniffi::export]
pub fn restore(
    dir: String,
    backup: String,
    password: String,
    listener: Arc<dyn Listener>,
    wrapper: Arc<dyn StateWrapper>,
) -> Result<Option<Arc<Account>>> {
    let password = Zeroizing::new(password);
    let _rt = runtime().enter();
    match engine::restore_with_device(
        &state(&dir),
        Path::new(&backup),
        password.as_bytes(),
        Some(device_wrapper(wrapper)),
    )? {
        Unlocked::Open(engine) => Ok(Some(Account::start(engine, listener))),
        Unlocked::Wiped => Ok(None),
    }
}

/// The first slot's salt of a backup, so a SAF document can be checked again
/// before the duress wipe deletes it (ADR-003, amendment 1).
#[uniffi::export]
pub fn backup_id(bytes: Vec<u8>) -> Option<Vec<u8>> {
    termchat_core::store::file_id(&bytes).map(|id| id.to_vec())
}

#[derive(uniffi::Record)]
pub struct Theme {
    pub name: String,
    /// 17 RGB colours, in the order of `termchat_engine::themes::SLOTS`.
    pub colors: Vec<u32>,
}

/// The colour themes the terminal client has too.
#[uniffi::export]
pub fn themes() -> Vec<Theme> {
    termchat_engine::themes::THEMES
        .iter()
        .map(|(name, c)| Theme {
            name: (*name).into(),
            colors: c.to_vec(),
        })
        .collect()
}

/// H11: the looks an app can take, the default first.
#[uniffi::export]
pub fn looks() -> Vec<String> {
    termchat_engine::themes::LOOKS.map(String::from).to_vec()
}

/// H11: the "2000s" look's own colours, in the order of the theme slots.
#[uniffi::export]
pub fn classic_colors() -> Vec<u32> {
    termchat_engine::themes::CLASSIC.to_vec()
}

/// "What's new": this build's CHANGELOG.md.
#[uniffi::export]
pub fn changelog() -> String {
    let all = include_str!("../../../CHANGELOG.md");
    all[all.find("## ").unwrap_or(0)..].to_string()
}

#[uniffi::export]
pub fn version() -> String {
    env!("CARGO_PKG_VERSION").into()
}

#[uniffi::export]
pub fn generate_password() -> String {
    termchat_engine::password::generate().to_string()
}

fn state(dir: &str) -> PathBuf {
    Path::new(dir).join("state")
}

#[derive(uniffi::Object)]
pub struct Account {
    engine: Arc<Mutex<Box<Engine>>>,
    poll: JoinHandle<()>,
}

impl Drop for Account {
    fn drop(&mut self) {
        self.poll.abort();
        self.lock().persist();
    }
}

/// `None` when the password was the duress one: everything is gone (ADR-003).
#[uniffi::export]
pub fn unlock(
    dir: String,
    password: String,
    listener: Arc<dyn Listener>,
    wrapper: Arc<dyn StateWrapper>,
) -> Result<Option<Arc<Account>>> {
    let password = Zeroizing::new(password);
    let _rt = runtime().enter();
    match Engine::unlock_with_device(
        &state(&dir),
        password.as_bytes(),
        Some(device_wrapper(wrapper)),
    )? {
        Unlocked::Open(engine) => Ok(Some(Account::start(engine, listener))),
        Unlocked::Wiped => Ok(None),
    }
}

/// The saved state cannot be opened on this phone with any password: its
/// Keystore key or side file is gone (ADR-070). Only then may the lock screen
/// offer a restore over it.
#[uniffi::export]
pub fn state_lost(dir: String, wrapper: Arc<dyn StateWrapper>) -> bool {
    termchat_engine::device_state_lost(&state(&dir), &device_wrapper(wrapper))
}

/// The project's public relay and its onion address, prefilled on first run.
#[uniffi::export]
pub fn default_relay() -> Vec<String> {
    vec![engine::DEFAULT_RELAY.into(), engine::DEFAULT_ONION.into()]
}

/// The nickname of a device set up only to be linked; the main device's
/// replaces it (ADR-028).
#[uniffi::export]
pub fn new_device_nickname() -> String {
    termchat_engine::NEW_DEVICE_NICKNAME.into()
}

/// This build can connect through Tor (ADR-004).
#[uniffi::export]
pub fn tor_available() -> bool {
    cfg!(feature = "tor")
}

/// A new identity. With `tor`, it connects only through Tor to `onion_url`.
#[uniffi::export]
#[allow(clippy::too_many_arguments)]
pub fn setup(
    dir: String,
    relay_url: String,
    onion_url: Option<String>,
    tor: bool,
    nickname: String,
    password: String,
    listener: Arc<dyn Listener>,
    wrapper: Arc<dyn StateWrapper>,
) -> Result<Arc<Account>> {
    let password = Zeroizing::new(password);
    let _rt = runtime().enter();
    let onion = onion_url
        .as_deref()
        .map(str::trim)
        .filter(|o| !o.is_empty());
    let setup = Setup {
        relay_url: relay_url.trim(),
        onion_url: onion,
        tor,
        nickname: nickname.trim(),
        password: password.as_str(),
    };
    Ok(Account::start(
        Engine::setup_with_device(&state(&dir), &setup, Some(device_wrapper(wrapper)))?,
        listener,
    ))
}

/// Runs the engine's timers; true when the UI must look again. An AI answer
/// (Codex review 2026-12-05, 5) and an expired message (audit 2026-12-06b,
/// finding 1) raise no event, yet the chat changed; expiry saves.
fn tick_changed(e: &mut Engine) -> bool {
    let (finished, saves) = (e.ai_finished, e.saves);
    e.tick();
    e.ai_finished != finished || e.saves != saves
}

impl Account {
    fn start(engine: Box<Engine>, listener: Arc<dyn Listener>) -> Arc<Self> {
        let engine = Arc::new(Mutex::new(engine));
        let shared = Arc::clone(&engine);
        let poll = runtime().spawn(async move {
            let mut ticks = 0u32;
            loop {
                let (events, changed) = {
                    let mut e = shared.lock().unwrap_or_else(PoisonError::into_inner);
                    let mut changed = false;
                    while let Ok(ev) = e.events.try_recv() {
                        e.on_relay(ev);
                        changed = true;
                    }
                    ticks = ticks.wrapping_add(1);
                    if ticks.is_multiple_of(5) {
                        changed |= tick_changed(&mut e);
                    }
                    let happened = std::mem::take(&mut e.happened);
                    let events: Vec<Event> = happened.into_iter().map(|h| event(&e, h)).collect();
                    (events, changed)
                };
                let changed = changed || !events.is_empty();
                for ev in events {
                    listener.on_event(ev);
                }
                if changed {
                    listener.on_change();
                }
                tokio::time::sleep(POLL).await;
            }
        });
        Arc::new(Self { engine, poll })
    }

    fn lock(&self) -> MutexGuard<'_, Box<Engine>> {
        self.engine.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `f` on group `index`, if it exists.
    fn with_group<T>(&self, index: u32, f: impl FnOnce(&mut Engine, usize) -> T) -> Result<T> {
        let _rt = runtime().enter();
        let mut e = self.lock();
        let g = usize::try_from(index).unwrap_or(usize::MAX);
        if g >= e.data.groups.len() {
            return Err(String::from("no such group").into());
        }
        Ok(f(&mut e, g))
    }

    fn with_group_id<T>(
        &self,
        id: &str,
        f: impl FnOnce(&mut Engine, usize) -> std::result::Result<T, String>,
    ) -> Result<T> {
        let _rt = runtime().enter();
        let mut e = self.lock();
        let g = e
            .data
            .groups
            .iter()
            .position(|g| hex(&g.id) == id)
            .ok_or(MOVED.to_owned())?;
        Ok(f(&mut e, g)?)
    }

    fn with_poll(
        &self,
        group: &str,
        author: &str,
        id: u64,
        f: impl FnOnce(&mut Engine, usize, usize) -> std::result::Result<(), String>,
    ) -> Result<()> {
        self.with_group_id(group, |e, g| {
            let own = e.identity_key();
            let row = e.data.groups[g]
                .messages
                .iter()
                .position(|m| {
                    m.id == Some(id) && m.poll.is_some() && hex(&m.author.unwrap_or(own)) == author
                })
                .ok_or("this poll is gone")?;
            f(e, g, row)
        })
    }

    fn with_event(
        &self,
        group: &str,
        author: &str,
        id: u64,
        f: impl FnOnce(&mut Engine, usize, usize) -> std::result::Result<(), String>,
    ) -> Result<()> {
        self.with_group_id(group, |e, g| {
            let own = e.identity_key();
            let row = e.data.groups[g]
                .messages
                .iter()
                .position(|m| {
                    m.id == Some(id) && m.event.is_some() && hex(&m.author.unwrap_or(own)) == author
                })
                .ok_or("this event is gone")?;
            f(e, g, row)
        })
    }

    /// Runs `f` on contact `index`, if it exists.
    fn with<T>(&self, index: u32, f: impl FnOnce(&mut Engine, usize) -> T) -> Result<T> {
        // Accepting, deleting, blocking or writing can start a relay link,
        // which needs the runtime: without it the spawn panics, the app sees
        // a quiet error, and the link waits for the next unlock (ADR-023).
        let _rt = runtime().enter();
        let mut e = self.lock();
        let i = usize::try_from(index).unwrap_or(usize::MAX);
        if i >= e.data.people() {
            return Err(String::from("no such contact").into());
        }
        Ok(f(&mut e, i))
    }

    fn with_contact<T>(
        &self,
        index: u32,
        fingerprint: &str,
        f: impl FnOnce(&mut Engine, usize) -> std::result::Result<T, String>,
    ) -> Result<T> {
        Ok(self.with(index, |e, i| {
            if termchat_core::fingerprint(&e.data.contacts[i].key) != fingerprint {
                return Err(MOVED.into());
            }
            f(e, i)
        })??)
    }

    fn read_file(
        &self,
        index: u32,
        fingerprint: &str,
        file: u32,
        image: bool,
    ) -> Result<Option<Vec<u8>>> {
        let Some(mut read) = self.with_contact(index, fingerprint, |e, i| {
            let Some(m) = e.file_row(i, file) else {
                return Ok(None);
            };
            if image {
                e.image_read(i, m).map(Some)
            } else {
                Ok(e.document_read(i, m).map(|(_, read)| read))
            }
        })?
        else {
            return Ok(None);
        };
        let Some(mut bytes) = read.read() else {
            return Ok(None);
        };
        let current = self.with_contact(index, fingerprint, |e, i| {
            Ok(e.file_row(i, file)
                .is_some_and(|m| read.still_current(e, i, m)))
        })?;
        Ok(current.then(|| std::mem::take(&mut *bytes)))
    }
}

/// ADR-032 amendment 1: the replies question `m` offers, while none of the
/// `later` messages of ours gave one. A question comes from them, or in
/// Notes from another device of ours.
fn answers(m: &Msg, later: &[Msg], notes: bool) -> Vec<String> {
    if m.deleted || m.file.is_some() || (m.mine && !notes) {
        return Vec::new();
    }
    let Some(replies) = termchat_engine::data::approval_answers(&m.text) else {
        return Vec::new();
    };
    let answered = later.iter().any(|x| {
        x.mine
            && replies
                .iter()
                .any(|r| x.text.trim().eq_ignore_ascii_case(r))
    });
    if answered {
        Vec::new()
    } else {
        replies.to_vec()
    }
}

/// ADR-051: the code of a secret question from the contact that no later
/// message of ours answered: `no CODE`, or our sent secret's line.
fn secret_code(m: &Msg, later: &[Msg]) -> String {
    if m.deleted || m.file.is_some() || m.mine {
        return String::new();
    }
    let Some(code) = termchat_engine::data::secret_request(&m.text) else {
        return String::new();
    };
    let no = format!("no {code}");
    let answered = later.iter().any(|x| {
        x.mine
            && (x.text.trim().eq_ignore_ascii_case(&no)
                || x.text == "secret sent"
                || termchat_engine::data::secret_answer(&x.text)
                    .is_some_and(|(c, _)| c.eq_ignore_ascii_case(&code)))
    });
    if answered { String::new() } else { code }
}

fn view_key(key: MsgKey) -> MessageKey {
    MessageKey {
        id: key.id,
        mine: key.mine,
        at: key.at,
        author: key.author.map(Vec::from),
    }
}

fn msg_key(m: &Msg) -> MessageKey {
    view_key(MsgKey::of(m))
}

/// One message for the app; `group` when it is a group's (ADR-027).
/// Rows of the messages that can be quoted, by id: built once per list, so
/// a long history is not scanned again for every answer (audit 2026-12-06b,
/// finding 10).
fn quote_rows(all: &[Msg]) -> HashMap<u64, Vec<usize>> {
    let mut rows: HashMap<u64, Vec<usize>> = HashMap::new();
    for (row, m) in all.iter().enumerate() {
        if let (Some(id), false) = (m.id, m.deleted) {
            rows.entry(id).or_default().push(row);
        }
    }
    rows
}

fn msg_view(
    m: &Msg,
    row: usize,
    all: &[Msg],
    quotes: &HashMap<u64, Vec<usize>>,
    group: Option<(&Group, &termchat_engine::data::Reactions)>,
    me: Ed25519Key,
    threads: Option<&engine::ThreadIndex>,
) -> MessageView {
    let mut counts: Vec<ReactionCount> = Vec::new();
    let mut my_reaction = m.my_reaction;
    if let (Some((_, reactions)), Some(id)) = (group, m.id) {
        let list = reactions.get(&id).map(Vec::as_slice).unwrap_or_default();
        my_reaction = list.iter().find(|(k, _)| *k == me).map(|&(_, r)| r);
        counts = termchat_engine::data::reaction_buckets(list)
            .into_iter()
            .map(|(reaction, who)| ReactionCount {
                reaction,
                count: who.len() as u32,
            })
            .collect();
    }
    let quoted = m.reply_to.and_then(|r| {
        // In a group the author bound on arrival names it (ADR-062).
        quotes
            .get(&r.id)?
            .iter()
            .map(|&row| &all[row])
            .find(|q| match group {
                Some(_) => m.quotes_in_group(q),
                None => q.mine != r.theirs,
            })
    });
    let thread_root = threads.and_then(|index| index.root(row));
    let thread_summary = thread_root
        .filter(|&root| root == row)
        .and_then(|root| threads.and_then(|index| index.summary(root)));
    MessageView {
        save_blocks: if m.file.is_none() && !m.deleted {
            termchat_engine::markdown::save_blocks(&m.text)
                .into_iter()
                .map(|b| markdown::SavedBlock {
                    name: b.name.into(),
                    label: b.label,
                    text: b.text,
                })
                .collect()
        } else {
            Vec::new()
        },
        mine: m.mine,
        author_key: m.author.map(Vec::from),
        id: m.id.filter(|_| !m.deleted),
        text: engine::clean_text(
            &m.file
                .as_ref()
                .map_or_else(|| m.text.clone(), |f| f.label()),
        ),
        at: m.at,
        system: m.status == Status::System,
        status: match &m.status {
            Status::Queued => "queued".into(),
            Status::Sending(_) => "sending".into(),
            Status::Sent => "sent".into(),
            Status::Received => "received".into(),
            Status::System => "system".into(),
            Status::Failed(why) => why.clone(),
        },
        file_name: m.file.as_ref().map(|f| engine::safe_name(&f.name)),
        file_unsaved: !m.mine && m.file.as_ref().is_some_and(|f| f.complete() && f.held()),
        file_id: m.file.as_ref().map(|f| f.id),
        file_offered: !m.mine && m.file.as_ref().is_some_and(|f| f.offered()),
        file_picture: !m.mine && m.file.as_ref().is_some_and(|f| f.viewable()),
        pointable: m.id.is_some() && !m.deleted && m.status != Status::System && m.once.is_none(),
        delivered: m.delivered,
        read: m.read,
        forwardable: m.forwardable().is_some(),
        remindable: !m.deleted && m.expires_at.is_none(),
        edited: m.edited,
        deleted: m.deleted,
        removed_by: None,
        moderator_removable: false,
        quote: m.reply_to.map(|_| {
            quoted.map_or_else(
                || "message no longer here".into(),
                |q| engine::clean_text(&q.text),
            )
        }),
        quote_markdown: quoted
            .is_some_and(|q| q.file.is_none() && q.poll.is_none() && q.status != Status::System),
        thread_replies: u32::try_from(thread_summary.map_or(0, |s| s.count)).unwrap_or(u32::MAX),
        thread_last_at: thread_summary.map_or(0, |s| s.last_at),
        thread_root: thread_root.map(|root| msg_key(&all[root])),
        in_thread: threads.is_some_and(|index| index.in_thread(row)),
        their_reaction: if group.is_some() {
            None
        } else {
            m.their_reaction
        },
        my_reaction,
        author: match (group, m.author) {
            (Some((g, _)), Some(k)) if !m.mine => {
                Some(g.display_name_of(&k).unwrap_or_else(|| "someone".into()))
            }
            _ => None,
        },
        answers: Vec::new(),
        secret_code: String::new(),
        once: !m.mine && matches!(m.once, Some(termchat_engine::data::Once::Held(_))),
        author_slot: match (group, m.author) {
            (Some(_), Some(k)) if !m.mine => Some(termchat_engine::themes::name_slot(&k) as u32),
            _ => None,
        },
        counts,
        poll: None,
        event: None,
        channel: hex(&m.channel),
    }
}

fn chat_msg_view(
    e: &Engine,
    i: usize,
    row: usize,
    quotes: &HashMap<u64, Vec<usize>>,
) -> Option<MessageView> {
    let c = e.data.contacts.get(i)?;
    let m = c.messages.get(row)?;
    let mut view = msg_view(m, row, &c.messages, quotes, None, e.me(), None);
    view.answers = answers(m, &c.messages[row + 1..], c.notes);
    view.secret_code = secret_code(m, &c.messages[row + 1..]);
    Some(view)
}

fn chat_msg_views(e: &Engine, i: usize) -> Vec<MessageView> {
    let quotes = quote_rows(&e.data.contacts[i].messages);
    (0..e.data.contacts[i].messages.len())
        .filter_map(|row| chat_msg_view(e, i, row, &quotes))
        .collect()
}

fn group_msg_view(
    e: &Engine,
    g: usize,
    row: usize,
    reactions: &termchat_engine::data::Reactions,
    threads: Option<&engine::ThreadIndex>,
    quotes: &HashMap<u64, Vec<usize>>,
) -> Option<MessageView> {
    let x = e.data.groups.get(g)?;
    let m = x.messages.get(row)?;
    let mut view = msg_view(
        m,
        row,
        &x.messages,
        quotes,
        Some((x, reactions)),
        e.me(),
        threads,
    );
    view.removed_by = m
        .removed_by
        .map(|key| x.display_name_of(&key).unwrap_or_else(|| "someone".into()));
    view.moderator_removable = e.can_mod_delete(g, row);
    view.poll = e.group_poll(g, row).map(|poll| PollView {
        author: hex(&m.author.unwrap_or_else(|| e.identity_key())),
        options: poll
            .options
            .into_iter()
            .map(|option| PollOption {
                text: option.text,
                slots: option
                    .keys
                    .iter()
                    .map(|k| termchat_engine::themes::name_slot(k) as u32)
                    .collect(),
                voters: option.voters,
                selected: option.selected,
            })
            .collect(),
        voters: u32::try_from(poll.voters).unwrap_or(u32::MAX),
        multi: poll.multi,
        closed: poll.closed,
        active: poll.active,
    });
    view.event = e.group_event(g, row).map(|event| {
        let answers = |rows: Vec<termchat_engine::data::EventAnswer>| {
            rows.into_iter()
                .map(|a| EventAnswer {
                    name: a.name,
                    slot: termchat_engine::themes::name_slot(&a.key) as u32,
                })
                .collect()
        };
        EventView {
            author: hex(&m.author.unwrap_or_else(|| e.identity_key())),
            starts_at: event.starts_at,
            duration: event.duration,
            place: event.place,
            changed: event.changed,
            cancelled: event.cancelled,
            active: event.active,
            going: answers(event.going),
            maybe: answers(event.maybe),
            cant_go: answers(event.cant_go),
            own_answer: event.own_answer,
            reminder: event.reminder,
        }
    });
    Some(view)
}

fn group_msg_views_where(
    e: &Engine,
    g: usize,
    mut keep: impl FnMut(&Msg) -> bool,
) -> Vec<MessageView> {
    let x = &e.data.groups[g];
    let reactions = x.reactions_by_message();
    let threads = e.group_threads(g);
    let quotes = quote_rows(&x.messages);
    (0..x.messages.len())
        .filter(|row| keep(&x.messages[*row]))
        .filter_map(|row| group_msg_view(e, g, row, &reactions, threads.as_ref(), &quotes))
        .collect()
}

fn group_msg_views(e: &Engine, g: usize) -> Vec<MessageView> {
    group_msg_views_where(e, g, |_| true)
}

/// Positions of full-history `rows` in the filtered view `keep` builds.
/// Search results are display positions only; mutations still use stable keys.
fn filtered_view_rows(
    messages: &[Msg],
    rows: Vec<usize>,
    mut keep: impl FnMut(&Msg) -> bool,
) -> Vec<u32> {
    let positions: std::collections::HashMap<usize, usize> = messages
        .iter()
        .enumerate()
        .filter(|(_, m)| keep(m))
        .enumerate()
        .map(|(view, (row, _))| (row, view))
        .collect();
    rows.into_iter()
        .filter_map(|row| positions.get(&row))
        .map(|row| u32::try_from(*row).unwrap_or(u32::MAX))
        .collect()
}

fn event(e: &Engine, h: Happened) -> Event {
    match h {
        Happened::Alert { key, request } => Event::Alert {
            index: e.index(&key).map(|i| i as u32),
            request,
        },
        Happened::Note(text) => Event::Note { text },
        Happened::Notice(text) => Event::Notice { text },
        Happened::Wiped(note) => Event::Wiped { note },
        Happened::WipeAnyway(why) => Event::WipeAnyway { why },
        Happened::Invite(text) => Event::Invite { text },
        Happened::GroupAlert { group, in_view } => Event::GroupAlert {
            in_view,
            index: e
                .data
                .groups
                .iter()
                .position(|g| g.id == group)
                .map(|g| g as u32),
        },
        Happened::Reminder { key, at } => Event::Reminder {
            place: e.index(&key).map(|i| Place::Chat { index: i as u32 }),
            at,
        },
        Happened::GroupReminder { group, at } => Event::Reminder {
            at,
            place: e
                .data
                .groups
                .iter()
                .position(|g| g.id == group)
                .map(|g| Place::Group { index: g as u32 }),
        },
    }
}

fn ai_view(e: &Engine, index: usize) -> Option<AiSettingsView> {
    let settings = e.ai_settings_at(index)?;
    let contact = e.data.contacts.get(index)?;
    Some(AiSettingsView {
        index: index as u32,
        name: e.name(contact),
        enabled: settings.enabled,
        base_url: settings.base_url,
        model: settings.model,
        key_stored: settings.key_stored,
        in_flight: e.ai_in_flight_at(index),
    })
}

fn view(e: &Engine, i: usize, c: &Contact) -> ContactView {
    ContactView {
        index: i as u32,
        name: e.name(c),
        fingerprint: termchat_core::fingerprint(&c.key),
        unread: u32::try_from(c.unread).unwrap_or(u32::MAX),
        verified: c.verified,
        notes: c.notes,
        ai: c.ai,
        blocked: c.blocked,
        left: c.left,
        request: e.is_request(&c.key),
        incognito: e.profile_of(c).map(|p| p.nickname.clone()),
        expires_in: c.expires_in,
        no_history: c.no_history,
        last_at: c.last_at(),
        needs_invite: e.needs_invite(c),
        rich: e.rich(i),
        mute: engine::mute_label(c.muted_until),
        pinned: c.pinned,
        icon: known_icon(c.icon.as_deref()),
        archived: c.archived,
        connecting: e.chat_connecting(&c.key),
        status: e.status_of(c).map(status_view),
        dnd_notify: c.dnd_notify && e.status_enabled(),
    }
}

/// The app's own lyrebird, for Tor bridges (ADR-015); call before setup or unlock.
#[uniffi::export]
pub fn set_transport_program(path: String) {
    engine::set_pt_program(path.into());
}

#[uniffi::export]
impl Account {
    pub fn parse_markdown(&self, text: String) -> Option<Vec<MarkdownBlock>> {
        let e = self.lock();
        Some(
            e.parse_markdown(&text)?
                .into_iter()
                .map(|block| convert_block(block, &e.data.drawable_packs))
                .collect(),
        )
    }

    /// ADR-069: as `parse_markdown`, drawing with group `group`'s pack first.
    pub fn parse_markdown_in_group(
        &self,
        group: u32,
        text: String,
    ) -> Result<Option<Vec<MarkdownBlock>>> {
        self.with_group(group, |e, g| {
            e.parse_markdown_in_group(g, &text).map(|blocks| {
                blocks
                    .into_iter()
                    .map(|block| convert_block(block, e.group_packs(g)))
                    .collect()
            })
        })
    }

    /// ADR-069: the group's pack, when one is attached and kept.
    pub fn group_pack(&self, group: u32) -> Result<Option<EmojiPackView>> {
        self.with_group(group, |e, g| e.group_pack(g).map(pack_view))
    }

    /// ADR-069: a pack was attached but is not kept for want of room.
    pub fn group_pack_not_kept(&self, group: u32) -> Result<bool> {
        self.with_group(group, |e, g| e.group_pack_not_kept(g))
    }

    /// ADR-069, rule 18: only the main admin, and only with something to do.
    pub fn group_pack_menu(&self, group: u32) -> Result<bool> {
        self.with_group(group, |e, g| e.group_pack_menu(g))
    }

    pub fn attach_group_pack(&self, group: u32, hash: String) -> Result<GroupPackAttached> {
        let hash = pack_hash(&hash)?;
        let (older, unknown) = self.with_group(group, |e, g| e.attach_group_pack(g, &hash))??;
        Ok(GroupPackAttached {
            older: older as u32,
            unknown: unknown as u32,
        })
    }

    pub fn detach_group_pack(&self, group: u32) -> Result<()> {
        Ok(self.with_group(group, |e, g| e.detach_group_pack(g))??)
    }

    /// ADR-069: copies the group's pack into our own list, once.
    pub fn add_group_pack_to_mine(&self, group: u32, hash: String) -> Result<EmojiPackInstall> {
        let hash = pack_hash(&hash)?;
        let (info, added) = self.with_group(group, |e, g| e.add_group_pack_to_mine(g, &hash))??;
        Ok(EmojiPackInstall {
            pack: pack_view(info),
            added,
        })
    }

    pub fn emoji_choices_in_group(&self, group: u32) -> Result<Vec<EmojiChoiceView>> {
        self.with_group(group, |e, g| {
            e.emoji_choices_in_group(g)
                .into_iter()
                .map(choice_view)
                .collect()
        })
    }

    pub fn emoji_sprite_in_group(
        &self,
        group: u32,
        reference: String,
    ) -> Result<Option<EmojiSpriteView>> {
        self.with_group(group, |e, g| {
            e.emoji_sprite_in_group(g, &reference)
                .map(|sprite| EmojiSpriteView { rows: sprite.rows })
        })
    }

    pub fn emoji_packs(&self) -> Vec<EmojiPackView> {
        self.lock()
            .emoji_packs()
            .into_iter()
            .map(pack_view)
            .collect()
    }

    pub fn install_emoji_pack(&self, bytes: Vec<u8>) -> Result<EmojiPackInstall> {
        let (info, added) = self.lock().install_emoji_pack(&bytes)?;
        Ok(EmojiPackInstall {
            pack: pack_view(info),
            added,
        })
    }

    pub fn delete_emoji_pack(&self, hash: String) -> Result<()> {
        let hash = pack_hash(&hash)?;
        Ok(self.lock().delete_emoji_pack(&hash)?)
    }

    pub fn emoji_pack_file(&self, hash: String) -> Result<EmojiPackFile> {
        let hash = pack_hash(&hash)?;
        let (name, data) = self.lock().emoji_pack_file(&hash)?;
        Ok(EmojiPackFile { name, data })
    }

    pub fn forward_emoji_pack(&self, hash: String, to: Place) -> Result<()> {
        let _rt = runtime().enter();
        let hash = pack_hash(&hash)?;
        let mut e = self.lock();
        match to {
            Place::Chat { index } => {
                let i = usize::try_from(index).unwrap_or(usize::MAX);
                if i >= e.data.people() {
                    return Err("no such contact".to_string().into());
                }
                Ok(e.forward_emoji_pack(&hash, i)?)
            }
            Place::Group { index } => {
                let g = usize::try_from(index).unwrap_or(usize::MAX);
                if g >= e.data.groups.len() {
                    return Err("no such group".to_string().into());
                }
                Ok(e.forward_emoji_pack_group(&hash, g)?)
            }
        }
    }

    pub fn ask_emoji_pack(&self, index: u32, pack: String, name: String) -> Result<()> {
        let _rt = runtime().enter();
        Ok(self.with(index, |e, i| e.ask_emoji_pack(i, &pack, &name))??)
    }

    /// ADR-061 §9: the first `:pack/name:` here with no installed pack.
    pub fn missing_emoji_pack(&self, text: String) -> Option<String> {
        let r = self.lock().missing_emoji_pack(&text)?;
        Some(format!("{}/{}", r.pack?, r.name))
    }

    /// ADR-061 §9: asks the author of group message `message` directly.
    pub fn ask_emoji_pack_group(
        &self,
        group: u32,
        message: MessageKey,
        pack: String,
        name: String,
    ) -> Result<()> {
        Ok(self.with_group(group, |e, g| {
            let m = row(&e.data.groups[g].messages, message)?;
            e.ask_emoji_pack_group(g, m, &pack, &name)
        })??)
    }

    pub fn emoji_choices(&self) -> Vec<EmojiChoiceView> {
        self.lock()
            .emoji_choices()
            .into_iter()
            .map(choice_view)
            .collect()
    }

    pub fn emoji_sprite(&self, reference: String) -> Option<EmojiSpriteView> {
        self.lock()
            .emoji_sprite(&reference)
            .map(|sprite| EmojiSpriteView { rows: sprite.rows })
    }

    pub fn nickname(&self) -> String {
        self.lock().data.nickname.clone()
    }

    pub fn fingerprint(&self) -> String {
        termchat_core::fingerprint(&self.lock().me())
    }

    pub fn tor(&self) -> bool {
        self.lock().data.tor
    }

    /// Switches Tor on or off and reconnects; returns what to tell the user.
    pub fn toggle_tor(&self) -> String {
        let _rt = runtime().enter();
        self.lock().toggle_tor()
    }

    /// The app on screen again (ADR-012).
    pub fn reconnect(&self) {
        self.lock().reconnect();
    }

    pub fn connected(&self) -> bool {
        self.lock().connected
    }

    /// No reminder needed: backed up, or a linked device, which needs none (ADR-028).
    pub fn backed_up(&self) -> bool {
        !self.lock().needs_backup()
    }

    /// A newer termchat the relay runs (ADR-010).
    pub fn update(&self) -> Option<String> {
        self.lock().update.clone()
    }

    /// One-time: a new code on every call (ADR-013).
    /// `Err` until the invite queue exists, right after the first connect.
    pub fn invite(&self) -> Result<String> {
        Ok(self.lock().invite()?)
    }

    /// Reusable; `renew` replaces it and stops the old one.
    pub fn public_invite(&self, renew: bool) -> Result<String> {
        Ok(self.lock().public_invite(renew)?)
    }

    /// How many unused one-time invites stopped working.
    pub fn revoke_invites(&self) -> u32 {
        u32::try_from(self.lock().revoke_invites()).unwrap_or(u32::MAX)
    }

    /// Requests without an invite code are dropped.
    /// One connection for all contacts instead of one per contact (ADR-023).
    pub fn shared_link(&self) -> bool {
        self.lock().data.shared_link
    }

    pub fn set_shared_link(&self, on: bool) -> Result<String> {
        let _rt = runtime().enter();
        Ok(self.lock().set_shared_link(on)?)
    }

    /// The open chat connects at once instead of waiting out its spread (ADR-038).
    pub fn hurry_open(&self) -> bool {
        self.lock().data.hurry_open
    }

    pub fn set_hurry_open(&self, on: bool) {
        let _rt = runtime().enter();
        self.lock().set_hurry_open(on);
    }

    /// ADR-041: send delivery receipts; send read receipts and show theirs.
    /// The app keeps both with its other settings.
    pub fn set_receipts(&self, delivered: bool, read: bool) {
        let mut e = self.lock();
        (e.receipts, e.read_receipts) = (delivered, read);
    }

    /// ADR-068: statuses, off by default. Off clears ours for everyone it
    /// went to and forgets the contacts'. The app keeps it with its settings.
    pub fn status_enabled(&self) -> bool {
        self.lock().status_enabled()
    }

    pub fn set_status_enabled(&self, on: bool) {
        let _rt = runtime().enter();
        self.lock().set_status_enabled(on);
    }

    /// ADR-068: ours as shown; `None` with none set, ended, or off.
    pub fn my_status(&self) -> Option<StatusView> {
        self.lock().my_status().map(status_view)
    }

    /// ADR-068: our notifications are quiet now.
    pub fn do_not_disturb(&self) -> bool {
        self.lock().dnd()
    }

    /// ADR-068: an empty text is none; `until` in Unix seconds.
    pub fn set_my_status(&self, dnd: bool, text: Option<String>, until: Option<u64>) -> Result<()> {
        let _rt = runtime().enter();
        Ok(self.lock().set_my_status(dnd, text.as_deref(), until)?)
    }

    pub fn clear_my_status(&self) -> Result<()> {
        let _rt = runtime().enter();
        Ok(self.lock().clear_my_status()?)
    }

    pub fn status_durations(&self) -> Vec<StatusDuration> {
        engine::STATUS_DURATIONS
            .iter()
            .map(|(label, seconds)| StatusDuration {
                label: (*label).into(),
                seconds: *seconds,
            })
            .collect()
    }

    /// ADR-068: this contact notifies through "do not disturb".
    pub fn set_dnd_notify(&self, index: u32, on: bool) -> Result<()> {
        self.with(index, |e, i| e.set_dnd_notify(i, on))
    }

    /// In a stable order: an index stays valid until a contact is deleted.
    /// The app sorts by `last_at` for display.
    pub fn contacts(&self) -> Vec<ContactView> {
        let e = self.lock();
        // Our own devices (ADR-028) come after the people, never shown.
        e.data
            .contacts
            .iter()
            .take(e.data.people())
            .enumerate()
            .map(|(i, c)| view(&e, i, c))
            .collect()
    }

    /// ADR-059: the local AI provider settings; the key itself never leaves the engine.
    pub fn ai_contacts(&self) -> Vec<AiSettingsView> {
        let e = self.lock();
        e.ai_contacts()
            .iter()
            .filter_map(|(i, _)| ai_view(&e, *i))
            .collect()
    }

    pub fn ai_settings(&self, index: u32) -> Option<AiSettingsView> {
        let e = self.lock();
        ai_view(&e, usize::try_from(index).unwrap_or(usize::MAX))
    }

    pub fn ai_preset_url(&self, preset: AiPreset) -> String {
        EngineAiPreset::from(preset).base_url().into()
    }

    pub fn add_ai(&self, base_url: String, model: String) -> Result<u32> {
        let _rt = runtime().enter();
        Ok(self.lock().add_ai(&base_url, &model)? as u32)
    }

    /// `true`: another provider, its key removed and memory cleared (ADR-059 amendment 3).
    pub fn edit_ai(&self, index: u32, base_url: String, model: String) -> Result<bool> {
        let index = usize::try_from(index).unwrap_or(usize::MAX);
        Ok(self.lock().edit_ai(index, &base_url, &model)?)
    }

    pub fn set_ai_enabled(&self, index: u32, enabled: bool) -> Result<()> {
        let _rt = runtime().enter();
        let index = usize::try_from(index).unwrap_or(usize::MAX);
        Ok(self.lock().set_ai_enabled_at(index, enabled)?)
    }

    pub fn replace_ai_key(&self, index: u32, key: String) -> Result<()> {
        let index = usize::try_from(index).unwrap_or(usize::MAX);
        Ok(self.lock().replace_ai_key_at(index, key)?)
    }

    pub fn remove_ai_key(&self, index: u32) -> Result<()> {
        let index = usize::try_from(index).unwrap_or(usize::MAX);
        Ok(self.lock().remove_ai_key_at(index)?)
    }

    pub fn clear_ai_memory(&self, index: u32) -> Result<()> {
        let index = usize::try_from(index).unwrap_or(usize::MAX);
        Ok(self.lock().clear_ai_memory_at(index)?)
    }

    pub fn delete_ai(&self, index: u32) -> Result<()> {
        let index = usize::try_from(index).unwrap_or(usize::MAX);
        Ok(self.lock().delete_ai_at(index)?)
    }

    /// ADR-028: this device links others (it is the main one, or alone).
    pub fn is_primary(&self) -> bool {
        self.lock().is_primary()
    }

    /// A new device, with nobody on it yet, may ask to be linked.
    pub fn can_link(&self) -> bool {
        let e = self.lock();
        e.is_primary() && e.data.devices.is_none() && e.data.people() == 0
    }

    /// The primary removed this device: it reads and sends nothing more.
    pub fn removed(&self) -> bool {
        self.lock().removed()
    }

    pub fn link_code(&self) -> Result<String> {
        Ok(self.lock().link_code()?)
    }

    /// The device waiting for the fingerprint check, by index (for
    /// `confirm_link` and `cancel_link`).
    pub fn pending_link(&self) -> Option<u32> {
        self.lock().pending_link().map(|i| i as u32)
    }

    /// The new device cannot show the fingerprint yet (ADR-028).
    pub fn link_waiting(&self, device: u32) -> bool {
        self.lock().link_waiting(device as usize)
    }

    pub fn link_fingerprint(&self) -> String {
        self.lock().link_fingerprint()
    }

    pub fn add_device(&self, code: String) -> Result<u32> {
        let _rt = runtime().enter();
        Ok(self.lock().add_device(&code)? as u32)
    }

    pub fn confirm_link(&self, device: u32) {
        let _rt = runtime().enter();
        self.lock().confirm_link(device as usize);
    }

    pub fn cancel_link(&self, device: u32) {
        let _rt = runtime().enter();
        let mut e = self.lock();
        let i = device as usize;
        if e.data.contacts.get(i).is_some_and(|c| c.own) {
            e.delete(i);
        }
    }

    pub fn devices(&self) -> Vec<DeviceView> {
        let e = self.lock();
        let me = e.me();
        e.device_rows()
            .into_iter()
            .enumerate()
            .map(|(n, (k, label))| DeviceView {
                label,
                fingerprint: termchat_core::fingerprint(&k),
                main: n == 0,
                me: k == me,
            })
            .collect()
    }

    /// Device `row` of `devices()`.
    pub fn remove_device(&self, row: u32) -> Result<()> {
        let _rt = runtime().enter();
        let mut e = self.lock();
        let key = e.device_rows().get(row as usize).map(|(k, _)| *k);
        Ok(e.remove_device(&key.ok_or_else(|| String::from("no such device"))?)?)
    }

    pub fn set_device_label(&self, row: u32, label: String) -> Result<()> {
        let _rt = runtime().enter();
        let mut e = self.lock();
        let key = e.device_rows().get(row as usize).map(|(k, _)| *k);
        Ok(e.set_device_label(&key.ok_or_else(|| String::from("no such device"))?, &label)?)
    }

    pub fn messages(&self, index: u32) -> Result<Vec<MessageView>> {
        self.with(index, |e, i| chat_msg_views(e, i))
    }

    /// Groups in a stable order, like `contacts()`.
    pub fn groups(&self) -> Vec<GroupView> {
        let e = self.lock();
        e.data
            .groups
            .iter()
            .enumerate()
            .map(|(g, x)| GroupView {
                index: g as u32,
                id: hex(&x.id),
                name: engine::clean(x.name()),
                members: x.members().len() as u32,
                unread: u32::try_from(x.unread).unwrap_or(u32::MAX),
                admin: x.is_admin(),
                main_admin: x.is_admin() && x.main_admin() == Some(e.me()),
                moderator: x.moderator_keys().contains(&e.me()),
                leave_note: x.leave_note(e.me()),
                left: x.left,
                expires_in: x.timer(),
                last_at: x.messages.last().map_or(0, |m| m.at),
                mute: engine::mute_label(x.muted_until),
                icon: known_icon(x.icon.as_deref()),
                own_muted_until: e.group_own_muted_until(g),
                connecting: e.group_connecting(g),
            })
            .collect()
    }

    pub fn group_messages(&self, group: u32) -> Result<Vec<MessageView>> {
        self.with_group(group, |e, g| group_msg_views(e, g))
    }

    /// ADR-074: active channels first, then former channels with rows left.
    pub fn group_channels(&self, group: u32) -> Result<Vec<ChannelView>> {
        self.with_group(group, |e, g| {
            e.group_channel_infos(g)
                .unwrap_or_default()
                .into_iter()
                .chain(e.former_channel_infos(g).unwrap_or_default())
                .map(|c| channel_view(e, g, c))
                .collect()
        })
    }

    /// ADR-074: whether this device may write the channel register. This is
    /// deliberately separate from `GroupView.main_admin`: unlike token-based
    /// group administration, every device of the main admin may write it.
    pub fn can_edit_group_channels(&self, group: u32) -> Result<bool> {
        self.with_group(group, |e, g| e.can_edit_channels(g))
    }

    /// ADR-074 I16: `channel`'s rules for the main admin's form.
    pub fn channel_rules(&self, group: u32, channel: String) -> Result<ChannelRulesView> {
        let channel = channel_key(&channel)?;
        self.with_group(group, |e, g| {
            let rules = e.data.groups[g].shown_rules(&channel);
            let (older, unknown) = e.rules_older_members(g);
            ChannelRulesView {
                slow: rules.map_or(0, |r| r.slow),
                speakers: rules.map_or_else(Vec::new, |r| {
                    r.speakers.iter().map(termchat_core::fingerprint).collect()
                }),
                choices: e
                    .speaker_choices(g, channel)
                    .iter()
                    .map(termchat_core::fingerprint)
                    .collect(),
                older: u32::try_from(older).unwrap_or(u32::MAX),
                unknown: u32::try_from(unknown).unwrap_or(u32::MAX),
            }
        })
    }

    /// ADR-074 I16: the main admin sets `channel`'s slow mode and speakers,
    /// given by fingerprint.
    pub fn set_channel_rules(
        &self,
        group: u32,
        channel: String,
        slow: u16,
        speakers: Vec<String>,
    ) -> Result<()> {
        let channel = channel_key(&channel)?;
        Ok(self.with_group(group, |e, g| {
            let speakers = speakers
                .iter()
                .map(|f| member_key(e, g, f))
                .collect::<std::result::Result<Vec<_>, _>>()?;
            e.set_channel_rules(g, channel, slow, speakers)
        })??)
    }

    /// ADR-074: creates a custom channel; its id in the hex form views use.
    pub fn create_group_channel(
        &self,
        group: u32,
        name: String,
        admins_only: bool,
    ) -> Result<String> {
        Ok(self.with_group(group, |e, g| {
            e.create_channel(g, &name, admins_only).map(|id| hex(&id))
        })??)
    }

    pub fn rename_group_channel(
        &self,
        group: u32,
        channel: String,
        name: String,
        admins_only: bool,
    ) -> Result<()> {
        let channel = channel_key(&channel)?;
        Ok(self.with_group(group, |e, g| {
            e.update_channel(g, channel, &name, Some(admins_only))
        })??)
    }

    pub fn remove_group_channel(&self, group: u32, channel: String) -> Result<()> {
        let channel = channel_key(&channel)?;
        Ok(self.with_group(group, |e, g| e.remove_group_channel(g, channel))??)
    }

    /// Moves `channel` to zero-based `position` among the custom channels.
    pub fn move_group_channel(&self, group: u32, channel: String, position: u32) -> Result<()> {
        let channel = channel_key(&channel)?;
        Ok(self.with_group(group, |e, g| {
            e.move_group_channel(g, channel, position as usize)
        })??)
    }

    /// Rows of exactly one channel, oldest first.
    pub fn group_channel_messages(&self, group: u32, channel: String) -> Result<Vec<MessageView>> {
        let channel = channel_key(&channel)?;
        Ok(self.with_group(group, |e, g| {
            if !e.data.groups[g].channel_known(&channel) {
                return Err(String::from("no such channel"));
            }
            Ok(group_msg_views_where(e, g, |m| m.channel == channel))
        })??)
    }

    /// Rows of every former channel together, oldest first; each view carries
    /// its channel id, so the app can group them without trusting names.
    pub fn former_group_messages(&self, group: u32) -> Result<Vec<MessageView>> {
        self.with_group(group, |e, g| {
            let active: Vec<_> = e.data.groups[g]
                .channels
                .as_ref()
                .map(|w| w.channels.iter().map(|c| c.id).collect())
                .unwrap_or_default();
            group_msg_views_where(e, g, |m| {
                m.channel != termchat_core::proto::GENERAL_CHANNEL && !active.contains(&m.channel)
            })
        })
    }

    /// ADR-074: rows matching `query` in one channel, oldest first. Each
    /// number is a position in `group_channel_messages` for that channel.
    pub fn search_group_channel_rows(
        &self,
        group: u32,
        channel: String,
        query: String,
    ) -> Result<Vec<u32>> {
        let channel = channel_key(&channel)?;
        Ok(self.with_group(group, |e, g| {
            if !e.data.groups[g].channel_known(&channel) {
                return Err(String::from("no such channel"));
            }
            let rows = engine::search_channel_rows(&e.data.groups[g].messages, channel, &query);
            Ok::<_, String>(filtered_view_rows(&e.data.groups[g].messages, rows, |m| {
                m.channel == channel
            }))
        })??)
    }

    /// Rows matching `query` in the shared former-channel view. Each number
    /// is a position in `former_group_messages`.
    pub fn search_former_group_rows(&self, group: u32, query: String) -> Result<Vec<u32>> {
        Ok(self.with_group(group, |e, g| {
            let active: Vec<_> = e.data.groups[g]
                .channels
                .as_ref()
                .map(|w| w.channels.iter().map(|c| c.id).collect())
                .unwrap_or_default();
            let keep = |m: &Msg| {
                m.channel != termchat_core::proto::GENERAL_CHANNEL && !active.contains(&m.channel)
            };
            let rows = engine::search_rows(&e.data.groups[g].messages, &query)
                .into_iter()
                .filter(|row| keep(&e.data.groups[g].messages[*row]))
                .collect();
            Ok::<_, String>(filtered_view_rows(&e.data.groups[g].messages, rows, keep))
        })??)
    }

    /// ADR-071: rows matching `query` in one contact's visible history,
    /// oldest first. The per-chat filter is transient, not an identity.
    pub fn search_rows(&self, index: u32, query: String) -> Result<Vec<u32>> {
        self.with(index, |e, i| {
            engine::search_rows(&e.data.contacts[i].messages, &query)
        })
        .map(|rows| rows.into_iter().map(|row| row as u32).collect())
    }

    /// ADR-071: a newest-first snapshot of the unlocked in-memory history.
    pub fn search_all(&self, query: String, limit: u32) -> Vec<SearchHitView> {
        self.lock()
            .search_all(&query, limit as usize)
            .into_iter()
            .map(search_hit_view)
            .collect()
    }

    /// ADR-071: resolve a hit again when it is chosen. Its conversation id
    /// and message key are stable; its snapshot row is only a hint.
    pub fn find_message(&self, hit: SearchHitView) -> Result<MessageTargetView> {
        let key = engine_key(&hit.key)?;
        let hint = usize::try_from(hit.row).unwrap_or(usize::MAX);
        let e = self.lock();
        let gone = || String::from("the message is gone");
        match hit.chat {
            SearchHitChat::Contact { fingerprint } => {
                let i = e
                    .data
                    .contacts
                    .iter()
                    .take(e.data.people())
                    .position(|c| termchat_core::fingerprint(&c.key) == fingerprint)
                    .ok_or_else(gone)?;
                let place = Place::Chat { index: i as u32 };
                message_target(&e.data.contacts[i].messages, None, &key, hint, place)
                    .ok_or_else(gone)
                    .map_err(Into::into)
            }
            SearchHitChat::Group { id } => {
                let g = e
                    .data
                    .groups
                    .iter()
                    .position(|g| hex(&g.id) == id)
                    .ok_or_else(gone)?;
                let threads = e.group_threads(g);
                let place = Place::Group { index: g as u32 };
                message_target(
                    &e.data.groups[g].messages,
                    threads.as_ref(),
                    &key,
                    hint,
                    place,
                )
                .ok_or_else(gone)
                .map_err(Into::into)
            }
        }
    }

    pub fn group_thread_messages(&self, group: u32, msg: MessageKey) -> Result<Vec<MessageView>> {
        Ok(self.with_group(group, |e, g| {
            let row = row(&e.data.groups[g].messages, msg)?;
            let threads = e.group_threads(g).ok_or("no thread here")?;
            let rows = threads.rows(row, &e.data.groups[g].messages);
            let reactions = e.data.groups[g].reactions_by_message();
            let quotes = quote_rows(&e.data.groups[g].messages);
            Ok::<Vec<MessageView>, String>(
                rows.into_iter()
                    .filter_map(|row| {
                        group_msg_view(e, g, row, &reactions, Some(&threads), &quotes)
                    })
                    .collect(),
            )
        })??)
    }

    pub fn reply_group_in_thread(&self, group: u32, msg: MessageKey, text: String) -> Result<()> {
        Ok(self.with_group(group, |e, g| {
            let m = row(&e.data.groups[g].messages, msg)?;
            e.reply_group_in_thread(g, m, &text)
        })??)
    }

    pub fn group_members(&self, group: u32) -> Result<Vec<MemberView>> {
        self.with_group(group, |e, g| {
            let x = &e.data.groups[g];
            let admins = x.admin_keys();
            let moderators = x.moderator_keys();
            let at = engine::now();
            x.members()
                .iter()
                .map(|m| MemberView {
                    labels: x.labels_of(&m.ed25519).map(str::to_owned).collect(),
                    name: x
                        .display_name_of(&m.ed25519)
                        .unwrap_or_else(|| "someone".into()),
                    icon: x.icon_of(&m.ed25519),
                    fingerprint: termchat_core::fingerprint(&m.ed25519),
                    admin: admins.contains(&m.ed25519),
                    main_admin: admins.first() == Some(&m.ed25519),
                    moderator: moderators.contains(&m.ed25519),
                    muted_until: x
                        .mute_of(&m.ed25519)
                        .and_then(|write| write.until)
                        .filter(|end| *end > at),
                    me: m.ed25519 == e.me(),
                })
                .collect()
        })
    }

    pub fn group_invites(&self) -> Vec<GroupInviteView> {
        let e = self.lock();
        e.data
            .group_invites
            .iter()
            .enumerate()
            .filter_map(|(n, inv)| {
                Some(GroupInviteView {
                    index: n as u32,
                    from: e.index(&inv.from)? as u32,
                    name: engine::clean(&inv.roster.name),
                })
            })
            .collect()
    }

    pub fn invitable(&self, group: u32) -> Result<Vec<InvitableView>> {
        self.with_group(group, |e, g| {
            let x = &e.data.groups[g];
            e.invitable(g)
                .into_iter()
                .map(|i| {
                    let c = &e.data.contacts[i];
                    InvitableView {
                        index: i as u32,
                        name: e.name(c),
                        invited: x.asking.contains(&c.key)
                            || x.invited.iter().any(|(k, _)| *k == c.key),
                    }
                })
                .collect()
        })
    }

    /// Its index; the name is checked by the engine.
    pub fn create_group(&self, name: String) -> Result<u32> {
        let _rt = runtime().enter();
        Ok(self.lock().create_group(&name)? as u32)
    }

    pub fn invite_to_group(&self, group: u32, contact: u32) -> Result<()> {
        Ok(self.with_group(group, |e, g| e.invite_to_group(g, contact as usize))??)
    }

    /// Joins with invite `invite`; the group's index.
    pub fn accept_group(&self, invite: u32) -> Result<u32> {
        let _rt = runtime().enter();
        Ok(self.lock().accept_group(invite as usize)? as u32)
    }

    pub fn decline_group(&self, invite: u32) {
        self.lock().decline_group(invite as usize);
    }

    pub fn send_group(&self, group: u32, text: String) -> Result<()> {
        Ok(self.with_group(group, |e, g| e.send_group(g, &text))??)
    }

    /// ADR-074: `text` in one channel. It is never silently moved to `#general`.
    pub fn send_group_in_channel(&self, group: u32, channel: String, text: String) -> Result<()> {
        let channel = channel_key(&channel)?;
        Ok(self.with_group(group, |e, g| e.send_group_in_channel(g, channel, &text))??)
    }

    pub fn poll(
        &self,
        group: String,
        question: String,
        options: Vec<String>,
        multi: bool,
    ) -> Result<()> {
        self.with_group_id(&group, |e, g| {
            e.poll(g, &question, options, multi).map(|_| ())
        })
    }

    pub fn toggle_poll_option(
        &self,
        group: String,
        author: String,
        id: u64,
        choice: u8,
    ) -> Result<()> {
        self.with_poll(&group, &author, id, |e, g, m| {
            e.toggle_poll_option(g, m, choice)
        })
    }

    pub fn close_poll(&self, group: String, author: String, id: u64) -> Result<()> {
        self.with_poll(&group, &author, id, Engine::close_poll)
    }

    /// ADR-074: a poll in one channel.
    pub fn poll_in_channel(
        &self,
        group: String,
        channel: String,
        question: String,
        options: Vec<String>,
        multi: bool,
    ) -> Result<()> {
        let channel = channel_key(&channel)?;
        self.with_group_id(&group, |e, g| {
            e.poll_in_channel(g, channel, &question, options, multi)
                .map(|_| ())
        })
    }

    pub fn event(
        &self,
        group: String,
        title: String,
        starts_at: u64,
        duration: Option<u32>,
        place: Option<String>,
    ) -> Result<()> {
        self.with_group_id(&group, |e, g| {
            e.event(g, &title, starts_at, duration, place).map(|_| ())
        })
    }

    /// ADR-074: an event in one channel.
    pub fn event_in_channel(
        &self,
        group: String,
        channel: String,
        title: String,
        starts_at: u64,
        duration: Option<u32>,
        place: Option<String>,
    ) -> Result<()> {
        let channel = channel_key(&channel)?;
        self.with_group_id(&group, |e, g| {
            e.event_in_channel(g, channel, &title, starts_at, duration, place)
                .map(|_| ())
        })
    }

    pub fn answer_event(&self, group: String, author: String, id: u64, answer: u8) -> Result<()> {
        self.with_event(&group, &author, id, |e, g, m| e.answer_event(g, m, answer))
    }

    pub fn change_event(
        &self,
        group: String,
        author: String,
        id: u64,
        starts_at: u64,
        duration: Option<u32>,
    ) -> Result<()> {
        self.with_event(&group, &author, id, |e, g, m| {
            e.change_event(g, m, starts_at, duration)
        })
    }

    pub fn cancel_event(&self, group: String, author: String, id: u64) -> Result<()> {
        self.with_event(&group, &author, id, |e, g, m| e.cancel_event(g, m))
    }

    pub fn remind_event(&self, group: String, author: String, id: u64, offset: u64) -> Result<()> {
        self.with_event(&group, &author, id, |e, g, m| e.remind_event(g, m, offset))
    }

    /// Queues a document of at most 1 MiB into a group (ADR-027 amendment).
    /// `id`: the group's `GroupView::id` when the send began; a group that
    /// moved to another index meanwhile is refused, never another one hit.
    pub fn send_group_file(
        &self,
        group: u32,
        id: String,
        name: String,
        bytes: Vec<u8>,
    ) -> Result<()> {
        Ok(self.with_group(group, |e, g| {
            let now: String = e.data.groups[g]
                .id
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            match now == id {
                true => e.send_group_file(g, &name, bytes),
                false => Err(MOVED.into()),
            }
        })??)
    }

    /// As `send_group_file`, into one channel (ADR-074).
    pub fn send_group_file_in_channel(
        &self,
        group: u32,
        id: String,
        channel: String,
        name: String,
        bytes: Vec<u8>,
    ) -> Result<()> {
        let channel = channel_key(&channel)?;
        Ok(self.with_group(group, |e, g| {
            let now: String = e.data.groups[g]
                .id
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            match now == id {
                true => e.send_group_file_in_channel(g, channel, &name, bytes),
                false => Err(MOVED.into()),
            }
        })??)
    }

    /// ADR-044: the bytes of received group image `file` (its id). Android
    /// decodes them in its isolated decoder process, never in this one.
    pub fn group_image_bytes(&self, group: u32, file: u32) -> Result<Vec<u8>> {
        Ok(self.with_group(group, |e, g| {
            e.group_image_bytes(
                g,
                e.group_file_row(g, file).ok_or_else(|| GONE.to_string())?,
            )
        })??)
    }

    /// The bytes of received group document `file` (its id), for "Save as".
    pub fn group_file_bytes(&self, group: u32, file: u32) -> Result<Option<Vec<u8>>> {
        self.with_group(group, |e, g| {
            let m = e.group_file_row(g, file)?;
            e.group_file_bytes(g, m).map(|(_, b)| b)
        })
    }

    /// Forgets the bytes of received group document `file` (its id).
    pub fn forget_group_file(&self, group: u32, file: u32) -> Result<()> {
        self.with_group(group, |e, g| {
            if let Some(m) = e.group_file_row(g, file) {
                e.discard_group_file(g, m);
            }
        })
    }

    pub fn reply_group(&self, group: u32, msg: MessageKey, text: String) -> Result<()> {
        Ok(self.with_group(group, |e, g| {
            let m = row(&e.data.groups[g].messages, msg)?;
            e.reply_group(g, m, &text)
        })??)
    }

    pub fn edit_group_message(&self, group: u32, msg: MessageKey, text: String) -> Result<()> {
        Ok(self.with_group(group, |e, g| {
            let m = row(&e.data.groups[g].messages, msg)?;
            e.edit_group_message(g, m, &text)
        })??)
    }

    pub fn delete_group_message(&self, group: u32, msg: MessageKey) -> Result<()> {
        Ok(self.with_group(group, |e, g| {
            let m = row(&e.data.groups[g].messages, msg)?;
            e.delete_group_message(g, m)
        })??)
    }

    /// ADR-042, amendment 5: remove another member's text or poll for the
    /// members who accept the removal.
    pub fn moderator_delete_group_message(&self, group: u32, msg: MessageKey) -> Result<()> {
        Ok(self.with_group(group, |e, g| {
            let m = row(&e.data.groups[g].messages, msg)?;
            e.mod_delete_message(g, m)
        })??)
    }

    /// By key, looked up under the lock: rows move as older ones expire.
    pub fn react_group(&self, group: u32, msg: MessageKey, reaction: Option<u8>) -> Result<()> {
        Ok(self.with_group(group, |e, g| {
            let m = row(&e.data.groups[g].messages, msg)?;
            e.react_group(g, m, reaction)
        })??)
    }

    /// ADR-064: the group's pinned message for the bar, if any shows.
    pub fn group_pinned(&self, group: u32) -> Result<Option<PinView>> {
        self.with_group(group, |e, g| {
            pin_view(&e.data.groups[g].messages, e.data.groups[g].pin)
        })
    }

    /// ADR-065: the group's local moderation log, newest first.
    pub fn group_modlog(&self, group: u32) -> Result<Vec<ModLogRow>> {
        self.with_group(group, |e, g| {
            e.group_modlog(g)
                .into_iter()
                .map(|row| ModLogRow {
                    at: row.at,
                    actor: row.actor,
                    action: row.action,
                    subject: row.subject,
                    uncertain: row.uncertain,
                })
                .collect()
        })
    }

    /// ADR-064: we are the main admin and in the group.
    pub fn can_pin_group(&self, group: u32) -> Result<bool> {
        self.with_group(group, |e, g| e.can_pin_group(g))
    }

    /// ADR-064: a pin target exists, even while the bar hides: offer Unpin.
    pub fn group_has_pin(&self, group: u32) -> Result<bool> {
        self.with_group(group, |e, g| e.group_has_pin(g))
    }

    pub fn pin_group_message(&self, group: u32, msg: MessageKey) -> Result<()> {
        Ok(self.with_group(group, |e, g| {
            let m = row(&e.data.groups[g].messages, msg)?;
            e.pin_group_message(g, m)
        })??)
    }

    pub fn unpin_group(&self, group: u32) -> Result<()> {
        Ok(self.with_group(group, |e, g| e.unpin_group(g))??)
    }

    /// The admin moves the group's timer on: off, 5m, 1h, 1d, 1w.
    pub fn next_group_timer(&self, group: u32) -> Result<Option<u32>> {
        Ok(self.with_group(group, |e, g| e.cycle_group_timer(g))??)
    }

    /// The admin removes the member with this fingerprint.
    pub fn remove_from_group(&self, group: u32, fingerprint: String) -> Result<()> {
        Ok(self.with_group(group, |e, g| {
            let who = member_key(e, g, &fingerprint)?;
            e.remove_from_group(g, &who)
        })??)
    }

    /// ADR-078: a one-time code into the group, or why not (the main
    /// admin's primary device alone).
    pub fn issue_group_code(&self, group: u32) -> Result<String> {
        Ok(self.with_group(group, |e, g| e.issue_group_code(g))??)
    }

    /// ADR-078: the group's live code, for the menu that shows it.
    pub fn group_join_code(&self, group: u32) -> Result<Option<GroupCodeView>> {
        self.with_group(group, |e, g| {
            e.group_join_code(g)
                .map(|(text, expires_at)| GroupCodeView { text, expires_at })
        })
    }

    /// ADR-078: revokes the group's live code; `false` if there was none.
    pub fn revoke_group_code(&self, group: u32) -> Result<bool> {
        self.with_group(group, |e, g| e.revoke_group_code(g))
    }

    /// ADR-078: the issuer's fingerprint of a pasted group code, for the
    /// consent screen before joining; `None` when it does not parse.
    pub fn group_code_issuer(&self, text: String) -> Option<String> {
        termchat_core::proto::GroupCode::decode(&text)
            .ok()
            .map(|c| termchat_core::fingerprint(&c.identity.ed25519))
    }

    /// ADR-078: asks to join with the pasted code; the nickname is what the
    /// group will know us by. One join at a time, the primary device alone.
    pub fn join_group_with_code(&self, text: String, nickname: String) -> Result<()> {
        let _rt = runtime().enter();
        Ok(self.lock().join_group_with_code(&text, &nickname)?)
    }

    /// ADR-078: a join is in flight, for the status line.
    pub fn joining_group(&self) -> bool {
        self.lock().joining_group().is_some()
    }

    /// ADR-078: drops the join in flight.
    pub fn cancel_group_join(&self) {
        let _rt = runtime().enter();
        self.lock().cancel_group_join();
    }

    /// ADR-078: blocks member `fingerprint` in every group here, or lifts it.
    pub fn block_in_group(&self, group: u32, fingerprint: String, on: bool) -> Result<()> {
        Ok(self.with_group(group, |e, g| {
            member_key(e, g, &fingerprint).map(|who| e.block_in_group(who, on))
        })??)
    }

    /// ADR-078: whether member `fingerprint` is blocked here.
    pub fn blocked_in_group(&self, group: u32, fingerprint: String) -> Result<bool> {
        Ok(self.with_group(group, |e, g| {
            member_key(e, g, &fingerprint).map(|who| e.blocked_in_group(&who))
        })??)
    }

    /// ADR-078: sends `text` (shown first, with where it goes) to the group's
    /// relay and blocks the author here either way.
    pub fn report_in_group(&self, group: u32, fingerprint: String, text: String) -> Result<()> {
        Ok(self.with_group(group, |e, g| {
            member_key(e, g, &fingerprint).map(|who| e.report_in_group(g, who, text))
        })??)
    }

    /// ADR-042: the main admin makes member `fingerprint` an admin.
    pub fn make_admin(&self, group: u32, fingerprint: String) -> Result<()> {
        Ok(self.with_group(group, |e, g| {
            let who = member_key(e, g, &fingerprint)?;
            e.make_admin(g, &who)
        })??)
    }

    /// ADR-042: the main admin takes the role from helper `fingerprint`.
    pub fn remove_admin(&self, group: u32, fingerprint: String) -> Result<()> {
        Ok(self.with_group(group, |e, g| {
            let who = member_key(e, g, &fingerprint)?;
            e.remove_admin(g, &who)
        })??)
    }

    /// ADR-042, amendment 5: the main admin makes member `fingerprint` a moderator.
    pub fn make_moderator(&self, group: u32, fingerprint: String) -> Result<()> {
        Ok(self.with_group(group, |e, g| {
            let who = member_key(e, g, &fingerprint)?;
            e.make_moderator(g, &who)
        })??)
    }

    /// ADR-042, amendment 5: the main admin takes the moderator role back.
    pub fn remove_moderator(&self, group: u32, fingerprint: String) -> Result<()> {
        Ok(self.with_group(group, |e, g| {
            let who = member_key(e, g, &fingerprint)?;
            e.remove_moderator(g, &who)
        })??)
    }

    pub fn can_edit_labels(&self, group: u32) -> Result<bool> {
        self.with_group(group, |e, g| e.can_edit_labels(g))
    }

    pub fn set_member_labels(&self, group: u32, fingerprint: String, input: String) -> Result<()> {
        Ok(self.with_group(group, |e, g| {
            let who = member_key(e, g, &fingerprint)?;
            e.set_member_labels(g, &who, &input)
        })??)
    }

    /// ADR-042, amendment 5: the local user may mute this member now.
    pub fn can_mute_member(&self, group: u32, fingerprint: String) -> Result<bool> {
        self.with_group(group, |e, g| {
            member_key(e, g, &fingerprint).is_ok_and(|who| e.can_mute_member(g, &who))
        })
    }

    /// ADR-042, amendment 5: mute for exactly 1 hour, 1 day or 7 days.
    pub fn mute_member(&self, group: u32, fingerprint: String, seconds: u64) -> Result<()> {
        Ok(self.with_group(group, |e, g| {
            let who = member_key(e, g, &fingerprint)?;
            e.mute_member(g, &who, seconds)
        })??)
    }

    /// ADR-042, amendment 5: lift the member's current timeout.
    pub fn unmute_member(&self, group: u32, fingerprint: String) -> Result<()> {
        Ok(self.with_group(group, |e, g| {
            let who = member_key(e, g, &fingerprint)?;
            e.unmute_member(g, &who)
        })??)
    }

    /// ADR-042: a helper leaves the role.
    pub fn step_down(&self, group: u32) -> Result<()> {
        Ok(self.with_group(group, |e, g| e.step_down(g))??)
    }

    /// ADR-042: the main admin hands the group to `fingerprint`; `leave`: and leaves.
    pub fn hand_over_group(&self, group: u32, fingerprint: String, leave: bool) -> Result<()> {
        Ok(self.with_group(group, |e, g| {
            let who = member_key(e, g, &fingerprint)?;
            e.hand_over_group(g, &who, leave)
        })??)
    }

    pub fn leave_group(&self, group: u32) -> Result<()> {
        Ok(self.with_group(group, |e, g| e.leave_group(g))??)
    }

    /// Clears group `group`'s history on this device; what is on its way stays.
    pub fn clear_group_history(&self, group: u32) -> Result<()> {
        Ok(self.with_group(group, |e, g| e.clear_group_history(g))??)
    }

    /// Clears chat `index`'s history on this device; what is on its way stays.
    pub fn clear_chat(&self, index: u32) -> Result<()> {
        Ok(self.with(index, |e, i| e.clear_chat(i))??)
    }

    /// Deletes the picked messages of chat `index` on this device; what
    /// is on its way stays. How many went.
    pub fn delete_here(&self, index: u32, picked: Vec<Picked>) -> Result<u32> {
        let n = self.with(index, |e, i| {
            let rows = picked_rows(&e.data.contacts[i].messages, &picked, false);
            e.delete_here(i, &rows)
        })??;
        Ok(n as u32)
    }

    /// As `delete_here`, for group `group`.
    pub fn delete_group_here(&self, group: u32, picked: Vec<Picked>) -> Result<u32> {
        let n = self.with_group(group, |e, g| {
            let rows = picked_rows(&e.data.groups[g].messages, &picked, true);
            e.delete_group_here(g, &rows)
        })??;
        Ok(n as u32)
    }

    /// The group's `#general` channel on screen (`None`: none): its messages
    /// are read as they come. Kept for existing callers; new channel screens
    /// call `open_group_channel` or `open_former_group_channels`.
    pub fn open_group(&self, group: Option<u32>) {
        let mut e = self.lock();
        let Some(g) = group.and_then(|g| usize::try_from(g).ok()) else {
            e.close_group_feed();
            return;
        };
        if g < e.data.groups.len() {
            let _ = e.open_group_feed(
                g,
                engine::GroupFeed::Channel(termchat_core::proto::GENERAL_CHANNEL),
            );
        } else {
            e.close_group_feed();
        }
    }

    /// ADR-074: one channel of the group on screen; only its unread count clears.
    pub fn open_group_channel(&self, group: u32, channel: String) -> Result<()> {
        let channel = channel_key(&channel)?;
        self.with_group(group, |e, g| {
            e.open_group_feed(g, engine::GroupFeed::Channel(channel))
        })?
        .map_err(Into::into)
    }

    /// ADR-074: the shared former-channel view on screen.
    pub fn open_former_group_channels(&self, group: u32) -> Result<()> {
        self.with_group(group, |e, g| {
            e.open_group_feed(g, engine::GroupFeed::Former)
        })?
        .map_err(Into::into)
    }

    /// The chat on screen (`None`: none): its messages are read as they come.
    pub fn open(&self, index: Option<u32>) {
        let mut e = self.lock();
        let i = index.and_then(|i| usize::try_from(i).ok());
        let key = i.and_then(|i| e.data.contacts.get(i)).map(|c| c.key);
        if let Some(i) = i.filter(|_| key.is_some()) {
            e.data.contacts[i].unread = 0;
        }
        e.open = key;
    }

    /// What was typed in chat `index` and not sent yet, kept with the state.
    /// PLAN Q4: send `text` to chat `index` at `at` (Unix seconds).
    pub fn send_later(&self, index: u32, text: String, at: u64) -> Result<()> {
        Ok(self.with(index, |e, i| e.send_later(i, &text, at))??)
    }

    pub fn send_group_later(&self, group: u32, text: String, at: u64) -> Result<()> {
        Ok(self.with_group(group, |e, g| e.send_group_later(g, &text, at))??)
    }

    /// ADR-074: send `text` later in one channel. The entry keeps that id even
    /// if the channel is removed before the time comes.
    pub fn send_group_later_in_channel(
        &self,
        group: u32,
        channel: String,
        text: String,
        at: u64,
    ) -> Result<()> {
        let channel = channel_key(&channel)?;
        Ok(self.with_group(group, |e, g| {
            e.send_group_later_in_channel(g, channel, &text, at)
        })??)
    }

    /// PLAN Q4: remind us of message `msg` (its `MessageView` id) there at
    /// `at` (Unix seconds).
    pub fn remind(&self, place: Place, msg: u64, at: u64) -> Result<()> {
        Ok(match place {
            Place::Chat { index } => self.with(index, |e, i| e.remind(i, msg, at))?,
            Place::Group { index } => self.with_group(index, |e, g| e.remind_group(g, msg, at))?,
        }?)
    }

    /// When the reminders not pointed out yet come due, soonest first: the
    /// alarms that wake an app frozen in the background.
    pub fn reminders(&self) -> Vec<u64> {
        self.lock().reminders()
    }

    /// Sends what is due and points out reminders now, without waiting for
    /// the next tick: the alarm's moment may be short.
    pub fn due(&self) {
        let _rt = runtime().enter();
        self.lock().send_due();
    }

    /// What waits to go later in chat `index`, soonest first.
    pub fn later(&self, index: u32) -> Vec<LaterView> {
        self.with(index, |e, i| {
            let c = &e.data.contacts[i];
            views(&c.later, &c.messages)
        })
        .unwrap_or_default()
    }

    pub fn group_later(&self, group: u32) -> Vec<LaterView> {
        self.with_group(group, |e, g| {
            let group = &e.data.groups[g];
            views(&group.later, &group.messages)
        })
        .unwrap_or_default()
    }

    /// Drops message `n` of `later(index)`, planned for `at`: a message that
    /// went out since the list was read moves the rest up.
    pub fn cancel_later(&self, index: u32, n: u32, at: u64, text: String) -> Result<()> {
        Ok(self.with(index, |e, i| {
            let c = &e.data.contacts[i];
            still_planned(&c.later, &c.messages, n, at, &text)?;
            e.cancel_later(i, n as usize)
        })??)
    }

    pub fn cancel_group_later(&self, group: u32, n: u32, at: u64, text: String) -> Result<()> {
        Ok(self.with_group(group, |e, g| {
            let group = &e.data.groups[g];
            still_planned(&group.later, &group.messages, n, at, &text)?;
            e.cancel_group_later(g, n as usize)
        })??)
    }

    pub fn draft(&self, index: u32) -> String {
        self.with(index, |e, i| e.data.contacts[i].draft.clone())
            .unwrap_or_default()
    }

    /// Kept in memory as it is typed; saved with the state on lock.
    pub fn set_draft(&self, index: u32, text: String) {
        let _ = self.with(index, |e, i| e.data.contacts[i].draft = text);
    }

    pub fn group_draft(&self, group: u32) -> String {
        self.with_group(group, |e, g| e.data.groups[g].draft.clone())
            .unwrap_or_default()
    }

    pub fn set_group_draft(&self, group: u32, text: String) {
        let _ = self.with_group(group, |e, g| e.data.groups[g].draft = text);
    }

    /// ADR-074: the draft of one channel; zero is the group's general draft.
    /// Former channels keep theirs while their rows remain.
    pub fn group_channel_draft(&self, group: u32, channel: String) -> Result<String> {
        let channel = channel_key(&channel)?;
        Ok(self.with_group(group, |e, g| {
            let x = &e.data.groups[g];
            if !x.channel_visible(&channel) {
                return Err(String::from("no such channel"));
            }
            Ok(x.channel_draft(&channel).to_string())
        })??)
    }

    pub fn set_group_channel_draft(&self, group: u32, channel: String, text: String) -> Result<()> {
        let channel = channel_key(&channel)?;
        Ok(self.with_group(group, |e, g| {
            let x = &mut e.data.groups[g];
            if !x.channel_visible(&channel) {
                return Err(String::from("no such channel"));
            }
            x.set_channel_draft(channel, text);
            Ok(())
        })??)
    }

    pub fn send(&self, index: u32, text: String) -> Result<()> {
        Ok(self.with(index, |e, i| e.send(i, &text))??)
    }

    /// ADR-051: `value` for the secret question with `code` in chat `index`.
    pub fn send_secret(&self, index: u32, code: String, value: String) -> Result<()> {
        let value = Zeroizing::new(value);
        Ok(self.with(index, |e, i| e.send_secret(i, &code, &value))??)
    }

    /// ADR-077: `secret` for the contact in chat `index` to open once.
    pub fn send_once(&self, index: u32, secret: String) -> Result<()> {
        let secret = Zeroizing::new(secret);
        Ok(self.with(index, |e, i| e.send_once(i, &secret))??)
    }

    /// ADR-077: opens the contact's secret `msg`, once.
    pub fn open_once(&self, index: u32, msg: MessageKey) -> Result<String> {
        Ok(self.with(index, |e, i| {
            let m = row(&e.data.contacts[i].messages, msg)?;
            e.open_once(i, m).map(|t| t.to_string())
        })??)
    }

    /// `text` as an answer to message `msg` (ADR-025).
    pub fn reply(&self, index: u32, msg: MessageKey, text: String) -> Result<()> {
        Ok(self.with(index, |e, i| {
            let m = row(&e.data.contacts[i].messages, msg)?;
            e.reply(i, m, &text)
        })??)
    }

    /// New text for our message `msg` (ADR-025).
    /// ADR-064: the chat's pinned message for the bar, if any shows.
    pub fn pinned(&self, index: u32) -> Result<Option<PinView>> {
        self.with(index, |e, i| {
            pin_view(&e.data.contacts[i].messages, e.data.contacts[i].pin)
        })
    }

    /// ADR-064: their app reads pins and the chat is writable.
    pub fn can_pin(&self, index: u32) -> Result<bool> {
        self.with(index, |e, i| e.can_pin(i))
    }

    /// ADR-064: a pin target exists, even while the bar hides: offer Unpin.
    pub fn has_pin(&self, index: u32) -> Result<bool> {
        self.with(index, |e, i| e.has_pin(i))
    }

    pub fn pin_message(&self, index: u32, msg: MessageKey) -> Result<()> {
        Ok(self.with(index, |e, i| {
            let m = row(&e.data.contacts[i].messages, msg)?;
            e.pin_message(i, m)
        })??)
    }

    pub fn unpin(&self, index: u32) -> Result<()> {
        Ok(self.with(index, |e, i| e.unpin(i))??)
    }

    pub fn edit_message(&self, index: u32, msg: MessageKey, text: String) -> Result<()> {
        Ok(self.with(index, |e, i| {
            let m = row(&e.data.contacts[i].messages, msg)?;
            e.edit_message(i, m, &text)
        })??)
    }

    /// Deletes our message `msg` for both sides (ADR-025).
    pub fn delete_message(&self, index: u32, msg: MessageKey) -> Result<()> {
        Ok(self.with(index, |e, i| {
            let m = row(&e.data.contacts[i].messages, msg)?;
            e.delete_message(i, m)
        })??)
    }

    /// Our reaction to message `msg`, an index into `reactions()`, or none (ADR-025).
    /// By key, as `react_group`.
    pub fn react(&self, index: u32, msg: MessageKey, reaction: Option<u8>) -> Result<()> {
        Ok(self.with(index, |e, i| {
            let m = row(&e.data.contacts[i].messages, msg)?;
            e.react(i, m, reaction)
        })??)
    }

    /// Prepares one AI attachment locally; nothing leaves before `send_ai_file`.
    pub fn prepare_ai_file(
        &self,
        index: u32,
        name: String,
        bytes: Vec<u8>,
    ) -> Result<AiFilePreviewView> {
        let _rt = runtime().enter();
        let mut e = self.lock();
        let i = usize::try_from(index).unwrap_or(usize::MAX);
        let preview = e.prepare_ai_file(i, &name, bytes)?;
        let c = e
            .data
            .contacts
            .get(i)
            .ok_or_else(|| String::from("no such chat"))?;
        let settings = e
            .ai_settings_at(i)
            .ok_or_else(|| String::from("no such AI contact"))?;
        let host = Engine::validate_ai_endpoint(&settings.base_url)
            .map(|endpoint| endpoint.host)
            .unwrap_or_else(|_| settings.base_url.clone());
        Ok(AiFilePreviewView {
            token: preview.token,
            name: preview.name,
            size: preview.size,
            image: preview.image,
            output_mime: preview.output_mime,
            output_size: preview.output_size.and_then(|n| u32::try_from(n).ok()),
            contact: e.name(c),
            host,
        })
    }

    /// Drops a prepared AI attachment not confirmed by the user.
    pub fn cancel_ai_file(&self, token: u64) {
        let _rt = runtime().enter();
        self.lock().cancel_ai_file(token);
    }

    /// Sends a confirmed prepared AI attachment, with the visible instruction.
    pub fn send_ai_file(&self, index: u32, token: u64, text: String) -> Result<()> {
        let _rt = runtime().enter();
        let mut e = self.lock();
        let i = usize::try_from(index).unwrap_or(usize::MAX);
        Ok(e.send_ai_file(i, token, &text)?)
    }

    /// What `forward` would send, for the explicit confirmation an AI file needs.
    pub fn forward_data(&self, from: Place, msg: MessageKey) -> Result<ForwardData> {
        let _rt = runtime().enter();
        let e = self.lock();
        Ok(match forward_at(&e, &from, msg)? {
            Forward::Text(text) => ForwardData::Text { text },
            Forward::File(name, data) => ForwardData::File { name, data },
        })
    }

    /// Queues a document: up to 1 MiB it goes at once (ADR-017), up to
    /// 25 MiB it is offered and goes when they ask (ADR-043).
    /// `fingerprint`: the contact's when the send began (it may run in the
    /// background); a chat that moved meanwhile is refused (audit 2026-11-30d).
    pub fn send_file(
        &self,
        index: u32,
        fingerprint: String,
        name: String,
        bytes: Vec<u8>,
    ) -> Result<()> {
        if bytes.len() <= termchat_core::proto::MAX_FILE_BYTES as usize {
            return self.with_contact(index, &fingerprint, |e, i| e.send_file(i, &name, bytes));
        }
        let pending = self.with_contact(index, &fingerprint, |e, i| {
            e.prepare_large_file(i, &name, bytes.len())
        })?;
        let offer = pending.seal(bytes)?;
        self.with_contact(index, &fingerprint, |e, i| e.offer_large_file(i, offer))
    }

    /// ADR-044: the bytes of received image `file` (its id). Android decodes
    /// them in its isolated decoder process, never in this one.
    pub fn image_bytes(&self, index: u32, fingerprint: String, file: u32) -> Result<Vec<u8>> {
        Ok(self
            .read_file(index, &fingerprint, file, true)?
            .ok_or_else(|| GONE.to_string())?)
    }

    /// ADR-046 amendment 1: the tags in Notes, most used first.
    pub fn note_tags(&self) -> Vec<TagCount> {
        let _rt = runtime().enter();
        self.lock()
            .note_tags()
            .into_iter()
            .map(|(tag, n)| TagCount {
                tag: engine::clean(&tag),
                count: u32::try_from(n).unwrap_or(u32::MAX),
            })
            .collect()
    }

    /// ADR-046 amendment 1: indices of the notes `filter` shows: "all",
    /// "favorites", "links" or "#tag".
    pub fn notes_shown(&self, filter: String) -> Vec<u32> {
        use engine::NoteFilter;
        let f = match filter.as_str() {
            "favorites" => NoteFilter::Favorites,
            "links" => NoteFilter::Links,
            t if t.starts_with('#') => NoteFilter::Tag(t[1..].to_lowercase()),
            _ => NoteFilter::All,
        };
        let _rt = runtime().enter();
        let e = self.lock();
        let Some(i) = e.notes() else {
            return Vec::new();
        };
        e.data.contacts[i]
            .messages
            .iter()
            .enumerate()
            .filter(|(_, m)| engine::note_shown(m, &f))
            .map(|(n, _)| n as u32)
            .collect()
    }

    /// ADR-046 amendment 1: star note `msg`, or take the star away.
    /// By key, as `react`: rows move as older ones expire.
    pub fn toggle_star(&self, msg: MessageKey) -> Result<()> {
        let _rt = runtime().enter();
        let mut e = self.lock();
        let n = e.notes().ok_or_else(|| String::from("no notes"))?;
        let m = row(&e.data.contacts[n].messages, msg)?;
        Ok(e.toggle_star(m)?)
    }

    /// ADR-045: introduce contact `index` to contact `other`.
    pub fn introduce(&self, index: u32, other: u32) -> Result<()> {
        let other = other as usize;
        Ok(self.with(index, |e, i| e.introduce_contacts(i, other))??)
    }

    /// ADR-045: what contact `index`'s chat asks of us, if anything.
    pub fn pending_intro(&self, index: u32) -> Result<Option<IntroView>> {
        use engine::PendingIntro;
        self.with(index, |e, i| {
            e.pending_intro(i).map(|p| match p {
                PendingIntro::Ask {
                    id,
                    nickname,
                    fingerprint,
                } => IntroView {
                    id,
                    ask: true,
                    nickname,
                    fingerprint,
                },
                PendingIntro::Offer {
                    id,
                    nickname,
                    fingerprint,
                } => IntroView {
                    id,
                    ask: false,
                    nickname,
                    fingerprint,
                },
            })
        })
    }

    /// ADR-045: our answer to an introduction: "allow", "incognito" or "decline".
    pub fn answer_intro(&self, index: u32, id: u64, answer: String) -> Result<()> {
        use engine::IntroAnswer;
        let answer = match answer.as_str() {
            "allow" => IntroAnswer::Allow,
            "incognito" => IntroAnswer::AllowIncognito,
            _ => IntroAnswer::Decline,
        };
        Ok(self.with(index, |e, i| e.answer_intro(i, id, answer))??)
    }

    /// ADR-045: add the introduced contact, or not; the new contact's index.
    pub fn answer_offer(&self, index: u32, id: u64, add: bool) -> Result<Option<u32>> {
        let added = self.with(index, |e, i| e.answer_offer(i, id, add))??;
        Ok(added.map(|j| j as u32))
    }

    /// Asks the contact for offered document `msg` (ADR-043).
    pub fn download_file(&self, index: u32, msg: MessageKey) -> Result<()> {
        Ok(self.with(index, |e, i| {
            let m = row(&e.data.contacts[i].messages, msg)?;
            e.download_file(i, m)
        })??)
    }

    /// The bytes of received document `file` (its id), for the system
    /// "Save as" dialog.
    pub fn file_bytes(
        &self,
        index: u32,
        fingerprint: String,
        file: u32,
    ) -> Result<Option<Vec<u8>>> {
        self.read_file(index, &fingerprint, file, false)
    }

    /// Forgets the bytes of received document `file` (its id), once saved
    /// or declined.
    pub fn forget_file(&self, index: u32, fingerprint: String, file: u32) -> Result<()> {
        self.with_contact(index, &fingerprint, |e, i| {
            if let Some(m) = e.file_row(i, file) {
                e.discard_file(i, m);
            }
            Ok(())
        })
    }

    /// Adds a contact from their invite; returns its index. `incognito`
    /// talks to them from a new identity of its own (ADR-014).
    pub fn add(&self, invite: String, incognito: bool) -> Result<u32> {
        // An incognito identity starts a relay link of its own.
        let _rt = runtime().enter();
        let i = self.lock().add(invite.trim(), incognito)?;
        Ok(i as u32)
    }

    /// The fingerprint of the identity an invite belongs to: ours differ per
    /// incognito identity (ADR-014).
    pub fn invite_fingerprint(&self, invite: String) -> Result<String> {
        let invite = Invite::decode(&invite).map_err(|e| e.to_string())?;
        Ok(termchat_core::fingerprint(&invite.identity.ed25519))
    }

    /// An invite from a new identity used only with whoever takes it; an
    /// empty nickname picks two random words. It comes as `Event::Invite`
    /// once the identity has its invite queue (ADR-023).
    pub fn incognito_invite(&self, nickname: String) -> Result<()> {
        let _rt = runtime().enter();
        Ok(self.lock().incognito_invite(&nickname)?)
    }

    pub fn accept(&self, index: u32) -> Result<()> {
        self.with(index, |e, i| e.accept(i))
    }

    pub fn delete(&self, index: u32) -> Result<()> {
        self.with(index, |e, i| e.delete(i))
    }

    pub fn rename(&self, index: u32, name: String) -> Result<()> {
        let name = name.trim();
        let name = (!name.is_empty()).then(|| name.chars().take(64).collect());
        self.with(index, |e, i| e.edit(i, |c| c.petname = name))
    }

    /// The chat or group as plain text, for an export the person asked for.
    pub fn export(&self, place: Place) -> Result<ExportView> {
        let e = self.lock();
        let at = |n: u32| usize::try_from(n).unwrap_or(usize::MAX);
        let export = match place {
            Place::Chat { index } if at(index) < e.data.people() => e.export_chat(at(index)),
            Place::Group { index } => e.export_group(at(index)),
            Place::Chat { .. } => None,
        };
        let (name, text) = export.ok_or_else(|| String::from("no such chat"))?;
        Ok(ExportView { name, text })
    }

    /// Message `msg` of one chat or group into another, as a new message of ours.
    pub fn forward(&self, from: Place, msg: MessageKey, to: Place) -> Result<()> {
        let _rt = runtime().enter();
        let mut e = self.lock();
        let at = |n: u32| usize::try_from(n).unwrap_or(usize::MAX);
        let what = forward_at(&e, &from, msg)?;
        Ok(match to {
            Place::Chat { index } if at(index) < e.data.people() => e.forward(at(index), what),
            Place::Group { index } if at(index) < e.data.groups.len() => {
                e.forward_group(at(index), what)
            }
            _ => Err(String::from("no such chat")),
        }?)
    }

    /// ADR-074: as `forward` into a group, but into exactly one channel.
    pub fn forward_group_in_channel(
        &self,
        from: Place,
        msg: MessageKey,
        group: u32,
        channel: String,
    ) -> Result<()> {
        let _rt = runtime().enter();
        let channel = channel_key(&channel)?;
        let mut e = self.lock();
        let what = forward_at(&e, &from, msg)?;
        let g = usize::try_from(group).unwrap_or(usize::MAX);
        if g >= e.data.groups.len() {
            return Err(String::from("no such chat").into());
        }
        Ok(e.forward_group_in_channel(g, channel, what)?)
    }

    /// The list is sorted by the app; the order of indices stays.
    pub fn set_pinned(&self, index: u32, on: bool) -> Result<()> {
        self.with(index, |e, i| e.edit(i, |c| c.pinned = on))
    }

    /// A local icon in place of the letter; `None` or an unknown name: the letter.
    pub fn set_icon(&self, index: u32, icon: Option<String>) -> Result<()> {
        let icon = known_icon(icon.as_deref());
        self.with(index, |e, i| e.edit(i, |c| c.icon = icon))
    }

    /// ADR-067: our nickname and icon in this group, each `None` for the
    /// roster nickname or the letter fallback; for the form as it stands.
    pub fn group_profile(&self, group: u32) -> Result<GroupProfileView> {
        self.with_group(group, |e, g| {
            let (nickname, icon) = e.group_profile(g);
            GroupProfileView { nickname, icon }
        })
    }

    /// ADR-067: writes our name and icon in the group; an empty nickname is
    /// no group nickname. The icon is an index into `contact_icons()`.
    pub fn set_group_profile(
        &self,
        group: u32,
        nickname: Option<String>,
        icon: Option<u8>,
    ) -> Result<()> {
        Ok(self.with_group(group, |e, g| e.set_group_profile(g, nickname, icon))??)
    }

    pub fn set_group_icon(&self, group: u32, icon: Option<String>) -> Result<()> {
        let icon = known_icon(icon.as_deref());
        self.with_group(group, |e, g| {
            e.data.groups[g].icon = icon;
            e.persist();
        })
    }

    pub fn set_archived(&self, index: u32, on: bool) -> Result<()> {
        self.with(index, |e, i| e.edit(i, |c| c.archived = on))
    }

    /// Cycles the mute like Ctrl+V: off, an hour, a day, always.
    pub fn next_mute(&self, index: u32) -> Result<()> {
        self.with(index, |e, i| {
            e.cycle_chat_mute(i);
        })
    }

    pub fn next_group_mute(&self, group: u32) -> Result<()> {
        self.with_group(group, |e, g| {
            e.cycle_group_mute(g);
        })
    }

    /// ADR-074: cycle one channel's mute like the group's: off, 1h, 1d,
    /// always, off. Group and channel settings never replace each other.
    pub fn next_group_channel_mute(&self, group: u32, channel: String) -> Result<()> {
        let channel = channel_key(&channel)?;
        self.with_group(group, |e, g| e.cycle_channel_mute(g, channel).map(|_| ()))?
            .map_err(Into::into)
    }

    /// ADR-074: mute one channel for exactly `seconds` (`u64::MAX` means always).
    pub fn mute_group_channel(&self, group: u32, channel: String, seconds: u64) -> Result<()> {
        let channel = channel_key(&channel)?;
        self.with_group(group, |e, g| {
            let until = match seconds {
                u64::MAX => u64::MAX,
                seconds => engine::now().saturating_add(seconds),
            };
            e.set_channel_mute(g, channel, Some(until))
        })?
        .map_err(Into::into)
    }

    /// ADR-074: take one channel's mute off; the group mute is untouched.
    pub fn unmute_group_channel(&self, group: u32, channel: String) -> Result<()> {
        let channel = channel_key(&channel)?;
        self.with_group(group, |e, g| e.set_channel_mute(g, channel, None))?
            .map_err(Into::into)
    }

    /// Cycles the disappearing timer like Ctrl+T; returns the new one.
    pub fn next_timer(&self, index: u32) -> Result<Option<u32>> {
        self.with(index, |e, i| e.cycle_chat_timer(i))
    }

    pub fn set_blocked(&self, index: u32, on: bool) -> Result<()> {
        // Blocking deletes our queue for them (ADR-023).
        self.with(index, |e, i| e.block(i, on))
    }

    pub fn set_verified(&self, index: u32, on: bool) -> Result<()> {
        self.with(index, |e, i| e.edit(i, |c| c.verified = on))
    }

    pub fn set_no_history(&self, index: u32, on: bool) -> Result<()> {
        self.with(index, |e, i| e.edit(i, |c| c.set_no_history(on)))
    }

    /// ADR-037: what the safety-number QR code holds.
    pub fn safety_code(&self, index: u32) -> Result<String> {
        self.with(index, |e, i| e.safety_code(i).unwrap_or_default())
    }

    /// ADR-037: a code scanned from their screen. True: it matched and the
    /// contact is verified; false: nothing changed.
    pub fn verify_by_code(&self, index: u32, scanned: String) -> Result<bool> {
        self.with(index, |e, i| e.verify_by_code(i, &scanned))
    }

    pub fn safety_number(&self, index: u32) -> Result<String> {
        self.with(index, |e, i| {
            let c = &e.data.contacts[i];
            termchat_core::safety_number(&e.me_for(c), &c.key)
        })
    }

    /// The exact text a report would disclose (ADR-006); `None`: nothing to report.
    pub fn report_text(&self, index: u32) -> Result<Option<String>> {
        self.with(index, |e, i| e.report_text(i))
    }

    pub fn report(&self, index: u32, text: String) -> Result<()> {
        self.with(index, |e, i| e.report(i, text))
    }

    /// Writes a temporary file the app then copies where the user chose:
    /// the backup counts as made only once `backup_saved` says it got there
    /// (Codex review 2026-12-05, 8).
    pub fn backup(&self, path: String, password: String, duress: Option<String>) -> Result<()> {
        let (password, duress) = (Zeroizing::new(password), duress.map(Zeroizing::new));
        let mut e = self.lock();
        let written = e.backup_staged(
            Path::new(&path),
            &password,
            duress.as_deref().map(String::as_str),
        );
        e.persist();
        Ok(written?)
    }

    /// The copy of `backup` reached the place the user picked.
    pub fn backup_saved(&self) {
        let mut e = self.lock();
        e.data.backed_up = true;
        e.persist();
    }

    pub fn change_password(&self, current: String, new: String) -> Result<()> {
        let (current, new) = (Zeroizing::new(current), Zeroizing::new(new));
        Ok(self.lock().change_password(&current, &new)?)
    }

    /// `None` turns it off. Returns what to tell the user.
    pub fn set_duress(&self, current: String, duress: Option<String>) -> Result<String> {
        let (current, duress) = (Zeroizing::new(current), duress.map(Zeroizing::new));
        Ok(self
            .lock()
            .set_duress(&current, duress.as_deref().map(String::as_str))?)
    }

    /// `WIPE` (`moved: false`) or `MOVED` (ADR-009); `false`: a `WipeAnyway` follows.
    pub fn leave(&self, moved: bool) -> bool {
        self.lock().leave(moved)
    }

    /// "Wipe anyway" after a `WipeAnyway`.
    pub fn wipe_now(&self) {
        self.lock().finish_wipe("");
    }

    /// The Tor bridges: transport and address only (ADR-015).
    pub fn bridges(&self) -> Vec<String> {
        self.lock().bridges()
    }

    /// Replaces the bridge lines, one per line; returns what to tell the user.
    pub fn set_bridges(&self, text: String) -> Result<String> {
        let _rt = runtime().enter();
        Ok(self.lock().set_bridges(&text)?)
    }

    /// Every queue's UnifiedPush instance name: the main invite queue first,
    /// then each incognito identity's and each contact's. One shared
    /// endpoint would let the relay link the queues (ADR-014, ADR-023).
    /// Grows with contacts: ask again after `on_change`.
    pub fn push_instances(&self) -> Vec<String> {
        let e = self.lock();
        let me = e.me();
        let mut all = vec![MAIN_INSTANCE.to_string()];
        all.extend(e.push_owners().iter().filter(|k| **k != me).map(hex));
        // Each group's reader is a queue of its own (ADR-027).
        let readers = e
            .data
            .groups
            .iter()
            .filter(|g| g.reader.is_some() && !g.left);
        all.extend(readers.map(|g| group_instance(&g.id)));
        all
    }

    /// The UnifiedPush endpoint of `instance`, or `None` to stop its wake-ups (ADR-012).
    pub fn set_push(&self, instance: String, endpoint: Option<String>) {
        let mut e = self.lock();
        if let Some(id) = group_of_instance(&e, &instance) {
            return e.set_group_push(&id, endpoint);
        }
        if let Some(who) = identity_of(&e, &instance) {
            e.set_push(&who, endpoint);
        }
    }

    /// A push for `instance`: that queue's link checks itself (ADR-012).
    pub fn woken(&self, instance: String) {
        let e = self.lock();
        if let Some(id) = group_of_instance(&e, &instance) {
            return e.woken_group(&id);
        }
        if let Some(who) = identity_of(&e, &instance) {
            e.woken(&who);
        }
    }

    pub fn push(&self) -> Option<String> {
        self.lock().data.push.clone()
    }

    pub fn news_seen(&self) {
        self.lock().news_seen();
    }
}

/// A group reader's UnifiedPush instance: "g" and the group id in hex,
/// apart from the 64 hex digits of a contact's.
fn group_instance(id: &[u8; 16]) -> String {
    let hex: String = id.iter().map(|b| format!("{b:02x}")).collect();
    format!("g{hex}")
}

fn group_of_instance(e: &Engine, instance: &str) -> Option<[u8; 16]> {
    instance.strip_prefix('g')?;
    e.data
        .groups
        .iter()
        .map(|g| g.id)
        .find(|id| group_instance(id) == instance)
}

/// Whose queue a UnifiedPush instance name is: an identity's or a contact's.
fn identity_of(e: &Engine, instance: &str) -> Option<Ed25519Key> {
    match instance {
        MAIN_INSTANCE => Some(e.me()),
        _ => e.push_owners().into_iter().find(|k| hex(k) == instance),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    struct Quiet;
    impl Listener for Quiet {
        fn on_event(&self, _: Event) {}
        fn on_change(&self) {}
    }

    struct TestWrap;

    impl StateWrapper for TestWrap {
        fn wrap(&self, _: Vec<u8>, plaintext: Vec<u8>) -> Option<Vec<u8>> {
            if plaintext.len() != termchat_core::store::DEVICE_SLOTS {
                return None;
            }
            let mut payload = vec![0; termchat_core::store::DEVICE_PAYLOAD];
            payload[0] = 1;
            payload[1..1 + plaintext.len()].copy_from_slice(&plaintext);
            Some(payload)
        }

        fn unwrap(&self, _: Vec<u8>, payload: Vec<u8>) -> Option<Vec<u8>> {
            if payload.len() != termchat_core::store::DEVICE_PAYLOAD || payload[0] != 1 {
                return None;
            }
            Some(payload[1..1 + termchat_core::store::DEVICE_SLOTS].to_vec())
        }

        fn delete(&self) {}
    }

    fn wrapper() -> Arc<dyn StateWrapper> {
        Arc::new(TestWrap)
    }

    #[test]
    fn filtered_search_positions_match_the_filtered_message_view() {
        let mut general = Msg::default();
        general.text = "general".into();
        let mut dev = Msg::default();
        dev.text = "dev".into();
        dev.channel = [1; 16];
        let messages = vec![general, dev];
        assert_eq!(
            filtered_view_rows(&messages, vec![1], |m| m.channel == [1; 16]),
            vec![0]
        );
    }

    #[test]
    fn a_channel_key_reads_only_32_hex_characters() {
        let id = [7; 16];
        assert_eq!(channel_key(&hex(&id)).unwrap(), id);
        assert!(channel_key("00").is_err());
        assert!(channel_key(&"0".repeat(32)).is_ok());
        assert!(channel_key(&"g0".repeat(16)).is_err());
        assert!(channel_key(&"00".repeat(17)).is_err());
        assert!(channel_key(&"é".repeat(16)).is_err());
    }

    #[test]
    fn android_memory_picks_one_of_three_pixel_limits() {
        let gib = 1u64 << 30;
        assert_eq!(image_pixel_limit(true, 8 * gib), 16_000_000);
        assert_eq!(image_pixel_limit(false, 28 * gib / 10), 16_000_000);
        assert_eq!(image_pixel_limit(false, 38 * gib / 10), 24_000_000);
        // A nominal 6 GiB phone reports about this much; the ADR's below-6
        // step is literal because the decoder peak is still large.
        assert_eq!(image_pixel_limit(false, 56 * gib / 10), 24_000_000);
        assert_eq!(image_pixel_limit(false, 75 * gib / 10), 40_000_000);
        assert_eq!(image_pixel_limit(false, 3 * gib), 24_000_000);
        assert_eq!(image_pixel_limit(false, 6 * gib), 40_000_000);
    }

    fn tiny_png() -> Vec<u8> {
        vec![
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 2,
            8, 6, 0, 0, 0, 114, 182, 13, 36, 0, 0, 0, 20, 73, 68, 65, 84, 120, 156, 99, 248, 207,
            192, 240, 31, 8, 27, 24, 192, 52, 16, 0, 0, 63, 215, 8, 121, 143, 19, 138, 138, 0, 0,
            0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
        ]
    }

    #[test]
    fn decode_picture_decodes_within_the_pixel_limit() {
        let shown = decode_picture(tiny_png(), 4).unwrap();
        assert_eq!((shown.width, shown.height, shown.rgba.len()), (2, 2, 16));
        assert!(decode_picture(tiny_png(), 3).is_err());
    }

    #[test]
    fn decode_picture_rejects_the_picture_negative_cases() {
        let png = tiny_png();
        for bad in [
            b"%PDF-1.7".as_slice(),
            b"\x89PNG\r\n\x1a\ngarbage".as_slice(),
            &png[..png.len() - 5],
        ] {
            let err = decode_picture(bad.to_vec(), 4).err().unwrap();
            assert_eq!(err.to_string(), "this image cannot be shown");
        }
    }

    #[test]
    fn a_key_tells_two_authors_of_one_id_apart() {
        // Audit 2026-12-07, finding 4: same id, same second, two members.
        let msgs: Vec<Msg> = [1u8, 2]
            .map(|a| {
                let mut m = Msg::default();
                (m.id, m.at, m.author) = (Some(7), 100, Some([a; 32]));
                m
            })
            .into();
        assert_eq!(row(&msgs, msg_key(&msgs[1])), Ok(1));
        assert_eq!(row(&msgs, msg_key(&msgs[0])), Ok(0));
    }

    #[test]
    fn a_secret_question_offers_send_secret_until_answered() {
        let msg = |mine: bool, text: &str| {
            let mut m = Msg::default();
            (m.mine, m.text) = (mine, text.to_string());
            m
        };
        let q = termchat_engine::data::secret_question("DB?", "0123456789abcdef");
        let theirs = msg(false, &q);
        assert_eq!(secret_code(&theirs, &[]), "0123456789abcdef");
        assert!(
            answers(&theirs, &[], false).is_empty(),
            "no Yes for a secret"
        );
        assert!(secret_code(&msg(true, &q), &[]).is_empty());
        for done in [
            "no 0123456789abcdef",
            "secret sent",
            "secret 0123456789abcdef pw",
        ] {
            assert!(
                secret_code(&theirs, &[msg(true, done)]).is_empty(),
                "{done}"
            );
        }
        assert_eq!(
            secret_code(&theirs, &[msg(false, "secret sent")]),
            "0123456789abcdef"
        );
    }

    #[test]
    fn a_question_offers_two_answers_until_one_is_sent() {
        let msg = |mine: bool, text: &str| {
            let mut m = Msg::default();
            (m.mine, m.text) = (mine, text.to_string());
            m
        };
        let q = termchat_engine::data::approval_question("Deploy?", "0123456789abcdef");
        let theirs = msg(false, &q);
        assert_eq!(
            answers(&theirs, &[], false),
            ["yes 0123456789abcdef", "no 0123456789abcdef"]
        );
        // Our own question in a chat: no buttons; in Notes, from our other device: buttons.
        assert!(answers(&msg(true, &q), &[], false).is_empty());
        assert_eq!(answers(&msg(true, &q), &[], true).len(), 2);
        // Answered, by us, in any case: gone; their message with the text does not count.
        let later = [
            msg(false, "yes 0123456789abcdef"),
            msg(true, "NO 0123456789ABCDEF"),
        ];
        assert!(answers(&theirs, &later, false).is_empty());
        assert_eq!(answers(&theirs, &later[..1], false).len(), 2);
    }

    /// Three messages in one group thread: root, our answer, their answer.
    fn thread_msgs() -> Vec<Msg> {
        use termchat_core::proto::Ref;

        let msg = |id, mine, at, reply_to| {
            let mut m = Msg::default();
            m.mine = mine;
            m.text = format!("m{id}");
            m.at = at;
            m.status = Status::Received;
            m.id = Some(id);
            m.reply_to = reply_to;
            m.author = (!mine).then_some([1; 32]);
            m
        };
        let mut msgs = vec![
            msg(1, false, 10, None),
            msg(
                2,
                true,
                20,
                Some(Ref {
                    id: 1,
                    theirs: true,
                }),
            ),
            msg(
                3,
                false,
                30,
                Some(Ref {
                    id: 2,
                    theirs: false,
                }),
            ),
        ];
        termchat_engine::data::bind_quotes(&mut msgs);
        msgs
    }

    #[test]
    fn a_message_target_checks_the_key_at_the_hint() {
        use termchat_engine::engine::threads;

        let mut msgs = thread_msgs();
        let index = threads(&msgs);
        let key = MsgKey::of(&msgs[2]);
        // The hint names another row: it is only a hint, never a substitute.
        let target =
            message_target(&msgs, Some(&index), &key, 1, Place::Group { index: 4 }).unwrap();
        assert!(matches!(target.place, Place::Group { index: 4 }));
        assert_eq!(target.row, 2);
        assert_eq!(target.thread_root.map(|k| k.id), Some(Some(1)));
        // A root is a main-feed target: it carries no thread key.
        let root = message_target(
            &msgs,
            Some(&index),
            &MsgKey::of(&msgs[0]),
            0,
            Place::Group { index: 4 },
        )
        .unwrap();
        assert_eq!(root.row, 0);
        assert!(root.thread_root.is_none());
        msgs[2].deleted = true;
        assert!(message_target(&msgs, Some(&index), &key, 2, Place::Group { index: 4 }).is_none());
    }

    #[test]
    fn search_all_returns_hits_and_resolves_their_target() {
        let dir = std::env::temp_dir().join(format!("termchat-ffi-search-{}", std::process::id()));
        let a = setup(
            dir.display().to_string(),
            "ws://localhost:1/".into(),
            None,
            false,
            "ffi".into(),
            "correct horse battery staple 42".into(),
            Arc::new(Quiet),
            wrapper(),
        )
        .unwrap();
        a.poll.abort();
        let n = {
            let mut e = a.lock();
            let n = e.notes().unwrap();
            e.send(n, "needle in notes").unwrap();
            n
        };
        let one = a.search_rows(n as u32, "NEEDLE".into()).unwrap();
        assert_eq!(one.len(), 1);
        assert!(a.search_rows(n as u32, "absent".into()).unwrap().is_empty());
        assert!(a.search_rows(u32::MAX, "needle".into()).is_err());
        let hits = a.search_all("NEEDLE".into(), 50);
        assert_eq!(hits.len(), 1);
        match &hits[0].chat {
            SearchHitChat::Contact { fingerprint } => {
                let expected = {
                    let e = a.lock();
                    termchat_core::fingerprint(&e.data.contacts[n].key)
                };
                assert_eq!(fingerprint, &expected);
            }
            SearchHitChat::Group { .. } => panic!("notes are a contact"),
        }
        assert_eq!(hits[0].snippet, "needle in notes");
        let rows = a.messages(n as u32).unwrap().len();
        assert_eq!(one, vec![rows as u32 - 1]);
        let target = a.find_message(hits.into_iter().next().unwrap()).unwrap();
        assert!(matches!(target.place, Place::Chat { index } if index as usize == n));
        assert_eq!(target.row as usize, rows - 1);
        assert!(target.thread_root.is_none());
        drop(a);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn thread_views_carry_the_engine_index_without_kotlin_work() {
        use termchat_engine::engine::threads;

        let msgs = thread_msgs();
        let index = threads(&msgs);
        let quotes = quote_rows(&msgs);
        let root = msg_view(&msgs[0], 0, &msgs, &quotes, None, [0; 32], Some(&index));
        let reply = msg_view(&msgs[2], 2, &msgs, &quotes, None, [0; 32], Some(&index));
        assert_eq!((root.thread_replies, root.thread_last_at), (2, 30));
        assert_eq!(root.thread_root.map(|k| k.id), Some(Some(1)));
        assert_eq!(reply.thread_replies, 0);
        assert_eq!(reply.thread_root.map(|k| k.id), Some(Some(1)));
        assert!(!root.in_thread && reply.in_thread);
        assert_eq!(index.rows(2, &msgs), [0, 1, 2]);
    }

    /// Audit 2026-12-06b, finding 10: the quote index finds what the scan
    /// found: a deleted message is gone, and in a chat the side counts.
    #[test]
    fn quotes_come_from_the_index_as_from_a_scan() {
        use termchat_core::proto::Ref;
        let msg = |id, mine, deleted, reply_to| {
            let mut m = Msg::default();
            (m.id, m.mine, m.deleted, m.reply_to) = (Some(id), mine, deleted, reply_to);
            m.text = format!("m{id}{mine}");
            m
        };
        let quote = |id, theirs| Some(Ref { id, theirs });
        let msgs = vec![
            msg(1, true, true, None),
            msg(1, false, false, None),
            msg(2, true, false, None),
            msg(3, false, false, quote(1, true)),
            msg(4, false, false, quote(2, true)),
            msg(5, false, false, quote(9, true)),
        ];
        let quotes = quote_rows(&msgs);
        let view = |row| msg_view(&msgs[row], row, &msgs, &quotes, None, [0; 32], None).quote;
        assert_eq!(view(3).as_deref(), Some("m1false"));
        // Our message 2 quoted as theirs: not this one.
        assert_eq!(view(4).as_deref(), Some("message no longer here"));
        assert_eq!(view(5).as_deref(), Some("message no longer here"));
    }

    #[test]
    fn a_status_view_is_the_engine_label_with_clean_text() {
        let w = termchat_engine::data::StatusWrite {
            seq: 1,
            device: [1; 32],
            dnd: true,
            text: Some("away\u{202e}".into()),
            until: Some(9),
        };
        let v = status_view(&w);
        assert!(v.dnd && v.until == Some(9));
        assert_eq!(v.text.as_deref(), Some("away"));
        assert_eq!(v.label, "do not disturb · away");
    }

    /// A message for later that went out moves the rest up: a cancel by row
    /// must not hit the next one.
    #[test]
    fn a_cancel_names_the_planned_time_too() {
        let later = |at, text: &str| termchat_engine::data::Later {
            at,
            text: text.into(),
            ..Default::default()
        };
        let list = [later(10, "a"), later(20, "b")];
        assert!(still_planned(&list, &[], 1, 20, "b").is_ok());
        assert!(still_planned(&list[1..], &[], 0, 10, "a").is_err());
        assert!(still_planned(&list, &[], 2, 20, "b").is_err());
        // Audit 2026-12-13, finding 10: same second, the other one moved up.
        let same = [later(20, "b")];
        assert!(still_planned(&same, &[], 0, 20, "a").is_err());
    }

    #[test]
    fn a_locked_alarm_says_each_reminder_once() {
        let first = locked_alarm(vec![100, 200, 300], 0, 150);
        assert_eq!(
            first,
            LockedAlarm {
                ring: true,
                rung_until: 100,
                later: vec![200, 300]
            }
        );
        // The next alarm, for 200, comes a little late.
        let second = locked_alarm(first.later, first.rung_until, 260);
        assert!(second.ring && second.rung_until == 200 && second.later == [300]);
        // Woken early: nothing to say, nothing forgotten.
        let early = locked_alarm(second.later.clone(), second.rung_until, 290);
        assert!(!early.ring && early.rung_until == 200 && early.later == [300]);
        // At the unlock the engine rings 100 and 200 again: said already; 300 not.
        assert!(!reminder_unsaid(200, early.rung_until));
        assert!(reminder_unsaid(300, early.rung_until));
    }

    /// ADR-042, amendment 5: Android sees the role, the removal line and
    /// the timeout controls through plain values and methods.
    #[test]
    fn moderator_role_and_actions_are_exposed() {
        let dir = std::env::temp_dir().join(format!("termchat-ffi-mod-{}", std::process::id()));
        let a = setup(
            dir.display().to_string(),
            "ws://localhost:1/".into(),
            None,
            false,
            "ffi".into(),
            "correct horse battery staple 42".into(),
            Arc::new(Quiet),
            wrapper(),
        )
        .unwrap();
        a.poll.abort();
        let g = a.create_group("team".into()).unwrap();
        let member = [7; 32];
        let fingerprint = termchat_core::fingerprint(&member);
        {
            let mut e = a.lock();
            let me = e.me();
            let row = |key: Ed25519Key, byte: u8| termchat_core::proto::RosterMember {
                ed25519: key,
                curve25519: [byte; 32],
                nickname: byte.to_string(),
                reader: [byte; 16],
            };
            let group = &mut e.data.groups[g as usize];
            group.roster.as_mut().unwrap().members = vec![row(me, 1), row(member, 7)];
            e.make_moderator(g as usize, &member).unwrap();
            e.data.groups[g as usize].messages.push(Msg {
                text: "paper".into(),
                at: engine::now(),
                status: Status::Received,
                file: None,
                poll: None,
                event: None,
                author: Some(member),
                id: Some(77),
                once: None,
                ..Default::default()
            });
        }
        assert!(a.can_edit_labels(g).unwrap());
        a.set_member_labels(g, fingerprint.clone(), "backend, design".into())
            .unwrap();
        let members = a.group_members(g).unwrap();
        let view = members
            .iter()
            .find(|m| m.fingerprint == fingerprint)
            .unwrap();
        assert_eq!(view.labels, ["backend", "design"]);
        assert!(view.moderator && !view.admin && view.muted_until.is_none());
        assert!(
            !a.groups()[g as usize].moderator,
            "the main admin is not one"
        );
        let msg = a.group_messages(g).unwrap().pop().unwrap();
        assert!(msg.moderator_removable);
        let key = MessageKey {
            id: msg.id,
            mine: msg.mine,
            at: msg.at,
            author: msg.author_key.clone(),
        };
        a.moderator_delete_group_message(g, key).unwrap();
        let msg = a.group_messages(g).unwrap().pop().unwrap();
        assert!(msg.deleted && msg.removed_by.as_deref() == Some("1"));
        assert!(a.can_mute_member(g, fingerprint.clone()).unwrap());
        a.mute_member(g, fingerprint.clone(), 3600).unwrap();
        let view = a
            .group_members(g)
            .unwrap()
            .into_iter()
            .find(|m| m.fingerprint == fingerprint)
            .unwrap();
        assert!(view.muted_until.is_some());
        a.unmute_member(g, fingerprint).unwrap();
        let view = a
            .group_members(g)
            .unwrap()
            .into_iter()
            .find(|m| m.fingerprint == termchat_core::fingerprint(&member))
            .unwrap();
        assert!(view.muted_until.is_none());
        drop(a);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn setup_then_unlock() {
        let dir = std::env::temp_dir().join(format!("termchat-ffi-{}", std::process::id()));
        let dir = dir.display().to_string();
        let pw = "correct horse battery staple 42".to_string();
        let relay = "ws://localhost:1/".to_string();
        let a = setup(
            dir.clone(),
            relay,
            None,
            false,
            "ffi".into(),
            pw.clone(),
            Arc::new(Quiet),
            wrapper(),
        )
        .unwrap();
        // No relay here, so no invite queue yet, so no invite.
        assert!(a.invite().is_err());
        // Only Notes (ADR-046) at first.
        assert!(a.contacts().iter().all(|c| c.notes) && a.add("nonsense".into(), false).is_err());
        a.incognito_invite("ghost".into()).unwrap();
        assert_eq!(a.push_instances().len(), 2);
        // ADR-027: a group waits for its queue offline, but is there.
        let g = a.create_group("team".into()).unwrap();
        assert_eq!(a.groups()[0].name, "team");
        assert!(a.groups()[0].admin || a.groups()[0].members == 0);
        assert!(a.group_messages(g).unwrap().is_empty());
        assert!(a.group_messages(9).is_err() && a.create_group(String::new()).is_err());
        let group = a.groups()[0].id.clone();
        let choices = vec!["Today".into(), "Tomorrow".into()];
        assert!(
            a.poll("missing".into(), "When?".into(), choices.clone(), false)
                .is_err()
        );
        a.poll(group.clone(), "When?".into(), choices, true)
            .unwrap();
        let mut messages = a.group_messages(g).unwrap();
        let message = messages.pop().unwrap();
        let poll = message.poll.unwrap();
        assert!(poll.multi && !poll.active);
        assert_eq!(poll.options[1].text, "Tomorrow");
        assert!(
            a.toggle_poll_option(group, poll.author, message.id.unwrap(), 1)
                .is_err()
        );
        assert_eq!(
            a.push_instances().len(),
            2,
            "no reader yet, no push instance"
        );
        let me = a.fingerprint();
        drop(a);
        assert!(state_exists(dir.clone()));
        let wrong = unlock(dir.clone(), "nope".into(), Arc::new(Quiet), wrapper());
        assert!(matches!(wrong, Err(TermchatError::Failed(_))));
        let a = unlock(dir.clone(), pw.clone(), Arc::new(Quiet), wrapper())
            .unwrap()
            .unwrap();
        assert_eq!(a.fingerprint(), me);
        let backup = Path::new(&dir).join("backup").display().to_string();
        a.backup(
            backup.clone(),
            pw.clone(),
            Some("totally different duress password".into()),
        )
        .unwrap();
        let restored_dir =
            std::env::temp_dir().join(format!("termchat-ffi-restored-{}", std::process::id()));
        std::fs::create_dir_all(&restored_dir).unwrap();
        let restored_dir = restored_dir.display().to_string();
        let b = restore(restored_dir.clone(), backup, pw, Arc::new(Quiet), wrapper())
            .unwrap()
            .unwrap();
        assert_eq!(b.fingerprint(), me);
        drop(b);
        // A wipe stays a wipe when the account is dropped (it saves on drop).
        assert!(a.leave(true));
        drop(a);
        assert!(!state_exists(dir.clone()));
        std::fs::remove_dir_all(dir).unwrap();
        std::fs::remove_dir_all(restored_dir).unwrap();
    }

    /// Audit 2026-12-06b, finding 1: a message whose timer ran out tells
    /// the UI, with no relay event to carry the change.
    #[test]
    fn an_expired_message_tells_the_ui() {
        let dir = std::env::temp_dir().join(format!("termchat-ffi-exp-{}", std::process::id()));
        let a = setup(
            dir.display().to_string(),
            "ws://localhost:1/".into(),
            None,
            false,
            "ffi".into(),
            "correct horse battery staple 42".into(),
            Arc::new(Quiet),
            wrapper(),
        )
        .unwrap();
        a.poll.abort();
        let mut e = a.lock();
        let n = e.notes().unwrap();
        e.send(n, "soon gone").unwrap();
        tick_changed(&mut e);
        assert!(!tick_changed(&mut e), "nothing new, nothing to show");
        e.data.contacts[n].messages[0].expires_at = Some(1);
        assert!(tick_changed(&mut e));
        assert!(e.data.contacts[n].messages.is_empty());
        drop(e);
        drop(a);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Kotlin calls in from threads outside the runtime. An action that
    /// starts a relay link (accepting, unblocking) must not panic there:
    /// the panic was swallowed and the contact got no link until the next
    /// unlock (found on a Pixel with 0.8.0).
    #[test]
    fn contact_actions_start_links_from_any_thread() {
        let dir = std::env::temp_dir().join(format!("termchat-ffi-rt-{}", std::process::id()));
        let dir = dir.display().to_string();
        let a = setup(
            dir.clone(),
            "ws://localhost:1/".into(),
            None,
            false,
            "ffi".into(),
            "correct horse battery staple 42".into(),
            Arc::new(Quiet),
            wrapper(),
        )
        .unwrap();
        a.lock().data.contacts.push(termchat_engine::data::Contact {
            key: [7; 32],
            ..Default::default()
        });
        let run = std::thread::spawn(move || {
            a.set_blocked(0, true).unwrap();
            a.set_blocked(0, false).unwrap();
            assert!(!a.contacts()[0].blocked);
            a.leave(true);
        });
        assert!(run.join().is_ok(), "no panic outside the runtime");
        let _ = std::fs::remove_dir_all(dir);
    }
}
