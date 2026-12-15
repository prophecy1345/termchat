//! TUI state and event handling, without any drawing.

pub(crate) mod commands;
pub mod plain;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Position;
use termchat_core::proto::{Ed25519Key, MAX_POLL_OPTIONS, REACTIONS, Ref, SLOW_MODE_SECS};

use crate::data::{self, Contact, Group, Msg, MsgKey};
use crate::engine::{
    self, Engine, Happened, Hit, HitChat, IntroAnswer, NoteFilter, PendingIntro, Setup,
    ThreadIndex, Unlocked, hit_row, next_timer,
};
use crate::form::{self, Action, Form, Kind};
use crate::input::Input;
use crate::notify;
use crate::settings::{self, Idle, Settings};
use crate::ui::Hits;
use crate::{RelayEvent, theme};
use termchat_engine::NEW_DEVICE_NICKNAME;
use termchat_engine::engine::AiFilePreview;
use termchat_engine::notify::SOUND_GAP;

const RELEASES: &str = "https://github.com/prophecy1345/termchat.app/releases";

/// How this copy was installed decides how to update it (ADR-010).
/// Shown from an incognito invite asked for until it opens (ADR-014).
const MAKING_IDENTITY: &str = "making a new identity; its invite opens in a moment";
const FORMER_READ_ONLY: &str = "former channels are read-only; Ctrl+R, c to pick a channel";

fn update_command() -> Option<&'static str> {
    // Homebrew runs it through a symlink into its Cellar.
    let exe = std::env::current_exe().and_then(std::fs::canonicalize);
    let exe = exe.unwrap_or_default();
    let exe = exe.to_string_lossy();
    if exe.contains("/Cellar/") {
        Some("brew update && brew upgrade termchat")
    } else if cfg!(windows) {
        Some(
            "irm https://raw.githubusercontent.com/prophecy1345/termchat.app/main/scripts/install.ps1 | iex",
        )
    } else if exe.ends_with(".local/bin/termchat") {
        Some(
            "curl -fsSL https://raw.githubusercontent.com/prophecy1345/termchat.app/main/scripts/install.sh | sh",
        )
    } else {
        None
    }
}

/// What Ctrl+T does, e.g. "off → 5m" or "7d → off".
fn timer_step(now: Option<u32>) -> String {
    let name = |t: Option<u32>| t.map_or("off".into(), |s| crate::ui::span(s.into()));
    format!("{} → {}", name(now), name(next_timer(now)))
}

pub struct App {
    pub screen: Screen,
    pub path: PathBuf,
    pub settings: Settings,
    /// Where things were drawn last, for the mouse.
    pub hits: RefCell<Hits>,
    /// The contact list edge is being dragged.
    drag: bool,
    /// Whether the terminal window has focus; `None` until it says.
    pub focused: Option<bool>,
    /// New-message cards, oldest first.
    pub toasts: Vec<Toast>,
    last_sound: Option<Instant>,
    pub quit: bool,
}

pub enum Screen {
    /// First run or restore from backup.
    Setup(Form),
    Unlock(Unlock),
    Main(Box<Main>),
}

#[derive(Default)]
pub struct Unlock {
    pub input: Input,
    pub error: String,
}

/// ADR-042: what an admin change does, for its confirmation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AdminChange {
    Make,
    Unmake,
    StepDown,
    HandOver,
    MakeModerator,
    RemoveModerator,
}

/// ADR-071: the first page of hits every client shows.
pub const SEARCH_ALL_LIMIT: usize = 50;

/// ADR-071: an all-chat search snapshot. Input and snapshot are zeroized;
/// both are dropped with the popup.
#[derive(Default)]
pub struct SearchAllState {
    pub input: Input,
    snapshot: Input,
    pub hits: Vec<Hit>,
    pub at: usize,
}

/// Refreshes the snapshot only after the query changed.
fn refresh_search_all(engine: &Engine, state: &mut SearchAllState) {
    if state.input != state.snapshot {
        state.hits = engine.search_all(&state.input, SEARCH_ALL_LIMIT);
        state.snapshot = state.input.clone();
        state.at = 0;
    }
}

pub enum Popup {
    /// A long text with a filter: the keys or the manual.
    Pager {
        doc: Doc,
        filter: Input,
        /// Rows scrolled down from the top.
        scroll: usize,
    },
    Settings {
        tab: usize,
        at: usize,
    },
    Emoji {
        filter: Input,
        at: usize,
    },
    AddPack(Input),
    /// ADR-069: the main admin's list of packs to attach, with the highlighted row.
    GroupPack(usize),
    ChooseSound(Input),
    Pack {
        pack: usize,
        at: usize,
    },
    Notice(String),
    /// `/help`: the input commands.
    Commands,
    /// A wipe is waiting for the relay (ADR-009).
    Leaving,
    /// The relay cannot be told; the reason, then "wipe anyway?".
    WipeAnyway(String),
    /// Ctrl+P, with the highlighted row.
    Menu(usize),
    /// Actions of one AI contact: contact index and highlighted row.
    AiContact {
        index: usize,
        at: usize,
    },
    /// Right click on a contact, with the highlighted row.
    Actions(usize),
    Form(Form),
    Add(Input),
    /// The invite shown and its kind (ADR-013, ADR-014).
    Invite {
        text: String,
        kind: Share,
    },
    /// The nickname for a new incognito identity.
    Incognito(Input),
    /// ADR-077: a secret for the contact to open once, typed out of sight.
    SendOnce(Input),
    /// ADR-077: their secret, opened; gone when this closes.
    ShowOnce(zeroize::Zeroizing<String>),
    /// Searching the open chat's history, on this device only.
    Search(Input),
    /// ADR-071: searching every visible chat, newest first.
    SearchAll(SearchAllState),
    /// ADR-048: choose an address from a picked message to copy.
    Links {
        message: Ref,
        at: usize,
        scroll: usize,
    },
    /// Tor bridge lines being edited, and the line being typed (ADR-015).
    Bridges {
        lines: Vec<String>,
        input: Input,
        error: String,
    },
    Verify,
    /// ADR-037: the safety number as a QR code, for their phone to scan.
    VerifyCode,
    Rename(Input),
    Delete,
    /// The exact text that would be disclosed to the relay operator.
    Report(String),
    /// Delete our message for both sides (ADR-025)? By key: rows move
    /// while the question is open.
    Unsend(MsgKey),
    /// ADR-027: the name of a new group.
    NewGroup(Input),
    NewPoll(PollForm),
    NewEvent(EventForm),
    ChangeEvent {
        form: EventForm,
        target: PollTarget,
    },
    Event {
        target: PollTarget,
    },
    Poll {
        target: PollTarget,
        show_voters: bool,
        scroll: usize,
    },
    /// ADR-068: our own status. An empty text is none; `end` indexes
    /// `Main::status_ends()`.
    SetStatus {
        text: Input,
        dnd: bool,
        end: usize,
    },
    /// The open group's members, with the highlighted row.
    Members(usize),
    /// ADR-074: the open group's channels, with the highlighted row.
    Channels(usize),
    /// ADR-074: a new channel's name (`None`) or a new name for one.
    ChannelName(Option<[u8; 16]>, Input, bool),
    /// ADR-074: remove this channel for everyone?
    RemoveChannel([u8; 16]),
    /// ADR-074 I16: a channel's slow mode, an index into `SLOW_MODE_SECS`,
    /// its speakers and the highlighted row of `speaker_choices`.
    ChannelRules {
        channel: [u8; 16],
        slow: usize,
        speakers: Vec<Ed25519Key>,
        at: usize,
    },
    /// ADR-067: our own nickname and icon in the open group. An empty
    /// nickname is the roster one; the letter is no icon.
    GroupProfile {
        nick: Input,
        icon: Option<u8>,
    },
    /// ADR-065: the open group's moderation log, scrolled to this row.
    ModLog(usize),
    /// Contacts the admin can invite, with the highlighted row.
    InviteToGroup(usize),
    /// ADR-045: the open contact is introduced to the highlighted one.
    Introduce(usize),
    /// Message `at` of the open chat goes to the chosen chat or group.
    Forward {
        at: MsgKey,
        to: usize,
        confirm_ai: bool,
    },
    /// A locally prepared AI attachment waiting for its explicit confirmation.
    AiFile {
        preview: AiFilePreview,
        contact: usize,
        instruction: String,
        uses_composer: bool,
    },
    /// Remove this member from the open group?
    RemoveMember(Ed25519Key),
    /// ADR-042, amendment 5: mute this member, or lift their timeout.
    MuteMember(Ed25519Key),
    MentionLabels(Ed25519Key, Input),
    /// ADR-042, amendment 5: remove another member's message for everyone?
    RemoveForEveryone(MsgKey),
    /// ADR-082: SSH keys from a verified contact or Notes, one shown at a
    /// time with what adding it would do.
    SshKey {
        from: String,
        keys: Vec<crate::ssh::SshKey>,
        at: usize,
        plan: Result<crate::ssh::Change, String>,
    },
    /// ADR-042: a change of admins in the open group, to confirm.
    Admin(AdminChange, Ed25519Key),
    /// Leave the open group?
    LeaveGroup,
    /// Clear the open chat's or group's history on this device?
    ClearHistory,
    /// Delete the marked messages on this device?
    DeleteHere,
    /// PLAN Q4: send the typed text later, or cancel one waiting.
    Later(usize),
    /// PLAN Q4: when to remind us of message `id`, with the highlighted row.
    Remind {
        id: u64,
        row: usize,
    },
    /// ADR-028: this device's link code, to paste on the main device.
    LinkCode(String),
    /// ADR-078: the group's live join code, with copy and revoke.
    GroupCode,
    /// ADR-078: a pasted group code awaiting the nickname and consent.
    JoinGroup {
        code: String,
        nick: Input,
    },
    /// ADR-078: the user's own words about a group member, before sending.
    ReportMember {
        who: Ed25519Key,
        input: Input,
    },
    /// Our devices, with the highlighted row.
    Devices(usize),
    /// A new device's link code being pasted.
    AddDevice(Input),
    /// The fingerprint to compare on both screens, for own device `i`.
    Link(usize),
    /// Remove this device?
    RemoveDevice(Ed25519Key),
    /// A device's new label, seen only by our own devices.
    RenameDevice(Ed25519Key, Input),
}

pub struct PollForm {
    pub fields: Vec<Input>,
    pub at: usize,
    pub multi: bool,
    pub error: String,
}

impl Default for PollForm {
    fn default() -> Self {
        Self {
            fields: vec![Input::default(); 3],
            at: 0,
            multi: false,
            error: String::new(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PollTarget {
    pub group: [u8; 16],
    pub author: Option<Ed25519Key>,
    pub id: u64,
}

pub struct EventForm {
    pub fields: Vec<Input>,
    pub at: usize,
    pub error: String,
}

impl Default for EventForm {
    fn default() -> Self {
        Self {
            fields: vec![Input::default(); 4],
            at: 0,
            error: String::new(),
        }
    }
}

pub const NEW_POLL_KEY: u8 = 99;
pub const NEW_EVENT_KEY: u8 = 98;

/// What Enter does with the typed text (ADR-025).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Compose {
    #[default]
    New,
    /// An answer to this message; `theirs`: the contact's.
    Reply(Ref),
    /// An answer to the root of the open thread, by key.
    Thread(MsgKey),
    /// New text for our message with this id.
    Edit(u64),
}

/// Vim-style key state in the TUI; runtime only, the setting lives in `Settings`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VimState {
    pub mode: VimMode,
    pub target: VimTarget,
    pending_g: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum VimMode {
    #[default]
    Normal,
    Insert,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum VimTarget {
    List,
    #[default]
    History,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Share {
    /// Works once.
    Once,
    /// Reusable until renewed.
    Public,
    /// Works once, from a new identity of its own.
    Incognito,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Doc {
    Keys,
    Manual,
    News,
}

/// The AI tab of the settings window.
pub const AI_TAB: usize = 4;

/// Tabs of the settings window.
pub const TABS: [&str; 6] = [
    "theme",
    "notifications",
    "interface",
    "security",
    "ai",
    "emoji",
];

#[derive(Clone, Copy)]
enum AiRow {
    Create,
    Preset(termchat_engine::ai::Preset),
    Contact(usize),
}
/// Mouse-only keys: a click on settings row `i` is `F(ROW_KEY + i)`, on tab
/// `i` it is `F(TAB_KEY + i)`. No keyboard has these.
pub const ROW_KEY: u8 = 100;
pub const TAB_KEY: u8 = 200;

/// A new-message card in the corner. Shows a name, never the text (ADR-008).
pub struct Toast {
    pub key: Ed25519Key,
    pub text: String,
    pub until: Instant,
}

const MAX_TOASTS: usize = 4;
const TOAST_FOR: Duration = Duration::from_secs(5);
/// A click on card `i` is `F(TOAST_KEY + i)`.
pub const TOAST_KEY: u8 = 150;

pub struct Main {
    pub engine: Box<Engine>,
    pub selected: usize,
    /// History rows scrolled up from the bottom.
    pub scroll: usize,
    pub input: Input,
    completion: Option<commands::Cycle>,
    pub popup: Option<Popup>,
    /// New messages (`false`) and requests (`true`) to tell the user about.
    pub alerts: Vec<(Ed25519Key, bool)>,
    /// PLAN Q4: a reminder came due; the sound and notification are owed.
    pub rang: bool,
    pub status: String,
    /// The message picked with Shift+Up or Ctrl+N, by index (ADR-025).
    pub picked: Option<usize>,
    /// `picked` and its message's key when last seen: rows move as older
    /// messages expire (audit 2026-12-12, finding 4).
    picked_key: Option<(usize, MsgKey)>,
    /// Messages marked with Space to delete on this device, by id: rows
    /// move as older messages expire.
    pub marked: Vec<Ref>,
    /// ADR-046 amendment 1: which notes Notes shows.
    pub note_filter: NoteFilter,
    pub compose: Compose,
    pub thread: Option<MsgKey>,
    /// The group's own text while a thread is open: the two fields stay apart.
    group_input: Option<Input>,
    /// What was typed in the last closed thread, for when it opens again.
    thread_draft: Option<(MsgKey, Input)>,
    pub threads: Option<ThreadIndex>,
    /// ADR-074: the open group's channel, `#general` unless one was chosen.
    pub feed: engine::GroupFeed,
    pub folded_groups: std::collections::HashSet<[u8; 16]>,
    pub tree_cursor: Option<crate::ui::GroupRow>,
    pub vim: VimState,
    pub idle: Idle,
    path: PathBuf,
    /// Everything was erased; the app returns to the first-run screen with this note.
    wiped: Option<String>,
    /// Set up only to be linked: show the link code once the relay is reached.
    linking: bool,
}

pub use crate::engine::now;

/// Shown after "y the same" until the other screen agrees too.
const LINK_CONFIRMED: &str = "confirmed: linking finishes when the other screen agrees";

/// Text pasted into the message box: safe like a message, but tabs stay,
/// so pasted code keeps its indentation.
fn pasted(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let kept: Vec<_> = text.split('\t').map(engine::clean_text).collect();
    kept.join("\t")
}

impl App {
    pub fn new(path: PathBuf) -> Self {
        let screen = match path.exists() {
            true => Screen::Unlock(Unlock::default()),
            false => {
                let _ = data::remove_tor_dir(&path);
                Screen::Setup(Form::new(Kind::Setup))
            }
        };
        Self {
            screen,
            settings: Settings::load(&settings::path(&path)),
            hits: RefCell::default(),
            drag: false,
            focused: None,
            toasts: Vec::new(),
            last_sound: None,
            path,
            quit: false,
        }
    }

    /// The terminal window title: an unread count, never a name (ADR-008).
    pub fn title(&self) -> String {
        let unread: usize = match &self.screen {
            Screen::Main(m) => m
                .engine
                .data
                .contacts
                .iter()
                .filter(|c| !c.own)
                .map(|c| c.unread)
                .sum(),
            _ => 0,
        };
        match unread {
            0 => "termchat.app".into(),
            n => format!("termchat.app ({n})"),
        }
    }

    /// After a wipe the device must look freshly installed, theme included.
    fn wiped(&mut self, note: String) {
        self.settings = Settings::default();
        self.toasts.clear();
        let mut form = Form::new(Kind::Setup);
        form.error = note;
        self.screen = Screen::Setup(form);
    }

    /// Every frame handed to the relay was answered, or nothing is unlocked.
    pub fn all_answered(&self) -> bool {
        match &self.screen {
            Screen::Main(m) => m.engine.all_answered(),
            _ => true,
        }
    }

    /// Next relay event while unlocked; never resolves otherwise.
    pub async fn relay_event(&mut self) -> RelayEvent {
        if let Screen::Main(m) = &mut self.screen
            && let Some(ev) = m.engine.events.recv().await
        {
            return ev;
        }
        std::future::pending().await
    }

    pub fn on_relay(&mut self, ev: RelayEvent) {
        let Screen::Main(m) = &mut self.screen else {
            return;
        };
        m.on_relay(ev);
        if let Some(note) = m.wiped.take() {
            return self.wiped(note);
        }
        m.resort();
        for (key, request) in std::mem::take(&mut m.alerts) {
            // Already in front of the user's eyes.
            let open = m.current().is_some_and(|c| c.key == key);
            if open && self.focused != Some(false) {
                continue;
            }
            let Some(c) = m.engine.index(&key).map(|i| &m.engine.data.contacts[i]) else {
                continue;
            };
            let what = if request {
                "contact request"
            } else {
                "new message"
            };
            if self.toasts.len() >= MAX_TOASTS {
                self.toasts.remove(0);
            }
            self.toasts.push(Toast {
                key,
                text: format!("{what} · {}", crate::ui::name(m, c)),
                until: Instant::now() + TOAST_FOR,
            });
            chime(&mut self.last_sound, &self.settings, self.focused);
        }
    }

    pub fn on_tick(&mut self) {
        self.toasts.retain(|t| t.until > Instant::now());
        if let Screen::Main(m) = &mut self.screen {
            if m.idle.elapsed() >= self.settings.lock_after() {
                self.lock();
            } else {
                m.engine.tick();
                m.absorb();
                if std::mem::take(&mut m.rang) {
                    chime(&mut self.last_sound, &self.settings, self.focused);
                }
                if m.linking
                    && m.popup.is_none()
                    && let Ok(code) = m.engine.link_code()
                {
                    m.linking = false;
                    m.status.clear();
                    m.popup = Some(Popup::LinkCode(code));
                }
                if let Some(note) = m.wiped.take() {
                    self.wiped(note);
                }
            }
        }
    }

    /// Input in an unlocked app: `true` if it came too late, and the app locked.
    fn idle_lock(&mut self) -> bool {
        let limit = self.settings.lock_after();
        let late = match &mut self.screen {
            Screen::Main(m) => !m.idle.touch(limit),
            _ => false,
        };
        if late {
            self.lock();
        }
        late
    }

    pub fn on_key(&mut self, k: KeyEvent) {
        if self.idle_lock() {
            return;
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && matches!(k.code, KeyCode::Char('c' | 'q')) {
            if let Screen::Main(m) = &mut self.screen {
                m.persist();
            }
            self.quit = true;
            return;
        }
        match &mut self.screen {
            Screen::Setup(f) if ctrl && k.code == KeyCode::Char('b') && f.kind == Kind::Setup => {
                self.screen = Screen::Setup(Form::new(Kind::Restore));
            }
            Screen::Setup(f) if ctrl && k.code == KeyCode::Char('l') && f.kind == Kind::Setup => {
                match setup_for_link(f, &self.path) {
                    Ok(main) => self.screen = Screen::Main(main),
                    Err(e) => f.error = e,
                }
            }
            Screen::Setup(f) => match f.on_key(k) {
                Action::Cancel if f.kind == Kind::Restore => {
                    self.screen = Screen::Setup(Form::new(Kind::Setup))
                }
                Action::Submit if f.kind == Kind::Restore => {
                    let password = f.fields[1].take();
                    let result = engine::restore(
                        &self.path,
                        &form::expand(&f.fields[0]),
                        password.as_bytes(),
                    );
                    match result {
                        Ok(Unlocked::Open(engine)) => {
                            self.screen = Screen::Main(Main::new(engine, &self.path))
                        }
                        Ok(Unlocked::Wiped) => self.wiped(String::new()),
                        Err(e) => f.error = e,
                    }
                }
                Action::Submit => match setup(f, &self.path) {
                    Ok(main) => self.screen = Screen::Main(main),
                    Err(e) => f.error = e,
                },
                _ => {}
            },
            Screen::Unlock(u) => match u.on_key(k, &self.path) {
                Unlocking::Stay => {}
                Unlocking::Open(main) => self.screen = Screen::Main(main),
                Unlocking::Wiped => self.wiped(String::new()),
            },
            Screen::Main(m) => {
                let hits = self.hits.borrow().clone();
                let pager = matches!(
                    m.popup,
                    Some(Popup::Pager { .. } | Popup::Poll { .. } | Popup::ModLog(_))
                );
                let scrollable = pager || matches!(m.popup, Some(Popup::Links { .. }));
                let view = if scrollable { hits.pager } else { hits.history };
                let page = isize::try_from(view.height.max(2) - 1).unwrap_or(1);
                let by = match k.code {
                    KeyCode::PageUp => Some(page),
                    KeyCode::PageDown => Some(-page),
                    KeyCode::Up if pager => Some(1),
                    KeyCode::Down if pager => Some(-1),
                    _ => None,
                };
                if ctrl && k.code == KeyCode::Char('k') {
                    self.lock();
                } else if let KeyCode::F(f) = k.code
                    && (TOAST_KEY..TOAST_KEY + 10).contains(&f)
                {
                    // A click on a card opens that chat.
                    let i = usize::from(f - TOAST_KEY);
                    if i < self.toasts.len() {
                        let toast = self.toasts.remove(i);
                        if let Some(at) = m.engine.index(&toast.key) {
                            m.select(at);
                        }
                    }
                } else if let Some(by) = by.filter(|_| scrollable || m.popup.is_none()) {
                    scroll(m, by, &hits);
                } else {
                    let vim_escape = self.settings.vim_keys
                        && m.popup.is_none()
                        && m.vim.mode == VimMode::Insert
                        && k.code == KeyCode::Esc;
                    let vim = if vim_escape {
                        m.vim_normal();
                        true
                    } else {
                        self.settings.vim_keys
                            && m.popup.is_none()
                            && m.on_vim_key(k, ctrl, &hits, self.settings.show_formatting)
                    };
                    if vim {
                        m.absorb();
                        m.remember_pick();
                    } else {
                        if m.popup.is_none() && m.picked.is_none() && m.tree_key(k, &hits) {
                            return;
                        }
                        m.on_key(k, ctrl, &mut self.settings);
                    }
                    m.resort();
                    if let Some(note) = m.wiped.take() {
                        self.wiped(note);
                    }
                }
            }
        }
    }

    /// Clicks act like the key a button shows, so the mouse adds no new paths.
    pub fn on_mouse(&mut self, e: MouseEvent) {
        if self.idle_lock() {
            return;
        }
        let at = Position::new(e.column, e.row);
        let hits = self.hits.borrow().clone();
        let left = MouseEventKind::Down(MouseButton::Left);
        if e.kind == left
            && let Some((_, k)) = hits.keys.iter().find(|(r, _)| r.contains(at))
        {
            return self.on_key(*k);
        }
        let Screen::Main(m) = &mut self.screen else {
            if hits
                .window
                .is_some_and(|w| e.kind == left && !w.contains(at))
            {
                self.on_key(KeyEvent::from(KeyCode::Esc));
            }
            return;
        };
        if let Some(w) = hits.window {
            match e.kind {
                MouseEventKind::ScrollUp => scroll(m, 3, &hits),
                MouseEventKind::ScrollDown => scroll(m, -3, &hits),
                _ if e.kind == left && !w.contains(at) => self.on_key(KeyEvent::from(KeyCode::Esc)),
                _ => {}
            }
            return;
        }
        let row = |r: ratatui::layout::Rect| hits.list_offset + usize::from(at.y - r.y);
        if e.kind == left
            && let Some((_, target)) = hits.polls.iter().find(|(r, _)| r.contains(at))
        {
            if m.poll_row(*target).is_some() {
                m.open_poll(*target);
            } else if m.event_row(*target).is_some() {
                m.open_event(*target);
            }
            return;
        }
        if e.kind == left
            && let Some((_, target)) = hits.threads.iter().find(|(r, _)| r.contains(at))
        {
            m.open_thread(*target);
            return;
        }
        match e.kind {
            MouseEventKind::Down(MouseButton::Left) if hits.list.contains(at) => {
                m.list_row(&hits, row(hits.list), true)
            }
            MouseEventKind::Down(MouseButton::Right) if hits.list.contains(at) => {
                m.list_row(&hits, row(hits.list), true);
                if row(hits.list) < m.engine.data.people() && m.current().is_some() {
                    m.popup = Some(Popup::Actions(0));
                }
            }
            MouseEventKind::Down(MouseButton::Left) if hits.edge == Some(at.x) => self.drag = true,
            MouseEventKind::Drag(MouseButton::Left) if self.drag => {
                self.settings.sidebar = (e.column + 1).clamp(18, 40);
            }
            MouseEventKind::Up(MouseButton::Left) if self.drag => {
                self.drag = false;
                if let Err(e) = self.settings.save(&settings::path(&self.path)) {
                    m.status = format!("cannot save settings: {e}");
                }
            }
            MouseEventKind::ScrollUp if hits.list.contains(at) => {
                m.list_row(&hits, hits.focus.saturating_add_signed(-1), false)
            }
            MouseEventKind::ScrollDown if hits.list.contains(at) => {
                m.list_row(&hits, hits.focus.saturating_add_signed(1), false)
            }
            MouseEventKind::ScrollUp => scroll(m, 3, &hits),
            MouseEventKind::ScrollDown => scroll(m, -3, &hits),
            _ => {}
        }
    }

    /// Bracketed paste: the text goes into the active field as text only.
    /// Control characters are dropped so a pasted string cannot act as keys.
    pub fn on_paste(&mut self, text: &str) {
        if self.idle_lock() {
            return;
        }
        let vim_keys = self.settings.vim_keys;
        let plain: String = text.chars().filter(|c| !c.is_control()).collect();
        match &mut self.screen {
            Screen::Setup(f) => f.paste(&plain),
            Screen::Unlock(u) => u.input.insert(&plain),
            Screen::Main(m) => {
                m.completion = None;
                let blocked = m.composer_blocked();
                match &mut m.popup {
                    Some(
                        Popup::Add(s)
                        | Popup::MentionLabels(_, s)
                        | Popup::ChannelName(_, s, _)
                        | Popup::Rename(s)
                        | Popup::Incognito(s)
                        | Popup::SendOnce(s)
                        | Popup::Search(s)
                        | Popup::NewGroup(s),
                    ) => s.insert(&plain),
                    Some(Popup::JoinGroup { nick, .. }) => nick.insert(&plain),
                    Some(Popup::ReportMember { input, .. }) => input.insert(&plain),
                    Some(Popup::SearchAll(state)) => {
                        state.input.insert(&plain);
                        refresh_search_all(&m.engine, state);
                    }
                    Some(Popup::GroupProfile { nick, .. }) => nick.insert(&plain),
                    Some(Popup::SetStatus { text, .. }) => text.insert(&plain),
                    Some(Popup::NewPoll(form)) => form.fields[form.at].insert(&plain),
                    Some(Popup::NewEvent(form)) => form.fields[form.at].insert(&plain),
                    Some(Popup::ChangeEvent { form, .. }) => form.fields[form.at].insert(&plain),
                    // One bridge per pasted line; terminals often paste `\r` for a newline.
                    Some(Popup::Bridges { lines, .. }) => lines.extend(
                        text.split(['\r', '\n'])
                            .map(|l| l.chars().filter(|c| !c.is_control()).collect::<String>())
                            .map(|l| l.trim().to_string())
                            .filter(|l| !l.is_empty()),
                    ),
                    Some(Popup::Form(f)) => f.paste(&plain),
                    Some(_) => {}
                    None if blocked => {}
                    None => {
                        if vim_keys {
                            m.vim_insert();
                        }
                        m.input.insert(&pasted(text));
                    }
                }
            }
        }
    }

    /// Saves and drops every key and message from memory.
    pub fn lock(&mut self) {
        if let Screen::Main(m) = &mut self.screen {
            m.persist();
        }
        // They carry names.
        self.toasts.clear();
        self.screen = Screen::Unlock(Unlock::default());
    }
}

/// A device that will join an identity on another one (ADR-028): the same
/// keys and relay as a new identity, but no nickname to make up, and its
/// link code as soon as the relay is reached.
fn setup_for_link(f: &Form, path: &Path) -> Result<Box<Main>, String> {
    let setup = setup_of(f, NEW_DEVICE_NICKNAME)?;
    let mut main = Main::new(Engine::setup(path, &setup)?, path);
    main.linking = true;
    main.status = "reaching the relay for your link code…".into();
    Ok(main)
}

fn setup(f: &Form, path: &Path) -> Result<Box<Main>, String> {
    let setup = setup_of(f, f.fields[3].trim())?;
    let mut main = Main::new(Engine::setup(path, &setup)?, path);
    main.popup = Some(Popup::Notice(
        "Welcome. Click a contact to open the chat, right-click it for actions;\nCtrl+P opens the menu (settings, keys, manual), ? lists the keys.\n\nFirst, back up your identity: Ctrl+P, then b.\nWithout a backup, a lost device means a lost identity.".into(),
    ));
    Ok(main)
}

fn setup_of<'a>(f: &'a Form, nickname: &'a str) -> Result<Setup<'a>, String> {
    let tor = match f.fields[2].trim().to_lowercase().as_str() {
        "y" | "yes" => true,
        "n" | "no" => false,
        _ => return Err("Use Tor: answer y or n".into()),
    };
    let onion = f.fields[1].trim();
    let setup = Setup {
        relay_url: f.fields[0].trim(),
        onion_url: (!onion.is_empty()).then_some(onion),
        tor,
        nickname,
        password: f.new_password(4)?,
    };
    Ok(setup)
}

pub enum Unlocking {
    Stay,
    Open(Box<Main>),
    /// The duress password was entered and the data is gone.
    Wiped,
}

impl Unlock {
    fn on_key(&mut self, k: KeyEvent, path: &Path) -> Unlocking {
        if !self.input.on_key(k) {
            return Unlocking::Stay;
        }
        let result = Engine::unlock(path, self.input.as_bytes());
        self.input = Input::default();
        match result {
            Ok(Unlocked::Open(engine)) => Unlocking::Open(Main::new(engine, path)),
            Ok(Unlocked::Wiped) => Unlocking::Wiped,
            Err(e) => {
                self.error = e;
                Unlocking::Stay
            }
        }
    }
}

impl Main {
    fn new(engine: Box<Engine>, path: &Path) -> Box<Self> {
        let mut main = Box::new(Self {
            engine,
            selected: 0,
            scroll: 0,
            input: Input::default(),
            completion: None,
            popup: None,
            alerts: Vec::new(),
            rang: false,
            status: String::new(),
            picked: None,
            picked_key: None,
            marked: Vec::new(),
            note_filter: NoteFilter::All,
            compose: Compose::New,
            thread: None,
            group_input: None,
            thread_draft: None,
            threads: None,
            feed: engine::GroupFeed::default(),
            folded_groups: Default::default(),
            tree_cursor: None,
            vim: VimState::default(),
            idle: Idle::default(),
            path: path.to_owned(),
            wiped: None,
            linking: false,
        });
        main.absorb();
        main.resort();
        main.load_draft();
        main
    }

    fn public_invite(&mut self, renew: bool) -> Option<Popup> {
        match self.engine.public_invite(renew) {
            Ok(text) => Some(Popup::Invite {
                text,
                kind: Share::Public,
            }),
            Err(e) => {
                self.status = e;
                None
            }
        }
    }

    fn close_thread(&mut self) {
        self.completion = None;
        // An edit or answer started in the thread ends with it: the group's
        // text must never go out as that edit.
        if matches!(self.compose, Compose::Edit(_)) {
            self.input = Input::default();
        }
        self.compose = Compose::New;
        if let Some(key) = self.thread.take() {
            let group = self.group_input.take().unwrap_or_default();
            self.thread_draft = Some((key, std::mem::replace(&mut self.input, group)));
        }
    }

    /// Group threads (W2); a direct chat keeps plain answers.
    fn refresh_threads(&mut self) {
        self.threads = self
            .group_index()
            .and_then(|g| self.engine.group_threads(g));
        let Some(key) = self.thread else {
            return;
        };
        if self.thread_rows(key).is_empty() {
            self.close_thread();
        }
    }

    /// The open thread's rows, root first.
    pub fn thread_rows(&self, key: MsgKey) -> Vec<usize> {
        let msgs = self.messages();
        match (key.row(msgs), &self.threads) {
            (Some(row), Some(index)) => index.rows(row, msgs),
            _ => Vec::new(),
        }
    }

    /// Opens the thread of message `at`, or starts one on it.
    /// ADR-064: the pinned message of the open chat or group, if it shows.
    pub fn pinned(&self) -> Option<(MsgKey, String)> {
        let (msgs, pin) = match (self.group_index(), self.current().is_some()) {
            (Some(g), _) => {
                let group = &self.engine.data.groups[g];
                (&group.messages, group.pin)
            }
            (None, true) => {
                let c = &self.engine.data.contacts[self.selected];
                (&c.messages, c.pin)
            }
            _ => return None,
        };
        let row = termchat_engine::data::pinned_row(msgs, pin.as_ref()?)?;
        let m = &msgs[row];
        let text = engine::clean_text(
            &m.file
                .as_ref()
                .map_or_else(|| m.text.clone(), |f| f.label()),
        );
        Some((MsgKey::of(m), text))
    }

    /// ADR-064: to the pinned message; a thread reply opens its thread.
    pub fn jump_to_pin(&mut self) {
        let key = match (self.group_index(), self.current().is_some()) {
            (Some(g), _) => self.engine.group_pin_view(g),
            (None, true) => self.engine.pin_view(self.selected),
            _ => None,
        };
        let Some(key) = key else {
            self.status = "nothing is pinned".into();
            return;
        };
        let Some(at) = key.row(self.messages()) else {
            self.status = "the pinned message is gone".into();
            return;
        };
        if let Some(g) = self.group_index() {
            let feed = self.feed_of(g, at);
            if feed != self.feed {
                self.switch_feed(feed);
            }
        }
        let in_thread = self.threads.as_ref().is_some_and(|t| t.in_thread(at));
        if in_thread {
            self.open_thread(at);
        } else {
            self.thread = None;
            self.picked = Some(at);
        }
    }

    /// ADR-071: opens the hit's conversation at exactly its message. False:
    /// the conversation or message is gone; nothing else is substituted.
    fn open_search_hit(&mut self, hit: &Hit) -> bool {
        match hit.chat {
            HitChat::Contact(key) => {
                let Some(i) = self
                    .engine
                    .data
                    .contacts
                    .iter()
                    .take(self.engine.data.people())
                    .position(|c| c.key == key)
                else {
                    return false;
                };
                let msgs = &self.engine.data.contacts[i].messages;
                let Some(row) = hit_row(msgs, &hit.key, hit.row) else {
                    return false;
                };
                // Global search includes Notes hidden by the filter. Opening
                // one must show it, or there is no message to highlight.
                let show_all = self.engine.data.contacts[i].notes
                    && !engine::note_shown(&msgs[row], &self.note_filter);
                self.select(i);
                if show_all {
                    self.note_filter = NoteFilter::All;
                }
                self.picked = Some(row);
                true
            }
            HitChat::Group(id) => {
                let Some(g) = self.engine.data.groups.iter().position(|g| g.id == id) else {
                    return false;
                };
                let msgs = &self.engine.data.groups[g].messages;
                let Some(row) = hit_row(msgs, &hit.key, hit.row) else {
                    return false;
                };
                let in_thread = self
                    .engine
                    .group_threads(g)
                    .as_ref()
                    .is_some_and(|t| t.in_thread(row));
                let at = self.engine.data.people() + g;
                let feed = self.engine.data.groups[g].feed_of(&msgs[row]);
                // Opened in its own channel: #general's unread stays unread
                // (audit 2026-12-12, finding 11).
                self.select_in(at, feed);
                self.refresh_threads();
                if in_thread {
                    self.open_thread(row);
                }
                self.picked = Some(row);
                true
            }
        }
    }

    pub fn open_thread(&mut self, at: usize) {
        self.completion = None;
        let msgs = self.messages();
        let root = self
            .threads
            .as_ref()
            .and_then(|index| index.rows(at, msgs).first().copied());
        let Some(msg) = root.and_then(|root| msgs.get(root)) else {
            self.status = "no thread here".into();
            return;
        };
        let key = MsgKey::of(msg);
        // Already in it: what is typed there stays, only an edit gives way.
        if self.thread == Some(key) {
            if matches!(self.compose, Compose::Edit(_)) {
                self.input = Input::default();
            }
            self.compose = Compose::Thread(key);
            self.picked = None;
            return;
        }
        if self.thread.is_none() {
            self.group_input = Some(std::mem::take(&mut self.input));
        }
        self.input = match self.thread_draft.take() {
            Some((k, typed)) if k == key => typed,
            other => {
                self.thread_draft = other;
                Input::default()
            }
        };
        self.thread = Some(key);
        self.compose = Compose::Thread(key);
        self.picked = None;
        self.scroll = 0;
    }

    /// Takes in what the engine reported since the last call.
    fn absorb(&mut self) {
        // The picked message moved, or went: follow it, never its old row.
        if let Some((row, key)) = self.picked_key
            && self.picked == Some(row)
            && self.messages().get(row).map(MsgKey::of) != Some(key)
        {
            self.picked = key.row(self.messages());
        }
        self.refresh_threads();
        // An open group feed is read as it comes (ADR-074).
        if let Some(g) = self.group_index() {
            if self.engine.open_group_feed(g, self.feed).is_err() {
                // The open channel was removed: back to #general (ADR-074, section 7).
                self.switch_feed(engine::GroupFeed::default());
                self.status = "the channel is no longer available".into();
            }
        } else {
            self.engine.close_group_feed();
        }
        // The link is done or gone: the "confirmed, waiting" line has said its piece.
        if self.status.starts_with(LINK_CONFIRMED) && self.engine.pending_link().is_none() {
            self.status.clear();
        }
        // ADR-028: a device waiting for the fingerprint check asks at once,
        // over its own link code, which has done its job.
        if matches!(self.popup, None | Some(Popup::LinkCode(_)))
            && let Some(i) = self.engine.pending_link()
        {
            self.popup = Some(Popup::Link(i));
        }
        for h in std::mem::take(&mut self.engine.happened) {
            match h {
                Happened::Alert { key, request } => self.alerts.push((key, request)),
                Happened::Note(n) => self.status = n,
                Happened::Notice(n) => self.popup = Some(Popup::Notice(n)),
                // The list shows a group's unread count; no bell for groups yet.
                Happened::GroupAlert { .. } => {}
                Happened::Reminder { key, .. } => {
                    if let Some(c) = self
                        .engine
                        .index(&key)
                        .map(|i| &self.engine.data.contacts[i])
                    {
                        self.status = format!("reminder · {}", crate::ui::name(self, c));
                        self.rang = true;
                    }
                }
                Happened::GroupReminder { group, .. } => {
                    if let Some(g) = self.engine.data.groups.iter().find(|g| g.id == group) {
                        self.status = format!("reminder · # {}", engine::clean(g.name()));
                        self.rang = true;
                    }
                }
                Happened::Wiped(n) => self.wiped = Some(n),
                Happened::WipeAnyway(why) => self.popup = Some(Popup::WipeAnyway(why)),
                Happened::Invite(text) => {
                    if self.status == MAKING_IDENTITY {
                        self.status.clear();
                    }
                    self.popup = Some(Popup::Invite {
                        text,
                        kind: Share::Incognito,
                    })
                }
            }
        }
        self.remember_pick();
    }

    /// Most recent first; the open chat stays open while rows move.
    fn resort(&mut self) {
        let open = self.current().map(|c| c.key);
        let group = self.current_group().map(|g| g.id);
        self.engine.resort();
        if let Some(i) = open.and_then(|k| self.engine.index(&k)) {
            self.selected = i;
        }
        // A new contact pushes the groups down; the open one stays open.
        if let Some(g) =
            group.and_then(|id| self.engine.data.groups.iter().position(|g| g.id == id))
        {
            self.selected = self.engine.data.people() + g;
        }
    }

    fn persist(&mut self) {
        self.stash_draft();
        self.engine.persist();
        self.absorb();
    }

    /// ADR-046 amendment 1: Notes is drawn on top of the list, though its
    /// index is the last of the people. Index to row on screen.
    pub fn to_row(&self, i: usize) -> usize {
        match self.engine.notes() {
            Some(n) if i == n => 0,
            Some(n) if i < n => i + 1,
            _ => i,
        }
    }

    /// Row on screen to index.
    pub fn from_row(&self, r: usize) -> usize {
        match self.engine.notes() {
            Some(n) if r == 0 => n,
            Some(n) if r <= n => r - 1,
            _ => r,
        }
    }

    fn list_row(&mut self, hits: &Hits, row: usize, activate: bool) {
        let Some(offset) = row.checked_sub(self.engine.data.people()) else {
            return self.select(self.from_row(row));
        };
        let Some(&target) = hits.groups.get(offset) else {
            return;
        };
        let Some(g) = self
            .engine
            .data
            .groups
            .iter()
            .position(|g| g.id == target.id)
        else {
            return;
        };
        let at = self.engine.data.people() + g;
        if !target.tree {
            self.select(at);
        } else if !activate {
            self.tree_cursor = Some(target);
        } else if let Some(feed) = target.feed {
            self.select_in(at, feed);
        } else {
            if !self.folded_groups.remove(&target.id) {
                self.folded_groups.insert(target.id);
            }
            self.tree_cursor = Some(target);
        }
    }

    fn tree_key(&mut self, k: KeyEvent, hits: &Hits) -> bool {
        if !k.modifiers.is_empty() || hits.groups.is_empty() {
            self.tree_cursor = None;
            return false;
        }
        match k.code {
            KeyCode::Up | KeyCode::Down => {
                let d = if k.code == KeyCode::Up { -1 } else { 1 };
                let row = hits.focus.saturating_add_signed(d);
                self.list_row(hits, row, false);
            }
            KeyCode::Enter if self.tree_cursor.is_some() => {
                if self
                    .tree_cursor
                    .take()
                    .is_some_and(|r| hits.groups.contains(&r))
                {
                    self.list_row(hits, hits.focus, true);
                }
            }
            KeyCode::Esc if self.tree_cursor.is_some() => self.tree_cursor = None,
            KeyCode::Left | KeyCode::Right
                if self.tree_cursor.is_some() || self.input.is_empty() =>
            {
                let Some(row) = hits
                    .focus
                    .checked_sub(self.engine.data.people())
                    .and_then(|at| hits.groups.get(at))
                    .filter(|r| r.tree)
                else {
                    return false;
                };
                if k.code == KeyCode::Left {
                    self.folded_groups.insert(row.id);
                } else {
                    self.folded_groups.remove(&row.id);
                }
                self.tree_cursor = Some(crate::ui::GroupRow { feed: None, ..*row });
            }
            _ => {
                self.tree_cursor = None;
                return false;
            }
        }
        true
    }

    /// The index `d` rows down (up if negative) from the selected one.
    fn step(&self, d: isize) -> usize {
        let row = self.to_row(self.selected).saturating_add_signed(d);
        self.from_row(row)
    }

    /// The unsent text of the open chat or group, where its draft is kept.
    fn draft_slot(&mut self) -> Option<&mut String> {
        let n = self.engine.data.people();
        match self.selected.checked_sub(n) {
            None => self
                .engine
                .data
                .contacts
                .get_mut(self.selected)
                .map(|c| &mut c.draft),
            Some(g) => self.engine.data.groups.get_mut(g).map(|g| &mut g.draft),
        }
    }

    /// Text being typed becomes the open chat's draft; an edit of a sent
    /// message does not.
    fn stash_draft(&mut self) {
        let text = match (&self.group_input, self.compose) {
            (Some(group), _) => group.to_string(),
            (None, Compose::Edit(_)) => String::new(),
            (None, _) => self.input.to_string(),
        };
        if let Some(g) = self.group_index() {
            // ADR-074: one draft per channel; the former view takes none.
            if let Some(channel) = self.feed.channel() {
                self.engine.data.groups[g].set_channel_draft(channel, text);
            }
        } else if let Some(draft) = self.draft_slot() {
            *draft = text;
        }
    }

    fn load_draft(&mut self) {
        let text = match self.group_index() {
            Some(g) => self.feed.channel().map_or_else(String::new, |channel| {
                self.engine.data.groups[g]
                    .channel_draft(&channel)
                    .to_owned()
            }),
            None => self.draft_slot().map(|d| d.clone()).unwrap_or_default(),
        };
        self.input = Input::from(text.as_str());
    }

    /// ADR-074: opens another feed of the open group. The typed text stays
    /// with its channel; a thread or an answer in progress ends.
    pub fn switch_feed(&mut self, feed: engine::GroupFeed) {
        let Some(g) = self.group_index() else { return };
        self.close_thread();
        self.stash_draft();
        self.feed = feed;
        self.compose = Compose::New;
        self.picked = None;
        self.scroll = 0;
        self.load_draft();
        let _ = self.engine.open_group_feed(g, feed);
    }

    /// The feed a group row lives in.
    fn feed_of(&self, g: usize, row: usize) -> engine::GroupFeed {
        let group = &self.engine.data.groups[g];
        group
            .messages
            .get(row)
            .map_or(self.feed, |m| group.feed_of(m))
    }

    /// ADR-074: the open group's channel list: active channels, `#general`
    /// first, then one row for former channels when they have history.
    pub fn channel_rows(&self) -> Vec<(engine::GroupFeed, engine::ChannelInfo)> {
        self.group_index()
            .map(|g| self.engine.channel_rows(g))
            .unwrap_or_default()
    }

    /// ADR-074 I16: who may be a speaker in `channel` of the open group,
    /// with their names: members who are not admins, when only admins post.
    pub fn speaker_choices(&self, channel: [u8; 16]) -> Vec<(Ed25519Key, String)> {
        let (Some(g), Some(group)) = (self.group_index(), self.current_group()) else {
            return Vec::new();
        };
        self.engine
            .speaker_choices(g, channel)
            .into_iter()
            .map(|k| {
                (
                    k,
                    group
                        .display_name_of(&k)
                        .unwrap_or_else(|| "someone".into()),
                )
            })
            .collect()
    }

    /// ADR-074: whether row `n` of the open chat is in the open feed.
    pub fn in_feed(&self, n: usize) -> bool {
        self.current_group()
            .is_none_or(|g| g.messages.get(n).is_some_and(|m| self.feed.shows(g, m)))
    }

    fn on_relay(&mut self, ev: RelayEvent) {
        self.engine.open = self.current().map(|c| c.key);
        self.engine.on_relay(ev);
        // A first contact shows up already open.
        if let Some(c) = self.engine.data.contacts.get_mut(self.selected) {
            c.unread = 0;
        }
        self.absorb();
    }

    pub fn current(&self) -> Option<&Contact> {
        // Our own devices (ADR-028) come after the people and are never open.
        let people = &self.engine.data.contacts[..self.engine.data.people()];
        people.get(self.selected)
    }

    fn on_key(&mut self, k: KeyEvent, ctrl: bool, settings: &mut Settings) {
        if settings.vim_keys
            && self.popup.is_none()
            && self.vim.mode == VimMode::Insert
            && k.code == KeyCode::Esc
        {
            self.vim_normal();
            self.absorb();
            self.remember_pick();
            return;
        }
        let compose = std::mem::discriminant(&self.compose);
        self.on_key_inner(k, ctrl, settings);
        // `r` or `e` on a picked message starts an answer or an edit: type it.
        if settings.vim_keys
            && compose != std::mem::discriminant(&self.compose)
            && !matches!(self.compose, Compose::New)
        {
            self.vim_insert();
        }
        self.remember_pick();
    }

    pub fn replies_only(&self) -> bool {
        self.group_index()
            .zip(self.feed.channel())
            .is_some_and(|(g, id)| self.engine.group_replies_only(g, id))
    }

    /// ADR-074 I16: the open channel's slow mode as it holds us.
    pub fn slow(&self) -> Option<(u16, Option<u64>)> {
        self.group_index()
            .zip(self.feed.channel())
            .and_then(|(g, id)| self.engine.group_slow(g, id))
    }

    pub fn composer_blocked(&self) -> bool {
        self.thread.is_none() && self.replies_only()
    }

    /// Where new content goes: the open channel. Former channels take none
    /// (audit 2026-12-12, finding 7).
    fn write_channel(&self) -> Result<[u8; 16], String> {
        self.feed.channel().ok_or_else(|| FORMER_READ_ONLY.into())
    }

    fn remember_pick(&mut self) {
        // A picked message takes the letter keys, so vim mode leaves INSERT.
        if self.picked.is_some() {
            self.vim.mode = VimMode::Normal;
        }
        self.picked_key = self
            .picked
            .and_then(|row| Some((row, MsgKey::of(self.messages().get(row)?))));
    }

    fn vim_rows(&self, hits: &Hits) -> usize {
        self.engine.data.people() + hits.groups.len()
    }

    fn vim_list_row(&mut self, row: usize, hits: &Hits) {
        let rows = self.vim_rows(hits);
        if rows > 0 {
            self.list_row(hits, row.min(rows - 1), false);
        }
    }

    fn vim_list_enter(&mut self, hits: &Hits) {
        if self.vim_rows(hits) == 0 {
            return;
        }
        let row = hits.focus.min(self.vim_rows(hits) - 1);
        let target = row
            .checked_sub(self.engine.data.people())
            .and_then(|at| hits.groups.get(at));
        let header = target.is_some_and(|row| row.tree && row.feed.is_none());
        if let Some(row) = target.filter(|row| row.tree) {
            self.tree_cursor = Some(*row);
        }
        self.tree_key(KeyEvent::from(KeyCode::Enter), hits);
        if !header {
            self.vim_insert();
        }
    }

    fn vim_edge(&mut self, first: bool, hits: &Hits) {
        if self.picked.is_some() {
            let all = self.pickable();
            let at = match first {
                true => all.first(),
                false => all.last(),
            };
            if let Some(&at) = at {
                self.picked = Some(at);
            }
            return;
        }
        match (self.vim.target, first) {
            (VimTarget::List, true) => self.vim_list_row(0, hits),
            (VimTarget::List, false) => {
                let rows = self.vim_rows(hits);
                if rows > 0 {
                    self.vim_list_row(rows - 1, hits);
                }
            }
            (VimTarget::History, true) => self.scroll = hits.max_scroll,
            (VimTarget::History, false) => self.scroll = 0,
        }
    }

    fn vim_insert(&mut self) {
        self.vim.mode = VimMode::Insert;
        self.tree_cursor = None;
        // Typing drops the pick: its action hints would not work in INSERT.
        self.picked = None;
    }

    fn vim_normal(&mut self) {
        self.vim.mode = VimMode::Normal;
        self.vim.pending_g = false;
        self.completion = None;
        self.status.clear();
    }

    fn vim_colon(&mut self) {
        if self.input.is_empty() {
            self.input.insert("/");
            self.vim_insert();
        } else {
            self.status = "input not empty".into();
        }
    }

    /// Keys added by the optional vim mode. `false` lets the usual key path
    /// handle Ctrl shortcuts and the actions of a picked message.
    fn on_vim_key(&mut self, k: KeyEvent, ctrl: bool, hits: &Hits, show_formatting: bool) -> bool {
        if self.vim.mode != VimMode::Normal {
            return false;
        }
        if k.code != KeyCode::Tab {
            self.completion = None;
        }
        self.status.clear();
        let pending_g = self.vim.pending_g;
        self.vim.pending_g = false;
        if ctrl {
            if self.picked.is_some() || self.vim.target == VimTarget::History {
                let half = (hits.history.height.max(2) / 2) as isize;
                match k.code {
                    KeyCode::Char('d') => {
                        scroll(self, -half, hits);
                        return true;
                    }
                    KeyCode::Char('u') => {
                        scroll(self, half, hits);
                        return true;
                    }
                    _ => {}
                }
            }
            return false;
        }
        let simple = k.modifiers.is_empty() || k.modifiers == KeyModifiers::SHIFT;
        if !simple {
            return false;
        }
        if k.code == KeyCode::Char('g') {
            if pending_g {
                self.vim_edge(true, hits);
            } else {
                self.vim.pending_g = true;
            }
            return true;
        }
        if k.code == KeyCode::Char('G') {
            self.vim_edge(false, hits);
            return true;
        }
        match k.code {
            KeyCode::Char('i' | 'a') => {
                self.vim_insert();
                return true;
            }
            KeyCode::Char('/') => {
                self.open_search("");
                return true;
            }
            KeyCode::Char(':') => {
                self.vim_colon();
                return true;
            }
            KeyCode::Char('?') => {
                self.popup = Some(pager(Doc::Keys));
                return true;
            }
            _ => {}
        }

        if self.picked.is_some() {
            match k.code {
                KeyCode::Char(c @ ('j' | 'k')) => {
                    let code = if c == 'j' { KeyCode::Down } else { KeyCode::Up };
                    if let Some(at) = self.picked {
                        self.on_pick_key(at, KeyEvent::from(code), show_formatting);
                    }
                    true
                }
                KeyCode::Enter => {
                    self.vim_insert();
                    true
                }
                _ => false,
            }
        } else {
            match k.code {
                KeyCode::Enter => {
                    match self.vim.target {
                        VimTarget::List => self.vim_list_enter(hits),
                        VimTarget::History => self.vim_insert(),
                    }
                    true
                }
                KeyCode::Char('h') => {
                    self.vim.target = VimTarget::List;
                    true
                }
                KeyCode::Char('l') => {
                    self.vim.target = VimTarget::History;
                    true
                }
                KeyCode::Char(c @ ('j' | 'k')) => {
                    let d = if c == 'j' { 1 } else { -1 };
                    match self.vim.target {
                        VimTarget::List => {
                            let code = if c == 'j' { KeyCode::Down } else { KeyCode::Up };
                            if hits.groups.is_empty() {
                                let row = hits.focus.saturating_add_signed(d);
                                self.vim_list_row(row, hits);
                            } else {
                                self.tree_key(KeyEvent::from(code), hits);
                            }
                        }
                        VimTarget::History => scroll(self, -d, hits),
                    }
                    true
                }
                KeyCode::Char('P') => {
                    self.jump_to_pin();
                    true
                }
                _ => false,
            }
        }
    }

    fn on_key_inner(&mut self, k: KeyEvent, ctrl: bool, settings: &mut Settings) {
        if k.code != KeyCode::Tab {
            self.completion = None;
        }
        // Seen by now; a new problem sets it again.
        self.status.clear();
        if let Some(popup) = self.popup.take() {
            self.on_popup_key(popup, k, settings);
            return self.absorb();
        }
        if !self.replies_only()
            && k.code == KeyCode::F(NEW_POLL_KEY)
            && self.current_group().is_some_and(|g| !g.left)
        {
            self.popup = Some(Popup::NewPoll(PollForm::default()));
            return;
        }
        if !self.replies_only()
            && k.code == KeyCode::F(NEW_EVENT_KEY)
            && self.current_group().is_some_and(|g| !g.left)
        {
            self.popup = Some(Popup::NewEvent(EventForm::default()));
            return;
        }
        let pick_keys = !settings.vim_keys || self.vim.mode == VimMode::Normal;
        if let Some(at) = self.picked.filter(|_| pick_keys) {
            self.on_pick_key(at, k, settings.show_formatting);
            return self.absorb();
        }
        let key = self.current().map(|c| c.key);
        let i = self.selected;
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        let typing = !settings.vim_keys || self.vim.mode == VimMode::Insert;
        let vim_edit = settings.vim_keys
            && self.vim.mode == VimMode::Normal
            && (matches!(
                k.code,
                KeyCode::Backspace
                    | KeyCode::Delete
                    | KeyCode::Home
                    | KeyCode::End
                    | KeyCode::Left
                    | KeyCode::Right
            ) || (ctrl && k.code == KeyCode::Char('w')));
        match (ctrl, k.code) {
            (true, KeyCode::Char('n')) | (false, KeyCode::Up)
                if (key.is_some() || self.group_index().is_some()) && (ctrl || shift) =>
            {
                match self.pickable().last() {
                    Some(&at) => self.picked = Some(at),
                    None => self.status = "no message here can be answered".into(),
                }
            }
            // ADR-027: in a group, these keys mean the group's own actions.
            (true, KeyCode::Char('t')) if self.group_index().is_some() => {
                if let Some(g) = self.group_index()
                    && let Err(e) = self.engine.cycle_group_timer(g)
                {
                    self.status = e;
                }
            }
            (true, KeyCode::Char('d')) if self.group_index().is_some() => {
                self.popup = Some(Popup::LeaveGroup)
            }
            (true, KeyCode::Char('v')) => {
                let until = match self.group_index() {
                    Some(g) => self.engine.cycle_group_mute(g),
                    None if self.current().is_some() => self.engine.cycle_chat_mute(i),
                    None => return,
                };
                self.status = format!("mute: {}", engine::mute_label(until));
            }
            (true, KeyCode::Char('r')) if self.group_index().is_some() => {
                self.popup = Some(Popup::Members(0))
            }
            (true, KeyCode::Char('e' | 'b' | 'x' | 'f' | 'y' | 's'))
                if self.group_index().is_some() =>
            {
                self.status = "not in a group: Ctrl+R for members, Ctrl+T timer, Ctrl+D leave, \
                     Ctrl+L send a file, Ctrl+G save one"
                    .into()
            }
            (false, KeyCode::Esc) if self.thread.is_some() => self.close_thread(),
            (false, KeyCode::Esc) if self.compose != Compose::New => {
                if matches!(self.compose, Compose::Edit(_)) {
                    self.input = Input::default();
                }
                self.compose = Compose::New;
            }
            (false, KeyCode::F(1)) => self.popup = Some(pager(Doc::Keys)),
            (false, KeyCode::F(n @ 2..=10))
                if typing
                    && k.modifiers.is_empty()
                    && (key.is_some() || self.group_index().is_some()) =>
            {
                self.input.format(n);
            }
            (false, KeyCode::Char('?')) if self.input.is_empty() && !settings.vim_keys => {
                self.popup = Some(pager(Doc::Keys))
            }
            // ADR-064: to the pinned message, its thread if it has one.
            (false, KeyCode::Char('P'))
                if !settings.vim_keys && (key.is_some() || self.group_index().is_some()) =>
            {
                self.jump_to_pin();
            }
            (false, KeyCode::Up) => self.select(self.step(-1)),
            (false, KeyCode::Down) => self.select(self.step(1)),
            (true, KeyCode::Char('a')) => self.popup = Some(Popup::Add(Input::default())),
            (true, KeyCode::Char('p')) => self.popup = Some(Popup::Menu(0)),
            (true, KeyCode::Char('o')) => match self.engine.invite() {
                Ok(text) => {
                    self.popup = Some(Popup::Invite {
                        text,
                        kind: Share::Once,
                    })
                }
                Err(e) => self.status = e,
            },
            (true, KeyCode::Char('f')) if key.is_some() => {
                if self.current().is_some_and(|c| c.ai) {
                    self.status = "AI is local software: there is no safety number".into();
                } else {
                    self.popup = Some(Popup::Verify);
                }
            }
            (true, KeyCode::Char('s')) if key.is_some() => {
                self.popup = Some(Popup::Search(Input::default()))
            }
            (true, KeyCode::Char('r')) if key.is_some() => {
                self.popup = Some(Popup::Rename(Input::default()))
            }
            (true, KeyCode::Char('d')) if key.is_some() => self.popup = Some(Popup::Delete),
            (true, KeyCode::Char('y')) => {
                let invite = key.and_then(|k| {
                    self.engine
                        .data
                        .group_invites
                        .iter()
                        .position(|x| x.from == k)
                });
                match invite {
                    // Not a request but a group invite from this contact.
                    Some(n) if key.is_some_and(|k| !self.engine.is_request(&k)) => {
                        match self.engine.accept_group(n) {
                            Ok(g) => {
                                let at = self.engine.data.people() + g;
                                self.select(at);
                            }
                            Err(e) => self.status = e,
                        }
                    }
                    _ if key.is_some() => self.engine.accept(i),
                    _ => {}
                }
            }
            (true, KeyCode::Char('t')) => {
                self.engine.cycle_chat_timer(i);
            }
            (true, KeyCode::Char('x')) => {
                if self.current().is_some_and(|c| c.ai) {
                    self.status = "AI is local software: there is no one to report".into();
                } else if let Some(text) = self.engine.report_text(i) {
                    self.popup = Some(Popup::Report(text));
                }
            }
            (true, KeyCode::Char('b')) => {
                if self.current().is_some_and(|c| c.ai) {
                    self.status =
                        "AI is local software: disable or delete it in AI settings".into();
                } else {
                    let on = self.current().is_some_and(|c| !c.blocked);
                    self.engine.block(i, on);
                    if let Some(c) = self.current() {
                        self.status = match c.blocked {
                            true => "blocked: their queue is deleted, nothing of theirs arrives",
                            false => "unblocked",
                        }
                        .into();
                    }
                }
            }
            (true, KeyCode::Char('e')) => self.engine.edit(i, |c| c.set_no_history(!c.no_history)),
            (true, KeyCode::Char('l')) if self.replies_only() => {}
            (true, KeyCode::Char('l')) if key.is_some() || self.group_index().is_some() => {
                self.popup = Some(Popup::Form(Form::new(Kind::SendFile)))
            }
            // Documents in a group (ADR-027 amendment).
            (true, KeyCode::Char('g')) if self.group_index().is_some() => {
                match self
                    .group_index()
                    .and_then(|g| self.engine.unsaved_group_file(g))
                {
                    Some(_) => self.popup = Some(Popup::Form(Form::new(Kind::SaveFile))),
                    None => self.status = "no unsaved file in this group".into(),
                }
            }
            (true, KeyCode::Char('j')) if self.composer_blocked() => {}
            (true, KeyCode::Char('j')) if key.is_some() || self.group_index().is_some() => {
                self.popup = Some(Popup::Emoji {
                    filter: Input::default(),
                    at: 0,
                })
            }
            (true, KeyCode::Char('g')) if key.is_some() => match self.engine.unsaved_file(i) {
                Some(_) => self.popup = Some(Popup::Form(Form::new(Kind::SaveFile))),
                None => self.status = "no unsaved file in this chat".into(),
            },
            _ if self.composer_blocked() => {}
            (false, KeyCode::Tab) if typing => self.complete(),
            _ if (typing || vim_edit) && self.input.on_key(k) => self.send(),
            _ => {}
        }
        self.absorb();
    }

    /// The open group, if a group is open (ADR-027): groups follow the
    /// contacts in the list.
    pub fn group_index(&self) -> Option<usize> {
        let g = self.selected.checked_sub(self.engine.data.people())?;
        (g < self.engine.data.groups.len()).then_some(g)
    }

    pub fn current_group(&self) -> Option<&Group> {
        self.engine.data.groups.get(self.group_index()?)
    }

    /// The messages of the open chat or group.
    fn messages(&self) -> &[Msg] {
        match (self.current(), self.current_group()) {
            (Some(c), _) => &c.messages,
            (None, Some(g)) => &g.messages,
            _ => &[],
        }
    }

    /// Messages of the open chat that can be answered or reacted to.
    pub fn pickable(&self) -> Vec<usize> {
        let all = self.messages();
        let in_notes = self.current().is_some_and(|c| c.notes);
        let rows: Vec<usize> = match (self.thread, &self.threads) {
            (Some(key), _) => self.thread_rows(key),
            (None, Some(index)) => (0..all.len()).filter(|&n| !index.in_thread(n)).collect(),
            (None, None) => (0..all.len()).collect(),
        };
        rows.into_iter()
            .filter(|&n| self.thread.is_some() || self.in_feed(n))
            .filter(|&n| {
                let m = &all[n];
                // A document (ADR-043) has no id but can be saved as a pack (ADR-061).
                (m.id.is_some() || m.file.is_some())
                    && !m.deleted
                    && m.status != crate::data::Status::System
                    && (!in_notes || engine::note_shown(m, &self.note_filter))
            })
            .collect()
    }

    /// Where the message `r` points at is now, in the open chat. In a group
    /// the id alone names it.
    fn locate(&self, r: Ref) -> Option<usize> {
        let group = self.group_index().is_some();
        self.messages()
            .iter()
            .position(|m| m.id == Some(r.id) && (group || m.mine != r.theirs) && !m.deleted)
    }

    pub(crate) fn links(&self, message: Ref) -> Vec<String> {
        self.locate(message)
            .and_then(|at| self.messages().get(at))
            .filter(|m| m.file.is_none() && m.poll.is_none())
            .map_or_else(Vec::new, |m| link_addresses(&m.text))
    }

    /// Keys while a message is picked (ADR-025).
    fn on_pick_key(&mut self, at: usize, k: KeyEvent, show_formatting: bool) {
        let i = self.selected;
        let all = self.pickable();
        let Some(pos) = all.iter().position(|&n| n == at) else {
            self.picked = None;
            return;
        };
        let group = self.group_index();
        let Some(msg) = self.messages().get(at) else {
            self.picked = None;
            return;
        };
        let (mine, id) = (msg.mine, msg.id);
        let reaction = match (self.current_group(), id) {
            (Some(g), Some(id)) => {
                let me = self.engine.me();
                g.reactions_to(id).find(|(k, _)| *k == me).map(|(_, r)| r)
            }
            _ => msg.my_reaction,
        };
        // Every member of a group reads answers and reactions (ADR-027).
        let rich = group.is_some() || self.engine.rich(i);
        let target = id.map(|id| Ref { id, theirs: !mine });
        let not_ours = "only your own messages can be changed";
        // ADR-046: a note answers no one and takes a star, not a reaction.
        let note = group.is_none() && self.current().is_some_and(|c| c.notes);
        let once = !mine && msg.once.is_some();
        match k.code {
            // ADR-077: their secret opens once; nothing else applies to it.
            KeyCode::Enter if once => match self.engine.open_once(i, at) {
                Ok(text) => {
                    self.picked = None;
                    self.popup = Some(Popup::ShowOnce(text));
                }
                Err(e) => self.status = e,
            },
            KeyCode::Char('r' | 'e' | 'f' | 'c' | 'l' | 'm' | '1'..='9') if msg.once.is_some() => {
                self.status = "a secret cannot be answered, changed or copied".into();
            }
            KeyCode::Char('v') if msg.poll.is_some() || msg.event.is_some() => {
                if let (Some(g), Some(id)) = (self.current_group(), id) {
                    let target = PollTarget {
                        group: g.id,
                        author: msg.author,
                        id,
                    };
                    if msg.poll.is_some() {
                        self.open_poll(target);
                    } else {
                        self.open_event(target);
                    }
                }
            }
            KeyCode::Char('s') if note => {
                if let Err(e) = self.engine.toggle_star(at) {
                    self.status = e;
                }
            }
            KeyCode::Char('r' | '1'..='9') | KeyCode::Enter if note => {}
            KeyCode::Up => self.picked = Some(all[pos.saturating_sub(1)]),
            KeyCode::Down => self.picked = all.get(pos + 1).copied(),
            KeyCode::Char('m') if k.modifiers.is_empty() => match id {
                // The engine refuses it: the reminder would outlive the timer.
                Some(_) if msg.expires_at.is_some() => {
                    self.status = "a disappearing message is kept for no reminder".into();
                }
                Some(id) => self.popup = Some(Popup::Remind { id, row: 0 }),
                None => self.status = "this message is too old to remind of".into(),
            },
            KeyCode::Esc => {
                self.picked = None;
                self.marked.clear();
            }
            KeyCode::Char(' ') => {
                if let Some(r) = target {
                    match self.marked.iter().position(|m| *m == r) {
                        Some(k) => drop(self.marked.remove(k)),
                        None => self.marked.push(r),
                    }
                }
            }
            // The marked ones, or else the picked one.
            KeyCode::Char('x') => {
                if self.marked.is_empty()
                    && let Some(r) = target
                {
                    self.marked.push(r);
                }
                self.popup = Some(Popup::DeleteHere);
            }
            KeyCode::Char('r') | KeyCode::Enter => match rich {
                // W2: in a group an answer goes into the message's thread.
                true if group.is_some() && engine::threadable(msg) => self.open_thread(at),
                true => {
                    self.compose = target.map_or(Compose::New, Compose::Reply);
                    self.picked = None;
                }
                false => self.status = engine::OLDER_APP.into(),
            },
            KeyCode::Char('e')
                if self
                    .group_index()
                    .is_some_and(|g| !self.engine.group_edit_allowed(g, at)) =>
            {
                self.status = "Only admins can edit posts here".into()
            }
            KeyCode::Char('e') if !mine => self.status = not_ours.into(),
            KeyCode::Char('e') if msg.poll.is_some() || msg.event.is_some() => {
                self.status = "a poll or event cannot be edited".into()
            }
            KeyCode::Char('e') if msg.file.is_some() => {
                self.status = "a document cannot be edited; send it again".into();
            }
            KeyCode::Char('e') => match (rich, id) {
                (true, Some(id)) => {
                    self.compose = Compose::Edit(id);
                    let text = self.messages().get(at).map(|m| m.text.clone());
                    self.input = Input::default();
                    let text = text.unwrap_or_default();
                    // Reopening a literal slash message must never run it.
                    if commands::reserved(&text) {
                        self.input.insert("/");
                    }
                    self.input.insert(&text);
                    self.picked = None;
                }
                _ => self.status = engine::OLDER_APP.into(),
            },
            KeyCode::Char('f') => match self.messages().get(at).and_then(|m| m.forwardable()) {
                Some(_) => {
                    let at = MsgKey::of(msg);
                    self.popup = Some(Popup::Forward {
                        at,
                        to: 0,
                        confirm_ai: false,
                    });
                }
                None => {
                    self.status = "nothing here to forward: a saved document goes from disk".into()
                }
            },
            KeyCode::Char('p') if msg.file.is_some() => {
                let got = match group {
                    Some(g) => self.engine.group_file_bytes(g, at),
                    None => self.engine.file_bytes(i, at),
                };
                self.status = match got {
                    Some((_, bytes)) => match self.engine.install_emoji_pack(&bytes) {
                        Ok((info, true)) => format!("emoji pack {} installed", info.name),
                        Ok((info, false)) => {
                            format!("emoji pack {} is already installed", info.name)
                        }
                        Err(e) => e,
                    },
                    None => "the document is not whole here".into(),
                };
            }
            KeyCode::Char('u') if msg.file.is_none() => {
                let text = msg.text.clone();
                let missing = self.engine.missing_emoji_pack(&text);
                self.status = match missing {
                    Some(reference) => {
                        let sent = match group {
                            Some(g) => self.engine.ask_emoji_pack_group(
                                g,
                                at,
                                reference.pack.as_deref().unwrap_or(""),
                                &reference.name,
                            ),
                            None => self.engine.ask_emoji_pack(
                                i,
                                reference.pack.as_deref().unwrap_or(""),
                                &reference.name,
                            ),
                        };
                        sent.err()
                            .unwrap_or_else(|| "asked for the emoji pack".into())
                    }
                    None => "no unknown pack reference here".into(),
                };
            }
            KeyCode::Char('c') if k.modifiers.is_empty() && msg.file.is_none() => {
                copy_to_clipboard(&engine::clean_text(&msg.text));
                self.status = "message copied".into();
            }
            // ADR-064: pin the picked one, or take its pin off if it is pinned.
            KeyCode::Char('P') => {
                let key = MsgKey::of(msg);
                let pinned = match group {
                    Some(g) => self.engine.group_pin_view(g),
                    None => self.engine.pin_view(i),
                };
                let done = match (group, pinned == Some(key)) {
                    (Some(g), true) => self.engine.unpin_group(g),
                    (Some(g), false) => self.engine.pin_group_message(g, at),
                    (None, true) => self.engine.unpin(i),
                    (None, false) => self.engine.pin_message(i, at),
                };
                if let Err(e) = done {
                    self.status = e;
                }
            }
            // ADR-082: a verified contact's SSH key into ~/.ssh.
            KeyCode::Char('K') if group.is_none() => match self.engine.ssh_offer(i, at) {
                crate::ssh::Offer::Keys(keys) => {
                    let c = &self.engine.data.contacts[i];
                    // Empty: the Notes chat, our own devices.
                    let from = if c.notes {
                        String::new()
                    } else {
                        self.engine.name(c)
                    };
                    self.popup = Some(ssh_popup(from, keys, 0));
                }
                crate::ssh::Offer::Verify => {
                    self.status = "verify this contact to add the key".into();
                    self.popup = Some(Popup::Verify);
                }
                crate::ssh::Offer::None => {
                    self.status = "no SSH key from a verified contact here".into();
                }
            },
            KeyCode::Char('b') if msg.file.is_none() && !msg.deleted => {
                let blocks = crate::markdown::save_blocks(&msg.text);
                if !blocks.is_empty() {
                    let mut form = Form::new(Kind::SaveBlock);
                    form.blocks = blocks;
                    self.popup = Some(Popup::Form(form));
                }
            }
            KeyCode::Char('l') if k.modifiers.is_empty() => {
                if !show_formatting {
                    self.status = "message formatting is off".into();
                } else if let Some(message) =
                    target.filter(|&message| !self.links(message).is_empty())
                {
                    self.popup = Some(Popup::Links {
                        message,
                        at: 0,
                        scroll: 0,
                    });
                } else {
                    self.status = "no Markdown links in this message".into();
                }
            }
            KeyCode::Char('d') if !mine => {
                let removable = group.is_some_and(|g| self.engine.can_mod_delete(g, at));
                if removable {
                    self.popup = Some(Popup::RemoveForEveryone(MsgKey::of(msg)));
                } else {
                    self.status = not_ours.into();
                }
            }
            KeyCode::Char('d') => self.popup = Some(Popup::Unsend(MsgKey::of(msg))),
            KeyCode::Char(c @ '1'..='9') => {
                let n = c as u8 - b'1';
                if n < REACTIONS {
                    // The same one again takes it back.
                    let to = (reaction != Some(n)).then_some(n);
                    let done = match group {
                        Some(g) => self.engine.react_group(g, at, to),
                        None => self.engine.react(i, at, to),
                    };
                    if let Err(e) = done {
                        self.status = e;
                    }
                }
            }
            _ => {}
        }
    }

    pub fn poll_row(&self, target: PollTarget) -> Option<(usize, usize)> {
        let g = self.group_index()?;
        let group = &self.engine.data.groups[g];
        if group.id != target.group {
            return None;
        }
        let m = group.messages.iter().position(|m| {
            m.id == Some(target.id) && m.author == target.author && m.poll.is_some()
        })?;
        Some((g, m))
    }

    pub fn event_row(&self, target: PollTarget) -> Option<(usize, usize)> {
        let g = self.group_index()?;
        let group = &self.engine.data.groups[g];
        if group.id != target.group {
            return None;
        }
        let m = group.messages.iter().position(|m| {
            m.id == Some(target.id) && m.author == target.author && m.event.is_some()
        })?;
        Some((g, m))
    }

    fn open_event(&mut self, target: PollTarget) {
        self.popup = Some(Popup::Event { target });
    }

    fn open_poll(&mut self, target: PollTarget) {
        self.popup = Some(Popup::Poll {
            target,
            show_voters: false,
            scroll: 0,
        });
    }

    fn select(&mut self, i: usize) {
        self.select_in(
            i,
            if i == self.selected {
                self.feed
            } else {
                engine::GroupFeed::default()
            },
        );
    }

    /// Selects chat `i`; a group moved to opens at `feed`.
    fn select_in(&mut self, i: usize, feed: engine::GroupFeed) {
        let n = self.engine.data.people();
        if i >= n + self.engine.data.groups.len() {
            return;
        }
        self.tree_cursor = None;
        let moved = i != self.selected || feed != self.feed;
        if moved {
            self.stash_draft();
        }
        self.selected = i;
        self.scroll = 0;
        self.picked = None;
        self.marked.clear();
        self.close_thread();
        self.compose = Compose::New;
        if moved {
            self.feed = feed;
        }
        match i.checked_sub(n) {
            Some(g) => {
                let _ = self.engine.open_group_feed(g, self.feed);
            }
            None => self.engine.data.contacts[i].unread = 0,
        }
        if moved {
            self.load_draft();
        }
    }

    /// This version's notes were not opened yet, or a newer one is out.
    pub fn news_unread(&self) -> bool {
        self.engine.news_unread()
    }

    /// Top of "what's new" when the relay runs a newer version (ADR-010).
    pub fn update_note(&self) -> Option<String> {
        let v = self.engine.update.as_ref()?;
        let how = match update_command() {
            Some(cmd) => format!("To update, quit termchat.app and run:\n\n```\n{cmd}\n```"),
            None => format!("Download it from {RELEASES}"),
        };
        Some(format!(
            "## termchat.app {v} is out\n\n{how}\n\nWhat changed: {RELEASES}\n\n"
        ))
    }

    /// ADR-069: rows of the group pack list: what to remove, then each of our
    /// valid packs by hotkey; the hash is empty for the removal.
    pub fn group_pack_rows(&self) -> Vec<(char, String, Option<[u8; 64]>)> {
        let mut rows = Vec::new();
        if let Some(g) = self.group_index() {
            if let Some(p) = self.engine.group_pack(g) {
                rows.push((
                    '-',
                    format!("Remove: {} v{} ({})", p.name, p.version, p.short_hash),
                    None,
                ));
            } else if self.engine.group_pack_not_kept(g) {
                rows.push(('-', "Remove: the pack not shown here".into(), None));
            }
        }
        let keys = "123456789abcdefg".chars();
        for (c, p) in keys.zip(self.engine.emoji_packs().into_iter().filter(|p| p.valid)) {
            let label = format!(
                "{} v{}, {} sprites ({})",
                p.name, p.version, p.sprites, p.short_hash
            );
            rows.push((c, label, Some(p.hash)));
        }
        rows
    }

    pub fn emoji_filtered(&self, filter: &str) -> Vec<termchat_engine::emoji::EmojiChoice> {
        let q = filter.to_lowercase();
        let choices = match self.group_index() {
            Some(g) => self.engine.emoji_choices_in_group(g),
            None => self.engine.emoji_choices(),
        };
        choices
            .into_iter()
            .filter(|choice| {
                q.is_empty()
                    || choice.name.contains(&q)
                    || choice.pack.as_deref().unwrap_or_default().contains(&q)
            })
            .collect()
    }

    fn pack_actions(&self) -> Vec<(char, String)> {
        vec![
            ('f', "forward to the open chat".into()),
            ('s', "save into ~/Downloads".into()),
            ('d', "delete".into()),
        ]
    }

    /// Ctrl+P menu: hotkey and label.
    pub fn menu(&self) -> Vec<(char, String)> {
        let nag = if !self.engine.needs_backup() {
            ""
        } else {
            "  ●"
        };
        let ai = self.engine.ai_shown();
        let mut rows = vec![
            ('s', "settings".into()),
            ('f', "search all chats".into()),
            ('q', "AI settings".into()),
            ('k', "keys".into()),
            ('m', "manual".into()),
            (
                'n',
                format!("what's new{}", if self.news_unread() { "  ●" } else { "" }),
            ),
            ('o', "your invite".into()),
            ('a', "add contact".into()),
            ('d', "add AI contact".into()),
            ('b', format!("back up your identity{nag}")),
            ('g', "new group".into()),
        ];
        // Rule 18: no AI entry point until the setting is on or one exists.
        rows.retain(|(c, _)| ai || !matches!(c, 'q' | 'd'));
        if self.engine.status_enabled() {
            rows.push(('h', "set status".into()));
        }
        if self.current_group().is_some_and(|g| !g.left) {
            if !self.replies_only() {
                rows.push(('p', "new poll".into()));
                rows.push(('t', "new event".into()));
            }
            rows.push(('y', "your group profile".into()));
        }
        // ADR-069, rule 18: nothing here unless the group has a pack, or we
        // are its main admin with a pack to attach.
        if let Some(g) = self.group_index() {
            if self.engine.group_pack_menu(g) {
                rows.push(('j', "group emoji pack".into()));
            }
            if self.engine.group_pack(g).is_some() {
                rows.push(('x', "add the group emoji pack to mine".into()));
            }
        }
        // ADR-028: a new device links itself; the main one manages them.
        let e = &self.engine;
        if e.is_primary() && e.data.devices.is_none() && e.data.people() == 0 {
            rows.push(('l', "link to my main device".into()));
        }
        if e.is_primary() || e.data.devices.is_some() {
            rows.push(('v', "devices".into()));
        }
        rows.extend(self.place_rows());
        if self.current().is_some() || self.group_index().is_some() {
            rows.push(('e', "export this chat to a text file".into()));
            rows.push(('w', "clear this chat's history here".into()));
            let icon = match self.group_index() {
                Some(g) => self.engine.data.groups[g].icon.clone(),
                None => self.current().and_then(|c| c.icon.clone()),
            };
            let icon = icon.unwrap_or_else(|| "letter".into());
            rows.push(('c', format!("icon: {icon} (next one)")));
            let waiting = self.later_list().len();
            rows.push(match waiting {
                0 => ('u', "send later".into()),
                n => ('u', format!("send later, reminders ({n} waiting)")),
            });
        }
        rows
    }

    /// The open chat's or group's local icon, the next one in turn; the
    /// letter after the last.
    fn next_icon(&mut self) {
        let next = |now: Option<&str>| {
            termchat_engine::contact_icons::ContactIcon::after(now).map(|i| i.name().to_string())
        };
        let icon = match (self.group_index(), self.current().is_some()) {
            (Some(g), _) => {
                let group = &mut self.engine.data.groups[g];
                group.icon = next(group.icon.as_deref());
                let icon = group.icon.clone();
                self.engine.persist();
                icon
            }
            (None, true) => {
                let i = self.selected;
                self.engine.edit(i, |c| c.icon = next(c.icon.as_deref()));
                self.current().and_then(|c| c.icon.clone())
            }
            (None, false) => return,
        };
        self.status = format!("icon: {}", icon.as_deref().unwrap_or("letter"));
    }

    /// PLAN Q4: what waits to go later in the open chat or group.
    pub fn later_list(&self) -> &[crate::data::Later] {
        match (self.group_index(), self.current()) {
            (Some(g), _) => &self.engine.data.groups[g].later,
            (None, Some(c)) => &c.later,
            (None, None) => &[],
        }
    }

    /// The rows of the send-later window: 1-5 send the typed text then,
    /// a letter cancels one waiting.
    pub fn later_rows(&self) -> Vec<(char, String)> {
        let mut rows = Vec::new();
        if !self.input.to_string().trim().is_empty() && matches!(self.compose, Compose::New) {
            for (k, s) in ('1'..).zip(engine::LATER) {
                rows.push((k, format!("send in {}", engine::span(s))));
            }
        }
        for (k, l) in ('a'..='z').zip(self.later_list()) {
            let text = engine::clean_text(engine::later_text(l, self.messages()));
            let first = text.lines().next().unwrap_or_default().to_string();
            let what = if l.rung { "done" } else { "cancel" };
            rows.push((k, format!("{what}: {}: {first}", engine::later_label(l))));
        }
        rows
    }

    /// ADR-068: the ends the form cycles: the shared list, plus the current
    /// end when it is none of them.
    pub fn status_ends(&self) -> Vec<(String, Option<u64>)> {
        let mut ends: Vec<(String, Option<u64>)> = termchat_engine::engine::STATUS_DURATIONS
            .iter()
            .map(|(label, seconds)| ((*label).into(), *seconds))
            .collect();
        if let Some(until) = self.engine.my_status().and_then(|w| w.until) {
            let standard = ends
                .iter()
                .any(|(_, s)| s.is_some_and(|s| termchat_engine::engine::now() + s == until));
            if !standard {
                let left = termchat_engine::engine::span(
                    until.saturating_sub(termchat_engine::engine::now()),
                );
                ends.push((
                    format!("ends in {left}"),
                    Some(until.saturating_sub(termchat_engine::engine::now())),
                ));
            }
        }
        ends
    }

    /// ADR-068: the Set status form filled with what is set now.
    fn status_form(&self) -> Popup {
        let now = self.engine.my_status();
        let ends = self.status_ends();
        let end = now
            .and_then(|w| w.until)
            .map(|until| {
                let t = termchat_engine::engine::now();
                ends.iter()
                    .position(|(_, s)| s.is_some_and(|s| t + s == until))
                    .unwrap_or(0)
            })
            .unwrap_or(0);
        Popup::SetStatus {
            text: Input::from(now.and_then(|w| w.text.as_deref()).unwrap_or("")),
            dnd: now.is_some_and(|w| w.dnd),
            end,
        }
    }

    /// Pin and archive for the open chat, in both menus.
    fn place_rows(&self) -> Vec<(char, String)> {
        // ADR-046: Notes has its own row, never pinned or archived.
        let Some(c) = self.current().filter(|c| !c.notes && !c.ai) else {
            return Vec::new();
        };
        vec![
            (
                'i',
                if c.pinned {
                    "unpin this chat"
                } else {
                    "pin this chat"
                }
                .into(),
            ),
            (
                'z',
                if c.archived {
                    "unarchive this chat"
                } else {
                    "archive this chat"
                }
                .into(),
            ),
        ]
    }

    /// `i` pins or unpins the open chat, `z` archives or brings it back.
    fn place(&mut self, what: char) {
        let i = self.selected;
        match what {
            'i' => self.engine.edit(i, |c| c.pinned = !c.pinned),
            _ => self.engine.edit(i, |c| c.archived = !c.archived),
        }
        self.resort();
    }

    fn ai_rows(&self) -> Vec<(String, bool, AiRow)> {
        let row = |label: String, on: bool, action: AiRow| (label, on, action);
        let mut rows = vec![
            row("add AI contact".into(), false, AiRow::Create),
            row(
                "custom endpoint".into(),
                false,
                AiRow::Preset(termchat_engine::ai::Preset::Custom),
            ),
            row(
                "Ollama local: fills only the base URL".into(),
                false,
                AiRow::Preset(termchat_engine::ai::Preset::Ollama),
            ),
            row(
                "OpenRouter: fills only the base URL".into(),
                false,
                AiRow::Preset(termchat_engine::ai::Preset::OpenRouter),
            ),
            row(
                "Gemini: fills only the base URL".into(),
                false,
                AiRow::Preset(termchat_engine::ai::Preset::Gemini),
            ),
        ];
        for (index, settings) in self.engine.ai_contacts() {
            let name = self.engine.name(&self.engine.data.contacts[index]);
            let state = match (settings.enabled, self.engine.ai_in_flight_at(index)) {
                (_, true) => "request running",
                (true, false) => "on",
                (false, false) => "off",
            };
            rows.push(row(
                format!("{name}: {}, {state}", settings.model),
                false,
                AiRow::Contact(index),
            ));
        }
        rows
    }

    pub fn ai_contact_rows(&self, index: usize) -> Vec<(char, String)> {
        let Some(settings) = self.engine.ai_settings_at(index) else {
            return Vec::new();
        };
        vec![
            (
                't',
                format!(
                    "AI contact enabled: {}",
                    if settings.enabled { "on" } else { "off" }
                ),
            ),
            ('e', "edit endpoint and model".into()),
            ('k', "replace API key".into()),
            ('r', "remove API key".into()),
            ('m', "clear memory".into()),
            ('d', "delete AI contact".into()),
        ]
    }

    /// Rows of a settings tab: label and whether it is ticked.
    /// The settings tabs on screen: the AI one only when AI is shown (rule 18).
    pub fn settings_tabs(&self, s: &Settings) -> Vec<usize> {
        let ai = s.ai_contacts || self.engine.ai_shown();
        (0..TABS.len()).filter(|&i| ai || i != AI_TAB).collect()
    }

    pub fn settings_rows(&self, s: &Settings, tab: usize) -> Vec<(String, bool)> {
        let row = |label: &str, on: bool| (label.to_string(), on);
        if tab == 5 {
            let mut rows = vec![row("add pack from file", false)];
            rows.extend(self.engine.emoji_packs().iter().map(|pack| {
                let bad = if pack.valid { "" } else { " — invalid" };
                row(
                    &format!(
                        "{} — {}, v{}, {} sprites, {}{}",
                        pack.name, pack.author, pack.version, pack.sprites, pack.short_hash, bad
                    ),
                    false,
                )
            }));
            return rows;
        }
        match tab {
            0 => theme::THEMES
                .iter()
                .map(|(name, _)| row(name, *name == s.theme))
                .collect(),
            1 => {
                let name = s
                    .sound_file
                    .as_deref()
                    .and_then(Path::file_name)
                    .map(|n| engine::clean(&n.to_string_lossy()))
                    .unwrap_or_else(|| "system default".into());
                vec![
                    row("sound for new messages", s.sound),
                    row(&format!("Choose sound — {name}"), false),
                    row("Default sound", false),
                    row("Play", false),
                    row("system notification: \"termchat: new message\"", s.notify),
                    row("delivery receipts: tell contacts it arrived", s.receipts),
                    row("read receipts: send yours, see theirs", s.read_receipts),
                    row("Status: show yours, see theirs", s.status),
                ]
            }
            2 => vec![
                row("mouse (off: the terminal selects text)", s.mouse),
                row("show formatting", s.show_formatting),
                row("Vim keys", s.vim_keys),
                row("AI contacts (not end-to-end encrypted)", s.ai_contacts),
            ],
            3 => vec![
                row(
                    &format!(
                        "back up your identity{}",
                        if !self.engine.needs_backup() {
                            ""
                        } else {
                            "  ●"
                        }
                    ),
                    false,
                ),
                row("change password", false),
                row("duress password", false),
                row("Tor", self.engine.data.tor),
                row(
                    &format!("Tor bridges ({})", self.engine.data.bridges.len()),
                    !self.engine.data.bridges.is_empty(),
                ),
                row(
                    "one connection for all contacts (less battery; the relay sees which queues are yours)",
                    self.engine.data.shared_link,
                ),
                row(
                    "connect the open chat at once (with Tor the relay may see which chat you open)",
                    self.engine.data.hurry_open,
                ),
                row(
                    &format!(
                        "lock after {} min idle (longer: riskier if left open)",
                        s.lock_minutes.clamp(1, 30)
                    ),
                    false,
                ),
                row("wipe everything from this device", false),
            ],
            _ => self
                .ai_rows()
                .into_iter()
                .map(|(label, on, _)| (label, on))
                .collect(),
        }
    }

    /// Settings window keys: Tab/arrows move, Enter or a click acts.
    fn on_settings_key(
        &mut self,
        tab: usize,
        at: usize,
        k: KeyEvent,
        s: &mut Settings,
    ) -> Option<Popup> {
        let n = self.settings_rows(s, tab).len().max(1);
        let theme_at = theme::index(&s.theme);
        let shown = self.settings_tabs(s);
        let goto = |tab: usize| {
            let tab = tab % TABS.len();
            (tab, if tab == 0 { theme_at } else { 0 })
        };
        // Steps over a hidden tab: the AI one, by rule 18.
        let step = |by: usize| {
            let mut next = tab;
            loop {
                next = (next + by) % TABS.len();
                if shown.contains(&next) {
                    return goto(next);
                }
            }
        };
        let (tab, at) = match k.code {
            KeyCode::Esc => return None,
            KeyCode::Tab | KeyCode::Right => step(1),
            KeyCode::BackTab | KeyCode::Left => step(TABS.len() - 1),
            KeyCode::F(f) if f >= TAB_KEY && shown.contains(&usize::from(f - TAB_KEY)) => {
                goto(usize::from(f - TAB_KEY))
            }
            KeyCode::F(f) if f >= TAB_KEY => (tab, at),
            KeyCode::F(f) if f >= ROW_KEY => {
                return self.settings_act(tab, usize::from(f - ROW_KEY), s);
            }
            KeyCode::Enter => return self.settings_act(tab, at, s),
            // Moving through themes shows each one at once.
            KeyCode::Up if tab == 0 => return self.settings_act(0, (at + n - 1) % n, s),
            KeyCode::Down if tab == 0 => return self.settings_act(0, (at + 1) % n, s),
            KeyCode::Up => (tab, (at + n - 1) % n),
            KeyCode::Down => (tab, (at + 1) % n),
            _ => (tab, at),
        };
        Some(Popup::Settings { tab, at })
    }

    fn settings_act(&mut self, tab: usize, at: usize, s: &mut Settings) -> Option<Popup> {
        if tab == 5 {
            return match at {
                0 => Some(Popup::AddPack(Input::default())),
                n => Some(Popup::Pack {
                    pack: n.saturating_sub(1),
                    at: 0,
                }),
            };
        }
        if tab == AI_TAB {
            let rows = self.ai_rows();
            let Some((_, _, action)) = rows.get(at) else {
                return Some(Popup::Settings { tab, at });
            };
            return match *action {
                AiRow::Create => Some(Popup::Form(Form::ai("", ""))),
                AiRow::Preset(preset) => Some(Popup::Form(Form::ai(preset.base_url(), ""))),
                AiRow::Contact(index) => Some(Popup::AiContact { index, at: 0 }),
            };
        }
        match (tab, at) {
            (3, 0) => return Some(Popup::Form(Form::new(Kind::Backup))),
            (3, 1) => return Some(Popup::Form(Form::new(Kind::Password))),
            (3, 2) => return Some(Popup::Form(Form::new(Kind::Duress))),
            (3, 3) => return Some(Popup::Notice(self.engine.toggle_tor())),
            (3, 4) => {
                return Some(Popup::Bridges {
                    lines: self.engine.data.bridges.clone(),
                    input: Input::default(),
                    error: String::new(),
                });
            }
            (3, 5) => {
                let on = !self.engine.data.shared_link;
                return Some(Popup::Notice(match self.engine.set_shared_link(on) {
                    Ok(done) | Err(done) => done,
                }));
            }
            (3, 6) => {
                let on = !self.engine.data.hurry_open;
                self.engine.set_hurry_open(on);
            }
            (3, 7) => s.next_lock(),
            (3, _) => return Some(Popup::Form(Form::new(Kind::Wipe))),
            (0, _) => {
                s.theme = theme::THEMES
                    .get(at)
                    .map_or(s.theme.clone(), |t| t.0.into())
            }
            (1, 0) => s.sound = !s.sound,
            (1, 1) => return Some(Popup::ChooseSound(Input::default())),
            (1, 2) => s.sound_file = None,
            (1, 3) => {
                let bad = s
                    .sound_file
                    .as_deref()
                    .and_then(|p| termchat_engine::notify::validate_sound_file(p).err());
                if let Some(e) = bad {
                    self.status = format!("sound not played: {e}");
                } else {
                    crate::notify::sound(s.sound_file.as_deref());
                }
                return Some(Popup::Settings { tab, at });
            }
            (1, 4) => s.notify = !s.notify,
            (1, 5) => s.receipts = !s.receipts,
            (1, 6) => s.read_receipts = !s.read_receipts,
            (1, _) => s.status = !s.status,
            (2, 0) => s.mouse = !s.mouse,
            (2, 1) => s.show_formatting = !s.show_formatting,
            (2, 2) => s.vim_keys = !s.vim_keys,
            (2, 3) => s.ai_contacts = !s.ai_contacts,
            _ => {}
        }
        (self.engine.receipts, self.engine.read_receipts) = (s.receipts, s.read_receipts);
        self.engine.set_status_enabled(s.status);
        self.engine.ai_setting = s.ai_contacts;
        if let Err(e) = s.save(&settings::path(&self.path)) {
            self.status = format!("cannot save settings: {e}");
        }
        Some(Popup::Settings { tab, at })
    }

    /// Right-click menu for the open contact: the Ctrl+key and its label.
    pub fn actions(&self) -> Vec<(char, String)> {
        let Some(c) = self.current() else {
            return Vec::new();
        };
        let mut items = Vec::new();
        if self.engine.is_request(&c.key) {
            items.push(('y', "accept request".to_string()));
        }
        let verified = if c.verified {
            "verified"
        } else {
            "not verified"
        };
        // ADR-046: documents in Notes come later.
        if !c.notes {
            items.push(('l', "send a file".into()));
        }
        if let Some(m) = self.engine.unsaved_file(self.selected) {
            let offered = c.messages[m].file.as_ref().is_some_and(|f| f.offered());
            let what = if offered {
                "download the file"
            } else {
                "save the file"
            };
            items.push(('g', what.into()));
        }
        // ADR-045: an introduction waiting for our answer, or one to start.
        match self.engine.pending_intro(self.selected) {
            Some(PendingIntro::Ask {
                nickname,
                fingerprint,
                ..
            }) => items.extend([
                ('a', format!("allow: meet {nickname}·{fingerprint}")),
                ('c', "allow, from a new incognito identity".into()),
                ('n', format!("decline meeting {nickname}")),
            ]),
            Some(PendingIntro::Offer {
                nickname,
                fingerprint,
                ..
            }) => items.extend([
                ('a', format!("add {nickname}·{fingerprint}")),
                ('n', format!("ignore {nickname}")),
            ]),
            None => {}
        }
        if c.ai {
            items.extend([
                ('t', format!("disappearing: {}", timer_step(c.expires_in))),
                ('v', format!("mute: {}", engine::mute_label(c.muted_until))),
            ]);
            items.extend(self.place_rows());
            return items;
        }
        // ADR-046: Notes is no one to verify, introduce, block, report or delete.
        if c.notes {
            let label = |f: &NoteFilter| match f {
                NoteFilter::All => "all".to_string(),
                NoteFilter::Favorites => "favorites".into(),
                NoteFilter::Links => "links".into(),
                NoteFilter::Tag(t) => format!("#{t}"),
            };
            items.push(('f', format!("filter: {} (next)", label(&self.note_filter))));
            if self.picked.is_some() {
                items.push(('s', "star or unstar the picked note".into()));
            }
            items.push(('t', format!("disappearing: {}", timer_step(c.expires_in))));
            return items;
        }
        if !self.engine.is_request(&c.key) {
            items.push(('o', "introduce to someone".into()));
        }
        items.extend([
            ('r', "rename".into()),
            ('f', format!("safety number ({verified})")),
            ('t', format!("disappearing: {}", timer_step(c.expires_in))),
            (
                'e',
                format!("no history: {}", if c.no_history { "on" } else { "off" }),
            ),
            ('v', format!("mute: {}", engine::mute_label(c.muted_until))),
        ]);
        if self.engine.status_enabled() {
            items.push((
                'w',
                format!(
                    "notify during do not disturb: {}",
                    if c.dnd_notify { "on" } else { "off" }
                ),
            ));
        }
        items.extend([
            ('b', if c.blocked { "unblock" } else { "block" }.into()),
            ('x', "report to the relay operator".into()),
            ('d', "delete".into()),
        ]);
        items.extend(self.place_rows());
        items
    }

    /// ADR-046 amendment 1: `f` steps to the next filter, `s` stars the
    /// picked note.
    fn note_key(&mut self, key: char) {
        if key == 's' {
            if let Some(m) = self.picked
                && let Err(e) = self.engine.toggle_star(m)
            {
                self.status = e;
            }
            return;
        }
        let mut all = vec![NoteFilter::All, NoteFilter::Favorites, NoteFilter::Links];
        all.extend(
            self.engine
                .note_tags()
                .into_iter()
                .map(|(t, _)| NoteFilter::Tag(t)),
        );
        let at = all
            .iter()
            .position(|f| *f == self.note_filter)
            .map_or(0, |i| i + 1);
        self.note_filter = all.get(at).cloned().unwrap_or(NoteFilter::All);
        self.picked = None;
    }

    /// ADR-045: contacts the open one can be introduced to.
    pub fn introducible(&self) -> Vec<usize> {
        let c = &self.engine.data.contacts;
        (0..self.engine.data.people())
            .filter(|&k| k != self.selected)
            .filter(|&k| !c[k].own && !c[k].blocked && !c[k].left)
            .filter(|&k| !self.engine.is_request(&c[k].key))
            .collect()
    }

    /// ADR-045: a menu key about introductions in the open chat.
    fn intro_key(&mut self, key: char) -> Option<Popup> {
        let i = self.selected;
        if key == 'o' {
            return Some(Popup::Introduce(0));
        }
        let done = match (self.engine.pending_intro(i), key) {
            (Some(PendingIntro::Ask { id, .. }), 'a') => self
                .engine
                .answer_intro(i, id, IntroAnswer::Allow)
                .map(|_| None),
            (Some(PendingIntro::Ask { id, .. }), 'c') => self
                .engine
                .answer_intro(i, id, IntroAnswer::AllowIncognito)
                .map(|_| None),
            (Some(PendingIntro::Ask { id, .. }), _) => self
                .engine
                .answer_intro(i, id, IntroAnswer::Decline)
                .map(|_| None),
            (Some(PendingIntro::Offer { id, .. }), add) => {
                self.engine.answer_offer(i, id, add == 'a')
            }
            (None, _) => Err("no introduction here".into()),
        };
        match done {
            Ok(Some(j)) => self.selected = j,
            Ok(None) => {}
            Err(e) => self.status = e,
        }
        None
    }

    fn send(&mut self) {
        if self.run_command() {
            self.stash_draft();
            return;
        }
        self.scroll = 0;
        if let Some(end) = self
            .group_index()
            .and_then(|g| self.engine.group_own_muted_until(g))
        {
            self.status = format!(
                "muted until {} UTC",
                termchat_engine::engine::utc_minute(end)
            );
            return;
        }
        let original = std::mem::take(&mut self.input);
        // `//help` sends `/help`; `// TODO` is no escape and goes as typed.
        let text = match original.strip_prefix('/') {
            Some(rest) if rest.starts_with('/') && commands::reserved(rest) => rest,
            _ => &original,
        };
        if text.trim().is_empty() && (self.current().is_some() || self.group_index().is_some()) {
            return;
        }
        let i = self.selected;
        let group = self.group_index();
        let gone = "the message you answer is gone; Esc to write without it";
        let sent = match (self.compose, group) {
            (Compose::New, Some(g)) => match self.feed.channel() {
                Some(channel) => self.engine.send_group_in_channel(g, channel, text),
                None => Err(FORMER_READ_ONLY.into()),
            },
            (Compose::New, None) => self.engine.send(i, text),
            (Compose::Reply(r), g) => match (self.locate(r), g) {
                (Some(at), Some(g)) => self.engine.reply_group(g, at, text),
                (Some(at), None) => self.engine.reply(i, at, text),
                (None, _) => Err(gone.into()),
            },
            (Compose::Thread(key), g) => match (key.row(self.messages()), g) {
                (Some(at), Some(g)) => self.engine.reply_group_in_thread(g, at, text),
                _ => Err(gone.into()),
            },
            (Compose::Edit(id), g) => match (self.locate(Ref { id, theirs: false }), g) {
                (Some(at), Some(g)) => self.engine.edit_group_message(g, at, text),
                (Some(at), None) => self.engine.edit_message(i, at, text),
                (None, _) => Err("the message is gone; Esc to stop editing".into()),
            },
        };
        match sent {
            Ok(()) => {
                // An open thread keeps taking what is typed, after an edit too.
                self.compose = self.thread.map_or(Compose::New, Compose::Thread);
                if let Some(draft) = self.draft_slot() {
                    draft.clear();
                }
            }
            Err(e) => {
                self.input = original;
                self.status = e;
            }
        }
    }

    fn on_popup_key(&mut self, popup: Popup, k: KeyEvent, settings: &mut Settings) {
        let i = self.selected;
        let keep = match popup {
            Popup::Emoji { mut filter, at } => {
                let choices = self.emoji_filtered(&filter);
                let n = choices.len().max(1);
                match k.code {
                    KeyCode::Esc => None,
                    KeyCode::Up => Some(Popup::Emoji {
                        filter,
                        at: (at + n - 1) % n,
                    }),
                    KeyCode::Down => Some(Popup::Emoji {
                        filter,
                        at: (at + 1) % n,
                    }),
                    KeyCode::Enter => {
                        if let Some(choice) = choices.get(at) {
                            self.input.insert(&choice.reference);
                        }
                        None
                    }
                    _ => {
                        filter.on_key(k);
                        let shown = self.emoji_filtered(&filter).len();
                        let at = at.min(shown.saturating_sub(1));
                        Some(Popup::Emoji { filter, at })
                    }
                }
            }
            Popup::GroupPack(at) => {
                let rows = self.group_pack_rows();
                let keys: Vec<(char, String)> =
                    rows.iter().map(|(c, l, _)| (*c, l.clone())).collect();
                match pick(&keys, at, k) {
                    Err(at) => Some(Popup::GroupPack(at)),
                    Ok(None) => None,
                    Ok(Some(c)) => {
                        let hash = rows.iter().find(|(x, ..)| *x == c).and_then(|r| r.2);
                        if let Some(g) = self.group_index() {
                            self.status = match hash {
                                None => match self.engine.detach_group_pack(g) {
                                    Ok(()) => "group emoji pack removed".into(),
                                    Err(e) => e,
                                },
                                Some(hash) => match self.engine.attach_group_pack(g, &hash) {
                                    Ok((0, _)) => "group emoji pack attached".into(),
                                    Ok((n, _)) => format!(
                                        "attached; {n} members' apps are older and will see text"
                                    ),
                                    Err(e) => e,
                                },
                            };
                        }
                        None
                    }
                }
            }
            Popup::AddPack(mut input) => match k.code {
                KeyCode::Esc => None,
                KeyCode::Enter => {
                    let path = crate::data::expand(input.trim());
                    self.status = match termchat_engine::emoji::read_pack_file(path.as_ref()) {
                        Ok(bytes) => match self.engine.install_emoji_pack(&bytes) {
                            Ok((info, true)) => format!("emoji pack {} installed", info.name),
                            Ok((info, false)) => {
                                format!("emoji pack {} is already installed", info.name)
                            }
                            Err(e) => e,
                        },
                        Err(e) => format!("cannot read pack: {e}"),
                    };
                    None
                }
                _ => {
                    input.on_key(k);
                    Some(Popup::AddPack(input))
                }
            },
            Popup::ChooseSound(mut input) => match k.code {
                KeyCode::Esc => None,
                KeyCode::Enter => {
                    let path = crate::data::expand(input.trim());
                    self.status = match termchat_engine::notify::validate_sound_file(&path) {
                        Ok(()) => {
                            settings.sound_file = Some(path);
                            match settings.save(&settings::path(&self.path)) {
                                Ok(()) => "sound file chosen".into(),
                                Err(e) => format!("cannot save settings: {e}"),
                            }
                        }
                        Err(e) => format!("sound not changed: {e}"),
                    };
                    None
                }
                _ => {
                    input.on_key(k);
                    Some(Popup::ChooseSound(input))
                }
            },
            Popup::Pack { pack, at } => {
                let rows = self.pack_actions();
                match pick(&rows, at, k) {
                    Err(at) => Some(Popup::Pack { pack, at }),
                    Ok(None) => None,
                    Ok(Some(action)) => {
                        let info = self.engine.emoji_packs().get(pack).cloned();
                        if let Some(info) = info {
                            match action {
                                'f' => {
                                    let sent = match self.group_index() {
                                        Some(g) => {
                                            self.engine.forward_emoji_pack_group(&info.hash, g)
                                        }
                                        None => self
                                            .engine
                                            .forward_emoji_pack(&info.hash, self.selected),
                                    };
                                    self.status =
                                        sent.err().unwrap_or_else(|| "emoji pack forwarded".into());
                                }
                                's' => {
                                    let dir = crate::data::expand("~/Downloads");
                                    self.status = match self.engine.emoji_pack_file(&info.hash) {
                                        Ok((name, bytes)) => {
                                            match crate::data::save_new(&dir, &name, &bytes) {
                                                Ok(path) => format!(
                                                    "emoji pack saved to {}",
                                                    path.display()
                                                ),
                                                Err(e) => format!("cannot save pack: {e}"),
                                            }
                                        }
                                        Err(e) => e,
                                    };
                                }
                                'd' => {
                                    self.status = match self.engine.delete_emoji_pack(&info.hash) {
                                        Ok(()) => "emoji pack deleted".into(),
                                        Err(e) => e,
                                    };
                                }
                                _ => {}
                            }
                        }
                        None
                    }
                }
            }
            Popup::Notice(_) | Popup::Commands | Popup::ShowOnce(_) => None,
            Popup::SendOnce(mut s) if k.code != KeyCode::Esc => match s.on_key(k) {
                true => {
                    self.status = match self.engine.send_once(i, &s) {
                        Ok(()) => "secret sent".into(),
                        Err(e) => e,
                    };
                    None
                }
                false => Some(Popup::SendOnce(s)),
            },
            Popup::Leaving => Some(Popup::Leaving),
            Popup::WipeAnyway(_) => {
                if k.code == KeyCode::Char('y') {
                    self.engine.finish_wipe("");
                }
                None
            }
            Popup::Pager { .. } if k.code == KeyCode::Esc => None,
            Popup::Pager {
                doc, mut filter, ..
            } => {
                filter.on_key(k);
                Some(Popup::Pager {
                    doc,
                    filter,
                    scroll: 0,
                })
            }
            Popup::Settings { tab, at } => self.on_settings_key(tab, at, k, settings),
            Popup::Links {
                message,
                mut at,
                mut scroll,
            } => match k.code {
                KeyCode::Esc => None,
                KeyCode::Enter => {
                    if let Some(address) = self.links(message).get(at) {
                        copy_to_clipboard(address);
                        self.status = "address copied".into();
                    } else {
                        self.status = "link address no longer here".into();
                    }
                    None
                }
                code => {
                    match code {
                        KeyCode::Up => at = at.saturating_sub(1),
                        KeyCode::Down => {
                            at = (at + 1).min(self.links(message).len().saturating_sub(1))
                        }
                        _ => {}
                    }
                    if matches!(code, KeyCode::Up | KeyCode::Down) {
                        scroll = 0;
                    }
                    Some(Popup::Links {
                        message,
                        at,
                        scroll,
                    })
                }
            },
            Popup::NewPoll(mut form) => match k.code {
                KeyCode::Esc => None,
                KeyCode::Enter => {
                    let Some(g) = self.group_index() else { return };
                    let options = form
                        .fields
                        .iter()
                        .skip(1)
                        .map(|f| f.trim())
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect();
                    let made = self.write_channel().and_then(|channel| {
                        self.engine.poll_in_channel(
                            g,
                            channel,
                            &form.fields[0],
                            options,
                            form.multi,
                        )
                    });
                    match made {
                        Ok(_) => None,
                        Err(e) => {
                            form.error = e;
                            Some(Popup::NewPoll(form))
                        }
                    }
                }
                code => {
                    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
                    match code {
                        KeyCode::Tab => form.at = (form.at + 1) % form.fields.len(),
                        KeyCode::BackTab => {
                            form.at = (form.at + form.fields.len() - 1) % form.fields.len()
                        }
                        KeyCode::Char('a') if ctrl && form.fields.len() <= MAX_POLL_OPTIONS => {
                            form.at = form.fields.len();
                            form.fields.push(Input::default());
                        }
                        KeyCode::Char('t') if ctrl => form.multi = !form.multi,
                        KeyCode::F(n)
                            if (ROW_KEY..ROW_KEY + form.fields.len() as u8).contains(&n) =>
                        {
                            form.at = usize::from(n - ROW_KEY);
                        }
                        _ => {
                            form.fields[form.at].on_key(k);
                        }
                    }
                    Some(Popup::NewPoll(form))
                }
            },
            Popup::NewEvent(mut form) => match k.code {
                KeyCode::Esc => None,
                KeyCode::Enter => {
                    let Some(g) = self.group_index() else { return };
                    let duration = match form.fields[2].trim().parse::<u64>() {
                        Ok(m) if m <= 43_200 => Some((m * 60) as u32),
                        _ if form.fields[2].trim().is_empty() => None,
                        _ => {
                            form.error = "duration is minutes, at most 30 days".into();
                            return self.popup = Some(Popup::NewEvent(form));
                        }
                    };
                    let place = form.fields[3].trim();
                    let channel = self.write_channel();
                    let done =
                        engine::event_time::parse_event_time(&form.fields[1]).and_then(|at| {
                            self.engine
                                .event_in_channel(
                                    g,
                                    channel?,
                                    &form.fields[0],
                                    at,
                                    duration,
                                    (!place.is_empty()).then(|| place.to_string()),
                                )
                                .map(|_| ())
                        });
                    match done {
                        Ok(()) => None,
                        Err(e) => {
                            form.error = e;
                            Some(Popup::NewEvent(form))
                        }
                    }
                }
                code => {
                    match code {
                        KeyCode::Tab => form.at = (form.at + 1) % form.fields.len(),
                        KeyCode::BackTab => {
                            form.at = (form.at + form.fields.len() - 1) % form.fields.len()
                        }
                        KeyCode::F(n) if (ROW_KEY..ROW_KEY + 4).contains(&n) => {
                            form.at = usize::from(n - ROW_KEY)
                        }
                        _ => {
                            form.fields[form.at].on_key(k);
                        }
                    }
                    Some(Popup::NewEvent(form))
                }
            },
            Popup::ChangeEvent { mut form, target } => match k.code {
                KeyCode::Esc => None,
                KeyCode::Enter => {
                    let Some((g, m)) = self.event_row(target) else {
                        return;
                    };
                    let duration = match form.fields[1].trim().parse::<u64>() {
                        Ok(min) if min <= 43_200 => Some((min * 60) as u32),
                        _ if form.fields[1].trim().is_empty() => None,
                        _ => {
                            form.error = "duration is minutes, at most 30 days".into();
                            return self.popup = Some(Popup::ChangeEvent { form, target });
                        }
                    };
                    match engine::event_time::parse_event_time(&form.fields[0])
                        .and_then(|at| self.engine.change_event(g, m, at, duration))
                    {
                        Ok(()) => None,
                        Err(e) => {
                            form.error = e;
                            Some(Popup::ChangeEvent { form, target })
                        }
                    }
                }
                code => {
                    match code {
                        KeyCode::Tab => form.at = (form.at + 1) % 2,
                        KeyCode::BackTab => form.at = (form.at + 1) % 2,
                        _ => {
                            form.fields[form.at].on_key(k);
                        }
                    }
                    Some(Popup::ChangeEvent { form, target })
                }
            },
            Popup::Event { target } if k.code != KeyCode::Esc => {
                let Some((g, m)) = self.event_row(target) else {
                    return;
                };
                let Some(event) = self.engine.group_event(g, m) else {
                    return;
                };
                match k.code {
                    KeyCode::Char(c @ ('0'..='3')) if event.active => {
                        let pressed = c as u8 - b'0';
                        let answer = if pressed == event.own_answer {
                            0
                        } else {
                            pressed
                        };
                        if let Err(e) = self.engine.answer_event(g, m, answer) {
                            self.status = e;
                        }
                    }
                    KeyCode::Char('5') if !event.cancelled => {
                        if let Err(e) = self.engine.remind_event(g, m, 0) {
                            self.status = e;
                        }
                    }
                    KeyCode::Char('6') if !event.cancelled => {
                        if let Err(e) = self.engine.remind_event(g, m, 900) {
                            self.status = e;
                        }
                    }
                    KeyCode::Char('7') if !event.cancelled => {
                        if let Err(e) = self.engine.remind_event(g, m, 3600) {
                            self.status = e;
                        }
                    }
                    KeyCode::Char('c')
                        if self.engine.data.groups[g].messages[m].mine && !event.cancelled =>
                    {
                        if let Err(e) = self.engine.cancel_event(g, m) {
                            self.status = e;
                        }
                    }
                    KeyCode::Char('t') if self.engine.data.groups[g].messages[m].mine => {
                        let mut form = EventForm::default();
                        let minutes = event
                            .duration
                            .map(|d| (d / 60).to_string())
                            .unwrap_or_default();
                        let start = engine::event_time::show_event_time(event.starts_at);
                        form.fields[0] = Input::from(start.trim_end_matches(" UTC"));
                        form.fields[1] = Input::from(minutes.as_str());
                        return self.popup = Some(Popup::ChangeEvent { form, target });
                    }
                    _ => {}
                }
                Some(Popup::Event { target })
            }
            Popup::Poll {
                target,
                mut show_voters,
                mut scroll,
            } if k.code != KeyCode::Esc => {
                let Some((g, m)) = self.poll_row(target) else {
                    return;
                };
                let Some(poll) = self.engine.group_poll(g, m) else {
                    return;
                };
                match k.code {
                    KeyCode::Char('v') => {
                        show_voters = !show_voters;
                        scroll = 0;
                    }
                    KeyCode::Char('c')
                        if poll.active && self.engine.data.groups[g].messages[m].mine =>
                    {
                        if let Err(e) = self.engine.close_poll(g, m) {
                            self.status = e;
                        }
                    }
                    KeyCode::Char(c @ '0'..='9') if poll.active && !show_voters => {
                        let choice = (c as u8 + 9 - b'0') % 10;
                        if usize::from(choice) < poll.options.len()
                            && let Err(e) = self.engine.toggle_poll_option(g, m, choice)
                        {
                            self.status = e;
                        }
                    }
                    _ => {}
                }
                Some(Popup::Poll {
                    target,
                    show_voters,
                    scroll,
                })
            }
            Popup::AiContact { index, at } => {
                let rows = self.ai_contact_rows(index);
                if rows.is_empty() {
                    None
                } else {
                    match pick(&rows, at, k) {
                        Err(at) => Some(Popup::AiContact { index, at }),
                        Ok(None) => None,
                        Ok(Some('t')) => {
                            if let Some(settings) = self.engine.ai_settings_at(index)
                                && let Err(e) =
                                    self.engine.set_ai_enabled_at(index, !settings.enabled)
                            {
                                self.status = e;
                            }
                            Some(Popup::AiContact { index, at })
                        }
                        Ok(Some('e')) => {
                            if let Some(settings) = self.engine.ai_settings_at(index) {
                                Some(Popup::Form(Form::ai_edit(
                                    index,
                                    &settings.base_url,
                                    &settings.model,
                                )))
                            } else {
                                None
                            }
                        }
                        Ok(Some('k')) => Some(Popup::Form(Form::ai_key(index))),
                        Ok(Some('r')) => {
                            if let Err(e) = self.engine.remove_ai_key_at(index) {
                                self.status = e;
                            }
                            Some(Popup::AiContact { index, at })
                        }
                        Ok(Some('m')) => {
                            if let Err(e) = self.engine.clear_ai_memory_at(index) {
                                self.status = e;
                            } else {
                                self.status =
                                    "AI memory cleared; the provider may keep what was already sent"
                                        .into();
                            }
                            Some(Popup::AiContact { index, at })
                        }
                        Ok(Some('d')) => {
                            if let Err(e) = self.engine.delete_ai_at(index) {
                                self.status = e;
                                Some(Popup::AiContact { index, at })
                            } else {
                                self.selected = 0;
                                self.status = "AI contact deleted".into();
                                None
                            }
                        }
                        Ok(Some(_)) => Some(Popup::AiContact { index, at }),
                    }
                }
            }
            Popup::Menu(at) => match pick(&self.menu(), at, k) {
                Err(at) => Some(Popup::Menu(at)),
                Ok(None) => None,
                Ok(Some('s')) => {
                    let at = theme::index(&settings.theme);
                    Some(Popup::Settings { tab: 0, at })
                }
                Ok(Some('f')) => Some(Popup::SearchAll(SearchAllState::default())),
                Ok(Some('q')) => Some(Popup::Settings { tab: AI_TAB, at: 0 }),
                Ok(Some('k')) => Some(pager(Doc::Keys)),
                Ok(Some('y')) => match self.group_index() {
                    None => None,
                    Some(g) => {
                        let (nickname, icon) = self.engine.group_profile(g);
                        Some(Popup::GroupProfile {
                            nick: Input::from(nickname.as_deref().unwrap_or("")),
                            icon,
                        })
                    }
                },
                Ok(Some('j')) => Some(Popup::GroupPack(0)),
                Ok(Some('x')) => {
                    if let Some(g) = self.group_index() {
                        let seen = self.engine.group_pack(g).map(|p| p.hash);
                        self.status = match seen
                            .ok_or_else(|| "the group has no pack here".to_string())
                            .and_then(|h| self.engine.add_group_pack_to_mine(g, &h))
                        {
                            Ok((info, true)) => format!("emoji pack {} added to yours", info.name),
                            Ok((info, false)) => {
                                format!("emoji pack {} is already yours", info.name)
                            }
                            Err(e) => e,
                        };
                    }
                    None
                }
                Ok(Some('h')) => Some(self.status_form()),
                Ok(Some('p')) => Some(Popup::NewPoll(PollForm::default())),
                Ok(Some('t')) => Some(Popup::NewEvent(EventForm::default())),
                Ok(Some('m')) => Some(pager(Doc::Manual)),
                Ok(Some('n')) => {
                    self.engine.news_seen();
                    Some(pager(Doc::News))
                }
                Ok(Some('b')) => Some(Popup::Form(Form::new(Kind::Backup))),
                Ok(Some('d')) => Some(Popup::Form(Form::ai("", ""))),
                Ok(Some('g')) => Some(Popup::NewGroup(Input::default())),
                Ok(Some('l')) => match self.engine.link_code() {
                    Ok(code) => Some(Popup::LinkCode(code)),
                    Err(e) => {
                        self.status = e;
                        None
                    }
                },
                Ok(Some('v')) => Some(Popup::Devices(0)),
                Ok(Some(c @ ('i' | 'z'))) => {
                    self.place(c);
                    None
                }
                Ok(Some('e')) => Some(Popup::Form(Form::new(Kind::Export))),
                Ok(Some('w')) => Some(Popup::ClearHistory),
                Ok(Some('c')) => {
                    self.next_icon();
                    None
                }
                Ok(Some('u')) => Some(Popup::Later(0)),
                // Invite and add: the same as Ctrl+O and Ctrl+A.
                Ok(Some(c)) => {
                    return self.on_key(
                        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL),
                        true,
                        settings,
                    );
                }
            },
            Popup::Actions(at) => match pick(&self.actions(), at, k) {
                Err(at) => Some(Popup::Actions(at)),
                Ok(None) => None,
                Ok(Some(c @ ('i' | 'z'))) => {
                    self.place(c);
                    None
                }
                Ok(Some(c @ ('f' | 's'))) if self.current().is_some_and(|c| c.notes) => {
                    self.note_key(c);
                    None
                }
                Ok(Some('w')) => {
                    if let Some(c) = self.current() {
                        self.engine.set_dnd_notify(self.selected, !c.dnd_notify);
                    }
                    None
                }
                Ok(Some(c @ ('a' | 'c' | 'n' | 'o'))) => self.intro_key(c),
                // The same as pressing Ctrl+key in the chat.
                Ok(Some(c)) => {
                    return self.on_key(
                        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL),
                        true,
                        settings,
                    );
                }
            },
            Popup::Form(mut f) => match f.on_key(k) {
                Action::Stay => Some(Popup::Form(f)),
                Action::Cancel => None,
                Action::Submit if f.kind == Kind::Wipe => match f.fields[0].trim() {
                    "WIPE" => self.engine.leave(false).then_some(Popup::Leaving),
                    "MOVED" => {
                        self.engine.leave(true);
                        None
                    }
                    _ => {
                        f.error = "type WIPE or MOVED in capitals".into();
                        Some(Popup::Form(f))
                    }
                },
                Action::Submit if f.kind == Kind::SendFile => {
                    match self.submit_send_file(&f.fields[0]) {
                        Ok(popup) => Some(popup),
                        Err(e) => {
                            f.error = e;
                            Some(Popup::Form(f))
                        }
                    }
                }
                Action::Submit => match self.submit(&f) {
                    Ok(done) => Some(Popup::Notice(done)),
                    Err(e) => {
                        f.error = e;
                        Some(Popup::Form(f))
                    }
                },
            },
            Popup::Invite { text, kind } => match k.code {
                KeyCode::Char('c') => {
                    copy_to_clipboard(&text);
                    self.status = "invite copied (if your terminal supports OSC 52)".into();
                    None
                }
                KeyCode::Char('p') if kind == Share::Once => self.public_invite(false),
                KeyCode::Char('i') if kind == Share::Once => {
                    Some(Popup::Incognito(Input::default()))
                }
                KeyCode::Char('n') if kind == Share::Public => {
                    self.status = "new public invite: the old one no longer works".into();
                    self.public_invite(true)
                }
                KeyCode::Char('r') if kind == Share::Once => {
                    let n = self.engine.revoke_invites();
                    self.status = format!("{n} unused one-time invite(s) revoked");
                    None
                }
                _ => None,
            },
            Popup::Bridges {
                mut lines,
                mut input,
                mut error,
            } if k.code != KeyCode::Esc => {
                let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
                match k.code {
                    KeyCode::Char('s') if ctrl => {
                        match self.engine.set_bridges(&lines.join("\n")) {
                            Ok(done) => return self.popup = Some(Popup::Notice(done)),
                            Err(e) => error = e,
                        }
                    }
                    KeyCode::Char('x') if ctrl => lines.clear(),
                    _ if input.on_key(k) && !input.trim().is_empty() => {
                        lines.push(input.take().trim().to_string());
                    }
                    _ => {}
                }
                Some(Popup::Bridges {
                    lines,
                    input,
                    error,
                })
            }
            // Results update as you type; Enter or Esc closes.
            Popup::Search(mut s) if k.code != KeyCode::Esc => match s.on_key(k) {
                true => None,
                false => Some(Popup::Search(s)),
            },
            // A snapshot per query. Up/Down, Enter and mouse rows choose a hit;
            // typing refreshes the snapshot and drops the query with Esc.
            Popup::SearchAll(mut state) if k.code != KeyCode::Esc => {
                let open = match k.code {
                    KeyCode::Up => {
                        let n = state.hits.len().max(1);
                        state.at = (state.at + n - 1) % n;
                        None
                    }
                    KeyCode::Down => {
                        let n = state.hits.len().max(1);
                        state.at = (state.at + 1) % n;
                        None
                    }
                    KeyCode::Enter => Some(state.at),
                    KeyCode::F(n) if n >= ROW_KEY && n < ROW_KEY + SEARCH_ALL_LIMIT as u8 => {
                        Some(usize::from(n - ROW_KEY))
                    }
                    _ => {
                        state.input.on_key(k);
                        refresh_search_all(&self.engine, &mut state);
                        None
                    }
                };
                let hit = open.and_then(|at| {
                    let hit = state.hits.get(at).cloned()?;
                    state.at = at;
                    Some(hit)
                });
                match hit {
                    Some(hit) if self.open_search_hit(&hit) => None,
                    Some(_) => {
                        self.status = "the message is gone".into();
                        Some(Popup::SearchAll(state))
                    }
                    None => Some(Popup::SearchAll(state)),
                }
            }
            Popup::Incognito(mut s) if k.code != KeyCode::Esc => match s.on_key(k) {
                true => {
                    // The invite pops up once its queue exists (ADR-023).
                    self.status = match self.engine.incognito_invite(&s) {
                        Ok(()) => MAKING_IDENTITY.into(),
                        Err(e) => e,
                    };
                    None
                }
                false => Some(Popup::Incognito(s)),
            },
            Popup::Verify => match k.code {
                KeyCode::Char('v') => {
                    self.engine.edit(i, |c| c.verified = !c.verified);
                    None
                }
                KeyCode::Char('q') => Some(Popup::VerifyCode),
                _ => None,
            },
            Popup::VerifyCode => match k.code {
                KeyCode::Esc => None,
                _ => Some(Popup::Verify),
            },
            Popup::Report(text) => {
                if k.code == KeyCode::Char('y') {
                    self.engine.report(i, text);
                }
                None
            }
            Popup::Unsend(key) => {
                if k.code == KeyCode::Char('y') {
                    let at = key.row(self.messages()).ok_or("the message is gone");
                    let group = self.group_index();
                    if let Err(e) = at.map_err(String::from).and_then(|at| match group {
                        Some(g) => self.engine.delete_group_message(g, at),
                        None => self.engine.delete_message(i, at),
                    }) {
                        self.status = e;
                    }
                }
                self.picked = None;
                None
            }
            Popup::Delete => {
                if k.code == KeyCode::Char('y') && i < self.engine.data.people() {
                    self.engine.delete(i);
                    self.selected = i.saturating_sub(1);
                }
                None
            }
            // Ctrl+N: from a new identity of its own (ADR-014).
            Popup::Add(s)
                if k.code == KeyCode::Char('n') && k.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                match self.engine.add(&s, true) {
                    Ok(i) => self.select(i),
                    Err(e) => self.status = e,
                }
                None
            }
            Popup::Add(mut s) if k.code != KeyCode::Esc => match s.on_key(k) {
                true => {
                    // ADR-078: a group code is not a contact invite; it joins a group.
                    if s.trim().starts_with("termchat-group:") {
                        match termchat_core::proto::GroupCode::decode(&s) {
                            Ok(_) => Some(Popup::JoinGroup {
                                code: s.trim().to_string(),
                                nick: Input::default(),
                            }),
                            Err(_) => {
                                self.status = "that group code does not parse".into();
                                Some(Popup::Add(s))
                            }
                        }
                    } else {
                        match self.engine.add(&s, false) {
                            Ok(i) => self.select(i),
                            Err(e) => self.status = e,
                        }
                        None
                    }
                }
                false => Some(Popup::Add(s)),
            },
            Popup::NewGroup(mut s) if k.code != KeyCode::Esc => match s.on_key(k) {
                true => match self.engine.create_group(&s) {
                    Ok(g) => {
                        let at = self.engine.data.people() + g;
                        self.select(at);
                        None
                    }
                    Err(e) => {
                        self.status = e;
                        Some(Popup::NewGroup(s))
                    }
                },
                false => Some(Popup::NewGroup(s)),
            },
            Popup::Members(at) => {
                let Some(g) = self.group_index() else { return };
                let group = &self.engine.data.groups[g];
                let n = group.members().len();
                let admin = group.is_admin();
                let me = self.engine.me();
                let admins = group.admin_keys();
                let moderators = group.moderator_keys();
                let main = admin && admins.first() == Some(&me);
                let helper = admin && !main && admins.contains(&me);
                // The highlighted member, not us.
                let other = group
                    .members()
                    .get(at)
                    .map(|m| m.ed25519)
                    .filter(|k| *k != me);
                let moderator_choice = main && other.is_some_and(|key| !admins.contains(&key));
                let can_mute = other.is_some_and(|key| self.engine.can_mute_member(g, &key));
                match k.code {
                    KeyCode::Up => Some(Popup::Members(at.saturating_sub(1))),
                    KeyCode::Down => Some(Popup::Members((at + 1).min(n.saturating_sub(1)))),
                    KeyCode::Char('a') if admin => Some(Popup::InviteToGroup(0)),
                    KeyCode::Char('l') => Some(Popup::ModLog(0)),
                    KeyCode::Char('c')
                        if self.engine.can_edit_channels(g) || self.engine.channels_offered(g) =>
                    {
                        Some(Popup::Channels(0))
                    }
                    KeyCode::Char('x') if main => other.map(Popup::RemoveMember),
                    KeyCode::Char('m') if main => other.map(|k| {
                        let what = if admins.contains(&k) {
                            AdminChange::Unmake
                        } else {
                            AdminChange::Make
                        };
                        Popup::Admin(what, k)
                    }),
                    KeyCode::Char('o') if moderator_choice => other.map(|k| {
                        let what = if moderators.contains(&k) {
                            AdminChange::RemoveModerator
                        } else {
                            AdminChange::MakeModerator
                        };
                        Popup::Admin(what, k)
                    }),
                    KeyCode::Char('b') if self.engine.can_edit_labels(g) => {
                        group.members().get(at).map(|m| {
                            Popup::MentionLabels(
                                m.ed25519,
                                Input::from(
                                    group
                                        .labels_of(&m.ed25519)
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                        .as_str(),
                                ),
                            )
                        })
                    }
                    KeyCode::Char('t') if can_mute => other.map(Popup::MuteMember),
                    KeyCode::Char('g') if main => {
                        let mut failed = None;
                        if self.engine.group_join_code(g).is_none()
                            && let Err(e) = self.engine.issue_group_code(g)
                        {
                            failed = Some(e);
                        }
                        match failed {
                            Some(e) => {
                                self.status = e;
                                Some(Popup::Members(at))
                            }
                            None => Some(Popup::GroupCode),
                        }
                    }
                    KeyCode::Char('B') => {
                        if let Some(key) = other {
                            let lifted = self.engine.blocked_in_group(&key);
                            self.engine.block_in_group(key, !lifted);
                            self.status = match lifted {
                                true => "unblocked; their posts show again".into(),
                                false => {
                                    "blocked in every group of yours; new posts stay hidden".into()
                                }
                            };
                        }
                        Some(Popup::Members(at))
                    }
                    KeyCode::Char('R') => match other {
                        Some(who) => Some(Popup::ReportMember {
                            who,
                            input: Input::default(),
                        }),
                        None => Some(Popup::Members(at)),
                    },
                    KeyCode::Char('h') if main => {
                        other.map(|k| Popup::Admin(AdminChange::HandOver, k))
                    }
                    KeyCode::Char('d') if helper => Some(Popup::Admin(AdminChange::StepDown, me)),
                    KeyCode::Esc => None,
                    _ => Some(Popup::Members(at)),
                }
            }
            Popup::ModLog(scroll) => match k.code {
                KeyCode::Esc => None,
                _ => Some(Popup::ModLog(scroll)),
            },
            Popup::Introduce(to) => {
                let others = self.introducible();
                match k.code {
                    KeyCode::Up => Some(Popup::Introduce(to.saturating_sub(1))),
                    KeyCode::Down => Some(Popup::Introduce(
                        (to + 1).min(others.len().saturating_sub(1)),
                    )),
                    KeyCode::Enter => {
                        let sent = match others.get(to) {
                            Some(&k) => self.engine.introduce_contacts(self.selected, k),
                            None => Err("nobody to introduce them to".into()),
                        };
                        self.status = match sent {
                            Ok(()) => "asked; they answer in their chat".into(),
                            Err(e) => e,
                        };
                        None
                    }
                    KeyCode::Esc => None,
                    _ => Some(Popup::Introduce(to)),
                }
            }
            Popup::AiFile {
                preview,
                contact,
                instruction,
                uses_composer,
            } => match k.code {
                KeyCode::Enter => {
                    match self
                        .engine
                        .send_ai_file(contact, preview.token, &instruction)
                    {
                        Ok(()) => {
                            if uses_composer {
                                self.input.take();
                                if let Some(draft) = self.draft_slot() {
                                    draft.clear();
                                }
                            }
                            self.status = "file sent to the AI provider".into();
                        }
                        Err(e) => {
                            self.engine.cancel_ai_file(preview.token);
                            self.status = e;
                        }
                    }
                    None
                }
                KeyCode::Esc => {
                    self.engine.cancel_ai_file(preview.token);
                    None
                }
                _ => Some(Popup::AiFile {
                    preview,
                    contact,
                    instruction,
                    uses_composer,
                }),
            },
            Popup::Forward { at, to, confirm_ai } => {
                let n = self.engine.data.people();
                let last = (n + self.engine.data.groups.len()).saturating_sub(1);
                match k.code {
                    KeyCode::Up => Some(Popup::Forward {
                        at,
                        to: to.saturating_sub(1),
                        confirm_ai: false,
                    }),
                    KeyCode::Down => Some(Popup::Forward {
                        at,
                        to: (to + 1).min(last),
                        confirm_ai: false,
                    }),
                    KeyCode::Enter => {
                        let ai = to < n && self.engine.data.contacts[to].ai;
                        let msgs = self.messages();
                        let what = at.row(msgs).and_then(|n| msgs[n].forwardable());
                        if ai && matches!(what, Some(data::Forward::File(..))) {
                            let prepared = match what {
                                Some(data::Forward::File(name, bytes)) => {
                                    self.engine.prepare_ai_file(to, &name, bytes)
                                }
                                _ => Err("the message is gone".into()),
                            };
                            match prepared {
                                Ok(preview) => Some(Popup::AiFile {
                                    preview,
                                    contact: to,
                                    instruction: String::new(),
                                    uses_composer: false,
                                }),
                                Err(e) => {
                                    self.status = e;
                                    None
                                }
                            }
                        } else if ai && !confirm_ai {
                            Some(Popup::Forward {
                                at,
                                to,
                                confirm_ai: true,
                            })
                        } else {
                            let sent = match (what, to.checked_sub(n)) {
                                (None, _) => Err("the message is gone".to_string()),
                                (Some(w), Some(g)) => self.engine.forward_group(g, w),
                                (Some(w), None) => self.engine.forward(to, w),
                            };
                            self.status = match sent {
                                Ok(()) => "forwarded".into(),
                                Err(e) => e,
                            };
                            self.picked = None;
                            None
                        }
                    }
                    KeyCode::Esc => None,
                    _ => Some(Popup::Forward { at, to, confirm_ai }),
                }
            }
            Popup::InviteToGroup(at) => {
                let Some(g) = self.group_index() else { return };
                let rows = self.engine.invitable(g);
                match k.code {
                    KeyCode::Up => Some(Popup::InviteToGroup(at.saturating_sub(1))),
                    KeyCode::Down => Some(Popup::InviteToGroup(
                        (at + 1).min(rows.len().saturating_sub(1)),
                    )),
                    KeyCode::Enter => {
                        if let Some(&i) = rows.get(at)
                            && let Err(e) = self.engine.invite_to_group(g, i)
                        {
                            self.status = e;
                        } else if !rows.is_empty() {
                            self.status = "invited: they join from their chat with you".into();
                        }
                        None
                    }
                    KeyCode::Esc => None,
                    _ => Some(Popup::InviteToGroup(at)),
                }
            }
            Popup::RemoveMember(who) => {
                if k.code == KeyCode::Char('y')
                    && let Some(g) = self.group_index()
                    && let Err(e) = self.engine.remove_from_group(g, &who)
                {
                    self.status = e;
                }
                None
            }
            Popup::GroupCode => match k.code {
                KeyCode::Char('c') => {
                    if let Some(g) = self.group_index()
                        && let Some((code, _)) = self.engine.group_join_code(g)
                    {
                        copy_to_clipboard(&code);
                        self.status = "group code copied (if your terminal supports OSC 52)".into();
                    }
                    Some(Popup::GroupCode)
                }
                KeyCode::Char('r') => {
                    if let Some(g) = self.group_index() {
                        self.engine.revoke_group_code(g);
                        self.status = "group code revoked".into();
                    }
                    None
                }
                _ => None,
            },
            Popup::JoinGroup { code, mut nick } if k.code != KeyCode::Esc => match nick.on_key(k) {
                true => {
                    if nick.trim().is_empty() {
                        self.status = "the group needs a nickname for you".into();
                        Some(Popup::JoinGroup { code, nick })
                    } else {
                        match self.engine.join_group_with_code(&code, nick.trim()) {
                            Ok(()) => {
                                self.status =
                                    "asking to join; the group appears when the answer arrives"
                                        .into();
                                None
                            }
                            Err(e) => {
                                self.status = e;
                                Some(Popup::JoinGroup { code, nick })
                            }
                        }
                    }
                }
                false => Some(Popup::JoinGroup { code, nick }),
            },
            Popup::ReportMember { who, mut input } if k.code != KeyCode::Esc => {
                match input.on_key(k) {
                    true => {
                        if input.trim().is_empty() {
                            self.status = "type what happened first".into();
                            Some(Popup::ReportMember { who, input })
                        } else {
                            if let Some(g) = self.group_index() {
                                self.engine
                                    .report_in_group(g, who, input.trim().to_string());
                                self.status =
                                    "reported to the relay; blocked in your groups".into();
                            }
                            None
                        }
                    }
                    false => Some(Popup::ReportMember { who, input }),
                }
            }
            Popup::LinkCode(code) => match k.code {
                KeyCode::Char('c') => {
                    copy_to_clipboard(&code);
                    self.status = "link code copied (if your terminal supports OSC 52)".into();
                    Some(Popup::LinkCode(code))
                }
                _ => None,
            },
            Popup::Devices(at) => {
                let rows = self.engine.device_rows();
                let main = self.engine.is_primary();
                match k.code {
                    KeyCode::Up => Some(Popup::Devices(at.saturating_sub(1))),
                    KeyCode::Down => {
                        Some(Popup::Devices((at + 1).min(rows.len().saturating_sub(1))))
                    }
                    KeyCode::Char('a') if main => Some(Popup::AddDevice(Input::default())),
                    KeyCode::Char('r') if main => rows
                        .get(at)
                        .map(|(k, l)| Popup::RenameDevice(*k, Input::from(l.as_str()))),
                    KeyCode::Char('x') if main => rows
                        .get(at)
                        .map(|(k, _)| *k)
                        .filter(|k| *k != self.engine.me())
                        .map(Popup::RemoveDevice),
                    KeyCode::Esc => None,
                    _ => Some(Popup::Devices(at)),
                }
            }
            Popup::AddDevice(mut s) if k.code != KeyCode::Esc => match s.on_key(k) {
                true => match self.engine.add_device(&s) {
                    Ok(i) => Some(Popup::Link(i)),
                    Err(e) => {
                        self.status = e;
                        None
                    }
                },
                false => Some(Popup::AddDevice(s)),
            },
            Popup::RenameDevice(key, mut s) if k.code != KeyCode::Esc => match s.on_key(k) {
                true => {
                    if let Err(e) = self.engine.set_device_label(&key, &s) {
                        self.status = e;
                    }
                    Some(Popup::Devices(0))
                }
                false => Some(Popup::RenameDevice(key, s)),
            },
            Popup::Link(i) => match k.code {
                KeyCode::Char('y') if self.engine.link_waiting(i) => Some(Popup::Link(i)),
                KeyCode::Char('y') => {
                    self.engine.confirm_link(i);
                    self.status = LINK_CONFIRMED.into();
                    None
                }
                KeyCode::Char('n') => {
                    self.engine.delete(i);
                    self.status = "linking cancelled".into();
                    None
                }
                _ => Some(Popup::Link(i)),
            },
            Popup::RemoveDevice(key) => {
                if k.code == KeyCode::Char('y') {
                    match self.engine.remove_device(&key) {
                        Ok(()) => self.status = "device removed".into(),
                        Err(e) => self.status = e,
                    }
                }
                None
            }
            Popup::Channels(at) => {
                let Some(g) = self.group_index() else { return };
                let rows = self.channel_rows();
                let n = rows.len();
                let at = at.min(n.saturating_sub(1));
                let admin = self.engine.can_edit_channels(g);
                // Custom channels only: #general and the former row stay put.
                let custom = match rows.get(at) {
                    Some((engine::GroupFeed::Channel(id), c)) if !c.former && at > 0 => Some(*id),
                    _ => None,
                };
                let done = |r: Result<(), String>, s: &mut String| {
                    if let Err(e) = r {
                        *s = e;
                    }
                };
                match k.code {
                    KeyCode::Up => Some(Popup::Channels(at.saturating_sub(1))),
                    KeyCode::Down => Some(Popup::Channels((at + 1).min(n.saturating_sub(1)))),
                    KeyCode::Enter => {
                        if let Some((feed, _)) = rows.get(at) {
                            self.switch_feed(*feed);
                        }
                        None
                    }
                    KeyCode::Char('m') => {
                        if let Some((engine::GroupFeed::Channel(id), _)) = rows.get(at) {
                            match self.engine.cycle_channel_mute(g, *id) {
                                Ok(until) => {
                                    self.status =
                                        format!("channel mute: {}", engine::mute_label(until))
                                }
                                Err(e) => self.status = e,
                            }
                        }
                        Some(Popup::Channels(at))
                    }
                    KeyCode::Char('n') if admin => {
                        Some(Popup::ChannelName(None, Input::default(), false))
                    }
                    KeyCode::Char('e') if admin => custom.map(|id| {
                        let name = rows[at].1.name.as_str();
                        Popup::ChannelName(Some(id), Input::from(name), rows[at].1.admins_only)
                    }),
                    KeyCode::Char('u') if admin => {
                        if let Some(id) = custom {
                            done(
                                self.engine.move_group_channel(g, id, at.saturating_sub(2)),
                                &mut self.status,
                            );
                        }
                        Some(Popup::Channels(at.saturating_sub(1).max(1)))
                    }
                    KeyCode::Char('d') if admin => {
                        if let Some(id) = custom {
                            done(self.engine.move_group_channel(g, id, at), &mut self.status);
                        }
                        Some(Popup::Channels(at + 1))
                    }
                    KeyCode::Char('x') if admin => custom.map(Popup::RemoveChannel),
                    KeyCode::Char('r') if admin => match rows.get(at) {
                        Some((engine::GroupFeed::Channel(id), c)) if !c.former => {
                            let rules = self.current_group().and_then(|x| x.shown_rules(id));
                            let slow = rules.map_or(0, |r| r.slow);
                            Some(Popup::ChannelRules {
                                channel: *id,
                                slow: SLOW_MODE_SECS.iter().position(|&s| s == slow).unwrap_or(0),
                                speakers: rules.map(|r| r.speakers.clone()).unwrap_or_default(),
                                at: 0,
                            })
                        }
                        _ => Some(Popup::Channels(at)),
                    },
                    KeyCode::Esc => None,
                    _ => Some(Popup::Channels(at)),
                }
            }
            Popup::ChannelName(id, mut input, admins_only) => {
                let Some(g) = self.group_index() else { return };
                if k.code == KeyCode::Esc {
                    Some(Popup::Channels(0))
                } else if k.code == KeyCode::Tab {
                    Some(Popup::ChannelName(id, input, !admins_only))
                } else if !input.on_key(k) {
                    Some(Popup::ChannelName(id, input, admins_only))
                } else {
                    let name = input.trim().to_owned();
                    let done = match id {
                        Some(id) => self.engine.update_channel(g, id, &name, Some(admins_only)),
                        None => self
                            .engine
                            .create_channel(g, &name, admins_only)
                            .map(|_| ()),
                    };
                    match done {
                        Ok(()) => Some(Popup::Channels(0)),
                        Err(e) => {
                            self.status = e;
                            Some(Popup::ChannelName(id, input, admins_only))
                        }
                    }
                }
            }
            Popup::ChannelRules {
                channel,
                mut slow,
                mut speakers,
                mut at,
            } => {
                let Some(g) = self.group_index() else { return };
                let choices = self.speaker_choices(channel);
                match k.code {
                    KeyCode::Esc => Some(Popup::Channels(0)),
                    KeyCode::Enter => {
                        // Speakers who left or became admins drop out here.
                        speakers.retain(|s| choices.iter().any(|(k, _)| k == s));
                        let secs = SLOW_MODE_SECS[slow];
                        match self
                            .engine
                            .set_channel_rules(g, channel, secs, speakers.clone())
                        {
                            Ok(()) => Some(Popup::Channels(0)),
                            Err(e) => {
                                self.status = e;
                                Some(Popup::ChannelRules {
                                    channel,
                                    slow,
                                    speakers,
                                    at,
                                })
                            }
                        }
                    }
                    code => {
                        match code {
                            KeyCode::Left => slow = slow.saturating_sub(1),
                            KeyCode::Right => slow = (slow + 1).min(SLOW_MODE_SECS.len() - 1),
                            KeyCode::Up => at = at.saturating_sub(1),
                            KeyCode::Down => at = (at + 1).min(choices.len().saturating_sub(1)),
                            KeyCode::Char(' ') => {
                                if let Some((key, _)) = choices.get(at) {
                                    match speakers.iter().position(|s| s == key) {
                                        Some(i) => _ = speakers.remove(i),
                                        None => speakers.push(*key),
                                    }
                                }
                            }
                            _ => {}
                        }
                        Some(Popup::ChannelRules {
                            channel,
                            slow,
                            speakers,
                            at,
                        })
                    }
                }
            }
            Popup::RemoveChannel(id) => {
                let Some(g) = self.group_index() else { return };
                match k.code {
                    KeyCode::Enter | KeyCode::Char('y') => {
                        if let Err(e) = self.engine.remove_group_channel(g, id) {
                            self.status = e;
                        }
                        Some(Popup::Channels(0))
                    }
                    _ => Some(Popup::Channels(0)),
                }
            }
            Popup::MentionLabels(who, mut input) => {
                let Some(g) = self.group_index() else { return };
                if k.code == KeyCode::Esc {
                    None
                } else if !input.on_key(k) {
                    Some(Popup::MentionLabels(who, input))
                } else if let Err(e) = self.engine.set_member_labels(g, &who, &input) {
                    self.status = e;
                    Some(Popup::MentionLabels(who, input))
                } else {
                    None
                }
            }
            Popup::MuteMember(who) => {
                let Some(g) = self.group_index() else { return };
                let seconds = match k.code {
                    KeyCode::Char('1') => Some(termchat_core::proto::MUTE_HOUR),
                    KeyCode::Char('2') => Some(termchat_core::proto::MUTE_DAY),
                    KeyCode::Char('3') => Some(termchat_core::proto::MUTE_WEEK),
                    _ => None,
                };
                let done = match (seconds, k.code) {
                    (Some(seconds), _) => self.engine.mute_member(g, &who, seconds),
                    (None, KeyCode::Char('u')) => self.engine.unmute_member(g, &who),
                    _ => Ok(()),
                };
                if let Err(e) = done {
                    self.status = e;
                }
                None
            }
            Popup::SshKey {
                from,
                keys,
                at,
                plan,
            } => {
                use crate::ssh::Change;
                let shown = plan.as_ref().ok().map(std::mem::discriminant);
                let go = matches!(
                    (k.code, &plan),
                    (KeyCode::Char('y'), Ok(Change::Append(_)))
                        | (KeyCode::Char('r'), Ok(Change::Replace { .. }))
                );
                match k.code {
                    KeyCode::Tab if keys.len() > 1 => {
                        let next = (at + 1) % keys.len();
                        Some(ssh_popup(from, keys, next))
                    }
                    _ if go => {
                        // Read again: write only what the window showed.
                        let key = &keys[at];
                        let fresh = ssh_plan(key);
                        self.status = match fresh {
                            Ok(fresh) if Some(std::mem::discriminant(&fresh)) == shown => {
                                let dir = crate::ssh::ssh_dir().unwrap_or_default();
                                match crate::ssh::write(&dir, key.file(), &fresh) {
                                    Ok(()) => format!("added to ~/.ssh/{}", key.file().name()),
                                    Err(e) => e,
                                }
                            }
                            Ok(_) => format!(
                                "~/.ssh/{} changed meanwhile: open the key again",
                                key.file().name()
                            ),
                            Err(e) => e,
                        };
                        None
                    }
                    KeyCode::Esc | KeyCode::Char('q') => None,
                    _ => Some(Popup::SshKey {
                        from,
                        keys,
                        at,
                        plan,
                    }),
                }
            }
            Popup::RemoveForEveryone(key) => {
                if k.code == KeyCode::Char('y') {
                    let at = key
                        .row(self.messages())
                        .ok_or_else(|| "the message is gone".to_string());
                    let done = match (at, self.group_index()) {
                        (Ok(at), Some(g)) => self.engine.mod_delete_message(g, at),
                        (Err(e), _) => Err(e),
                        _ => Err("not in a group".into()),
                    };
                    if let Err(e) = done {
                        self.status = e;
                    }
                }
                self.picked = None;
                None
            }
            Popup::Admin(what, who) => {
                let Some(g) = self.group_index() else { return };
                let done = match (what, k.code) {
                    (AdminChange::Make, KeyCode::Char('y')) => self.engine.make_admin(g, &who),
                    (AdminChange::Unmake, KeyCode::Char('y')) => self.engine.remove_admin(g, &who),
                    (AdminChange::StepDown, KeyCode::Char('y')) => self.engine.step_down(g),
                    (AdminChange::HandOver, KeyCode::Char('y')) => {
                        self.engine.hand_over_group(g, &who, false)
                    }
                    (AdminChange::HandOver, KeyCode::Char('l')) => {
                        self.engine.hand_over_group(g, &who, true)
                    }
                    (AdminChange::MakeModerator, KeyCode::Char('y')) => {
                        self.engine.make_moderator(g, &who)
                    }
                    (AdminChange::RemoveModerator, KeyCode::Char('y')) => {
                        self.engine.remove_moderator(g, &who)
                    }
                    _ => Ok(()),
                };
                if let Err(e) = done {
                    self.status = e;
                }
                None
            }
            Popup::ClearHistory => {
                if k.code == KeyCode::Char('y') {
                    let done = match self.group_index() {
                        Some(g) => self.engine.clear_group_history(g),
                        None => self.engine.clear_chat(self.selected),
                    };
                    self.status = match done {
                        Ok(()) => "history cleared on this device".into(),
                        Err(e) => e,
                    };
                }
                None
            }
            Popup::Later(at) => match pick(&self.later_rows(), at, k) {
                Err(at) => Some(Popup::Later(at)),
                Ok(None) => None,
                Ok(Some(c @ '1'..='9')) => {
                    let s = engine::LATER[c as usize - '1' as usize];
                    let text = self.input.to_string();
                    let done = match self.group_index() {
                        Some(g) => self.write_channel().and_then(|channel| {
                            self.engine.send_group_later_in_channel(
                                g,
                                channel,
                                &text,
                                engine::now() + s,
                            )
                        }),
                        None => self
                            .engine
                            .send_later(self.selected, &text, engine::now() + s),
                    };
                    match done {
                        Ok(()) => {
                            self.input = Input::default();
                            self.stash_draft();
                            self.status = format!("goes in {}", engine::span(s));
                        }
                        Err(e) => self.status = e,
                    }
                    None
                }
                Ok(Some(c)) => {
                    let n = c as usize - 'a' as usize;
                    let done = match self.group_index() {
                        Some(g) => self.engine.cancel_group_later(g, n),
                        None => self.engine.cancel_later(self.selected, n),
                    };
                    if let Err(e) = done {
                        self.status = e;
                    }
                    (!self.later_rows().is_empty()).then_some(Popup::Later(0))
                }
            },
            Popup::Remind { id, row } => match pick(&remind_rows(), row, k) {
                Err(row) => Some(Popup::Remind { id, row }),
                Ok(None) => None,
                Ok(Some(c)) => {
                    let s = engine::LATER[c as usize - '1' as usize];
                    let done = match self.group_index() {
                        Some(g) => self.engine.remind_group(g, id, engine::now() + s),
                        None => self.engine.remind(self.selected, id, engine::now() + s),
                    };
                    self.status = match done {
                        Ok(()) => format!("reminder in {}", engine::span(s)),
                        Err(e) => e,
                    };
                    None
                }
            },
            Popup::DeleteHere => {
                if k.code == KeyCode::Char('y') {
                    let marked = std::mem::take(&mut self.marked);
                    let rows: Vec<usize> = marked.iter().filter_map(|r| self.locate(*r)).collect();
                    let done = match self.group_index() {
                        Some(g) => self.engine.delete_group_here(g, &rows),
                        None => self.engine.delete_here(self.selected, &rows),
                    };
                    self.picked = None;
                    self.status = match done {
                        Ok(n) => format!("{n} deleted on this device"),
                        Err(e) => e,
                    };
                }
                None
            }
            Popup::LeaveGroup => {
                if k.code == KeyCode::Char('y')
                    && let Some(g) = self.group_index()
                    && let Err(e) = self.engine.leave_group(g)
                {
                    self.status = e;
                }
                None
            }
            Popup::SetStatus { mut text, dnd, end } if k.code != KeyCode::Esc => {
                let ends = self.status_ends();
                let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
                // Ctrl+D: the switch (space belongs to the text). Tab: the
                // end. Ctrl+X: clear.
                if k.code == KeyCode::Char('d') && ctrl {
                    Some(Popup::SetStatus {
                        text,
                        dnd: !dnd,
                        end,
                    })
                } else if k.code == KeyCode::Tab {
                    Some(Popup::SetStatus {
                        text,
                        dnd,
                        end: (end + 1) % ends.len(),
                    })
                } else if k.code == KeyCode::Char('x') && ctrl {
                    self.status = match self.engine.clear_my_status() {
                        Ok(()) => "status cleared".into(),
                        Err(e) => e,
                    };
                    None
                } else {
                    match text.on_key(k) {
                        true => {
                            let until = ends
                                .get(end)
                                .and_then(|(_, s)| s.map(|s| termchat_engine::engine::now() + s));
                            let line = text.trim();
                            let line = (!line.is_empty()).then_some(line);
                            self.status = match self.engine.set_my_status(dnd, line, until) {
                                Ok(()) => "status saved".into(),
                                Err(e) => e,
                            };
                            None
                        }
                        false => Some(Popup::SetStatus { text, dnd, end }),
                    }
                }
            }
            Popup::GroupProfile { mut nick, icon } if k.code != KeyCode::Esc => {
                // Tab cycles the icon: the letter, then the fifteen drawings.
                if k.code == KeyCode::Tab {
                    let icon = match icon {
                        None => Some(0),
                        Some(i) if i + 1 < termchat_core::proto::GROUP_ICON_COUNT => Some(i + 1),
                        Some(_) => None,
                    };
                    Some(Popup::GroupProfile { nick, icon })
                } else {
                    match nick.on_key(k) {
                        true => {
                            if let Some(g) = self.group_index() {
                                let name = nick.trim();
                                let nickname =
                                    (!name.is_empty()).then(|| name.chars().take(64).collect());
                                match self.engine.set_group_profile(g, nickname, icon) {
                                    Ok(()) => self.status = "group profile saved".into(),
                                    Err(e) => self.status = e,
                                }
                            }
                            None
                        }
                        false => Some(Popup::GroupProfile { nick, icon }),
                    }
                }
            }
            Popup::Rename(mut s) if k.code != KeyCode::Esc => match s.on_key(k) {
                true => {
                    let name = s.trim();
                    let name = (!name.is_empty()).then(|| name.chars().take(64).collect());
                    self.engine.edit(i, |c| c.petname = name);
                    None
                }
                false => Some(Popup::Rename(s)),
            },
            Popup::Add(_)
            | Popup::AddDevice(_)
            | Popup::RenameDevice(..)
            | Popup::NewGroup(_)
            | Popup::Poll { .. }
            | Popup::Event { .. }
            | Popup::Rename(_)
            | Popup::Incognito(_)
            | Popup::SendOnce(_)
            | Popup::Search(_)
            | Popup::SearchAll(_)
            | Popup::GroupProfile { .. }
            | Popup::SetStatus { .. }
            | Popup::Bridges { .. }
            | Popup::JoinGroup { .. }
            | Popup::ReportMember { .. } => None,
        };
        self.popup = keep;
    }

    fn submit_send_file(&mut self, path: &str) -> Result<Popup, String> {
        let (name, bytes) = data::read_document(&form::expand(path))?;
        if let Some(g) = self.group_index() {
            let channel = self.feed.channel().ok_or(FORMER_READ_ONLY)?;
            self.engine
                .send_group_file_in_channel(g, channel, &name, bytes)?;
        } else if self.current().is_some_and(|c| c.ai) {
            let preview = self.engine.prepare_ai_file(self.selected, &name, bytes)?;
            return Ok(Popup::AiFile {
                preview,
                contact: self.selected,
                instruction: self.input.to_string(),
                uses_composer: true,
            });
        } else {
            self.engine.send_file(self.selected, &name, bytes)?;
        }
        Ok(Popup::Notice(format!(
            "Sending {name}; progress shows in the chat."
        )))
    }

    /// Settings forms. `Ok` carries what to tell the user.
    fn submit(&mut self, f: &Form) -> Result<String, String> {
        match f.kind {
            Kind::Backup => {
                if f.fields[0].trim().is_empty() {
                    return Err("where should it go? A USB stick, for example".into());
                }
                let path = form::expand(&f.fields[0]);
                let duress = match f.fields[3].is_empty() && f.fields[4].is_empty() {
                    true => None,
                    false => Some(f.new_password(3)?),
                };
                self.engine.backup(&path, f.new_password(1)?, duress)?;
                let warning = match duress {
                    Some(_) => "\nThe backup's duress password erases it on restore.",
                    None => "",
                };
                Ok(format!(
                    "Backup written to {}.\nMove it off this device: a wipe erases it only while it\nstays at this path. Restore: Ctrl+B on the first-run screen.{warning}",
                    path.display()
                ))
            }
            Kind::Duress => {
                let duress = match f.fields[1].is_empty() {
                    true => None,
                    false => Some(f.new_password(1)?),
                };
                self.engine.set_duress(&f.fields[0], duress)
            }
            Kind::Password => {
                self.engine
                    .change_password(&f.fields[0], f.new_password(1)?)?;
                Ok("Password changed.".into())
            }
            Kind::Export => {
                let export = match self.group_index() {
                    Some(g) => self.engine.export_group(g),
                    None => self.current().and(self.engine.export_chat(self.selected)),
                };
                let (name, text) = export.ok_or("open a chat first")?;
                let dir = form::expand(&f.fields[0]);
                let path = crate::data::save_new(&dir, &name, text.as_bytes())
                    .map_err(|e| format!("cannot save: {e}"))?;
                Ok(format!(
                    "Exported to {}. It is not encrypted: delete it when done.",
                    path.display()
                ))
            }
            Kind::SaveBlock => {
                let block = f.blocks.first().ok_or("no block selected")?;
                let path = crate::data::save_new(
                    &form::expand(&f.fields[0]),
                    block.name,
                    block.text.as_bytes(),
                )
                .map_err(|e| format!("cannot save: {e}"))?;
                Ok(format!("saved to {}", path.display()))
            }
            Kind::SaveFile if self.group_index().is_some() => {
                let g = self.group_index().ok_or("no group open")?;
                let m = self
                    .engine
                    .unsaved_group_file(g)
                    .ok_or("no unsaved file in this group")?;
                if f.fields[0].trim() == "DISCARD" {
                    self.engine.discard_group_file(g, m);
                    return Ok("File discarded.".into());
                }
                let path = self
                    .engine
                    .save_group_file(g, m, &form::expand(&f.fields[0]))?;
                Ok(format!("Saved to {}.", path.display()))
            }
            Kind::SaveFile => {
                let i = self.selected;
                let m = self
                    .engine
                    .unsaved_file(i)
                    .ok_or("no unsaved file in this chat")?;
                let offered = self.engine.data.contacts[i].messages[m]
                    .file
                    .as_ref()
                    .is_some_and(|f| f.offered());
                if f.fields[0].trim() == "DISCARD" {
                    self.engine.discard_file(i, m);
                    return Ok(match offered {
                        true => "Offer declined.".into(),
                        false => "File discarded.".into(),
                    });
                }
                // ADR-043: an offer is asked for first, saved once it is here.
                if offered {
                    self.engine.download_file(i, m)?;
                    return Ok("Downloading. Ctrl+G saves it once it is here.".into());
                }
                let path = self.engine.save_file(i, m, &form::expand(&f.fields[0]))?;
                Ok(format!("Saved to {}.", path.display()))
            }
            Kind::Ai => {
                let index = self.engine.add_ai(&f.fields[0], &f.fields[1])?;
                if !f.fields[2].trim().is_empty() {
                    self.engine
                        .replace_ai_key_at(index, f.fields[2].to_string())?;
                }
                self.selected = index;
                Ok("AI contact saved. It is not a person; text goes to the provider without end-to-end encryption.".into())
            }
            Kind::AiEdit => {
                let index = f.ai_index.ok_or("no such AI contact")?;
                Ok(
                    match self.engine.edit_ai(index, &f.fields[0], &f.fields[1])? {
                        true => "Saved. Another provider: its key is removed and memory cleared; add a key if it needs one.",
                        false => "AI endpoint and model saved.",
                    }
                    .into(),
                )
            }
            Kind::AiKey => {
                let index = f.ai_index.ok_or("no such AI contact")?;
                self.engine
                    .replace_ai_key_at(index, f.fields[0].to_string())?;
                Ok("API key replaced.".into())
            }
            Kind::Setup | Kind::Restore | Kind::Wipe | Kind::SendFile => Ok(String::new()),
        }
    }
}

/// Scrolls the open pager, or else the chat: `by` rows up (positive) or down.
fn scroll(m: &mut Main, by: isize, hits: &Hits) {
    match &mut m.popup {
        Some(
            Popup::Pager { scroll, .. }
            | Popup::Links { scroll, .. }
            | Popup::Poll { scroll, .. }
            | Popup::ModLog(scroll),
        ) => {
            *scroll = scroll.saturating_add_signed(-by).min(hits.pager_max);
        }
        None => m.scroll = m.scroll.saturating_add_signed(by).min(hits.max_scroll),
        Some(_) => {}
    }
}

fn pager(doc: Doc) -> Popup {
    Popup::Pager {
        doc,
        filter: Input::default(),
        scroll: 0,
    }
}

/// A menu: Up/Down move, Enter or a hotkey picks, any other key closes.
/// `Err` keeps it open with the new highlighted row.
/// The sound, at most once per `SOUND_GAP`, and the system notification
/// when the terminal is not in front: for a message or a reminder.
fn chime(last_sound: &mut Option<Instant>, settings: &Settings, focused: Option<bool>) {
    if settings.sound && !last_sound.is_some_and(|t| t.elapsed() < SOUND_GAP) {
        *last_sound = Some(Instant::now());
        notify::sound(settings.sound_file.as_deref());
    }
    if settings.notify && focused != Some(true) {
        notify::system();
    }
}

/// PLAN Q4: the rows of the remind-me window, 1-5.
pub fn remind_rows() -> Vec<(char, String)> {
    ('1'..)
        .zip(engine::LATER)
        .map(|(k, s)| (k, format!("remind me in {}", engine::span(s))))
        .collect()
}

fn pick(items: &[(char, String)], at: usize, k: KeyEvent) -> Result<Option<char>, usize> {
    let n = items.len().max(1);
    match k.code {
        KeyCode::Up => Err((at + n - 1) % n),
        KeyCode::Down => Err((at + 1) % n),
        KeyCode::Enter => Ok(items.get(at).map(|i| i.0)),
        KeyCode::Char(c) => Ok(items.iter().any(|i| i.0 == c).then_some(c)),
        _ => Ok(None),
    }
}

fn link_addresses(text: &str) -> Vec<String> {
    use crate::markdown::{Block, Span};
    crate::markdown::parse(text)
        .into_iter()
        .flatten()
        .flat_map(|block| match block {
            Block::Line { spans }
            | Block::Quote { spans }
            | Block::Bullet { spans }
            | Block::Numbered { spans, .. } => spans,
            Block::Code { .. } => Vec::new(),
        })
        .filter_map(|span| match span {
            Span::Link { address, .. } => Some(address),
            _ => None,
        })
        .collect()
}

/// OSC 52: the terminal puts the text on the system clipboard.
fn copy_to_clipboard(text: &str) {
    use base64::Engine;
    use std::io::Write;
    let b64 = base64::engine::general_purpose::STANDARD.encode(text);
    let mut out = std::io::stdout();
    let _ = write!(out, "\x1b]52;c;{b64}\x07");
    let _ = out.flush();
}

/// ADR-082: what adding `key` would do to its file now.
fn ssh_plan(key: &crate::ssh::SshKey) -> Result<crate::ssh::Change, String> {
    let dir = crate::ssh::ssh_dir().ok_or("no home folder to find ~/.ssh in")?;
    crate::ssh::read(&dir, key.file()).map(|now| crate::ssh::change(&now, key))
}

fn ssh_popup(from: String, keys: Vec<crate::ssh::SshKey>, at: usize) -> Popup {
    let plan = keys.get(at).map_or_else(|| Err("no key".into()), ssh_plan);
    Popup::SshKey {
        from,
        keys,
        at,
        plan,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ctrl+L on the first-run screen sets up a device to link: no nickname
    /// asked, and the link code comes once the relay is reached (ADR-028).
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn ctrl_l_at_first_run_sets_up_a_device_to_link() {
        use crossterm::event::{KeyEvent, KeyModifiers};
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("termchat-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_default();
        // A folder others can read would put a warning in front of the code.
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        let mut app = App::new(dir.join("state"));
        let Screen::Setup(f) = &mut app.screen else {
            panic!("not the first-run screen");
        };
        f.fields[0] = "ws://127.0.0.1:9/".into();
        f.fields[1] = "".into();
        f.fields[2] = "n".into();
        f.fields[3] = "".into();
        f.fields[4] = "correct horse battery staple violin".into();
        f.fields[5] = "correct horse battery staple violin".into();
        app.on_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL));
        let Screen::Main(m) = &app.screen else {
            let Screen::Setup(f) = &app.screen else {
                panic!()
            };
            panic!("still on setup: {}", f.error);
        };
        assert_eq!(m.engine.data.nickname, NEW_DEVICE_NICKNAME);
        assert!(m.linking, "waits for the relay");
        assert!(m.popup.is_none(), "nothing in the way of the code");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Each chat keeps what was typed in it, across switching and a restart.
    #[tokio::test(flavor = "multi_thread")]
    async fn drafts_stay_with_their_chat() {
        let dir = std::env::temp_dir().join(format!("termchat-drafts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_default();
        let password = "correct horse battery staple violin";
        let setup = termchat_engine::Setup {
            relay_url: "ws://127.0.0.1:9/",
            onion_url: None,
            tor: false,
            nickname: "alice",
            password,
        };
        let Ok(engine) = Engine::setup(&dir.join("state"), &setup) else {
            panic!("setup");
        };
        let mut main = Main::new(engine, &dir);
        assert!(main.engine.create_group("one").is_ok());
        assert!(main.engine.create_group("two").is_ok());
        let first = main.engine.data.people();
        main.select(first);
        main.input.insert("half a thought");
        main.select(first + 1);
        assert!(main.input.is_empty(), "the other chat has its own field");
        main.input.insert("for two");
        main.select(first);
        assert_eq!(&*main.input, "half a thought");
        main.persist();
        drop(main);
        let Ok(Unlocked::Open(engine)) = Engine::unlock(&dir.join("state"), password.as_bytes())
        else {
            panic!("unlock");
        };
        assert_eq!(engine.data.groups[0].draft, "half a thought");
        assert_eq!(engine.data.groups[1].draft, "for two");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// In an open group, Ctrl+L and Ctrl+G are documents, not "not in a
    /// group" (ADR-027 amendment; a bug caught before 0.15.0 went out).
    #[tokio::test(flavor = "multi_thread")]
    async fn ctrl_l_in_a_group_opens_the_file_form() {
        use crossterm::event::{KeyEvent, KeyModifiers};
        let dir = std::env::temp_dir().join(format!("termchat-app-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_default();
        let setup = termchat_engine::Setup {
            relay_url: "ws://127.0.0.1:9/",
            onion_url: None,
            tor: false,
            nickname: "alice",
            password: "correct horse battery staple violin",
        };
        let Ok(engine) = Engine::setup(&dir.join("state"), &setup) else {
            panic!("setup");
        };
        let mut main = Main::new(engine, &dir);
        assert!(main.engine.create_group("docs").is_ok());
        main.selected = main.engine.data.people();
        let mut settings = Settings::default();
        let ctrl_l = KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL);
        assert_eq!(main.group_index(), Some(0), "the group is open");
        // Whatever setup showed (the backup reminder) is dismissed first.
        main.popup = None;
        main.on_key(ctrl_l, true, &mut settings);
        assert!(
            matches!(&main.popup, Some(Popup::Form(f)) if f.kind == Kind::SendFile),
            "{}",
            main.status
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// "Delete for both" in an open group deletes the group message, not a
    /// contact's (it used to call the contact path and fail).
    #[tokio::test(flavor = "multi_thread")]
    async fn delete_for_both_works_in_a_group() {
        use crossterm::event::{KeyEvent, KeyModifiers};
        let dir = std::env::temp_dir().join(format!("termchat-unsend-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_default();
        let setup = termchat_engine::Setup {
            relay_url: "ws://127.0.0.1:9/",
            onion_url: None,
            tor: false,
            nickname: "alice",
            password: "correct horse battery staple violin",
        };
        let Ok(engine) = Engine::setup(&dir.join("state"), &setup) else {
            panic!("setup");
        };
        let mut main = Main::new(engine, &dir);
        assert!(main.engine.create_group("docs").is_ok());
        main.selected = main.engine.data.people();
        assert!(main.engine.send_group(0, "oops").is_ok());
        let before = main.engine.data.groups[0].messages.len();
        let key = data::MsgKey::of(&main.engine.data.groups[0].messages[before - 1]);
        main.popup = Some(Popup::Unsend(key));
        let y = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE);
        main.on_key(y, true, &mut Settings::default());
        assert_eq!(main.status, "");
        assert_eq!(main.engine.data.groups[0].messages.len(), before - 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn esc_closes_a_thread_but_keeps_the_draft() {
        let dir = std::env::temp_dir().join(format!("termchat-thread-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_default();
        let setup = termchat_engine::Setup {
            relay_url: "ws://127.0.0.1:9/",
            onion_url: None,
            tor: false,
            nickname: "alice",
            password: "correct horse battery staple violin",
        };
        let Ok(engine) = Engine::setup(&dir.join("state"), &setup) else {
            panic!("setup");
        };
        let mut main = Main::new(engine, &dir);
        assert!(main.engine.create_group("team").is_ok());
        main.selected = main.engine.data.people();
        assert!(main.engine.send_group(0, "root").is_ok());
        assert!(main.engine.reply_group(0, 0, "answer").is_ok());
        main.absorb();
        assert_eq!(main.pickable(), [0], "the answer waits in the thread");
        main.popup = None;
        main.picked = Some(0);
        main.on_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            false,
            &mut Settings::default(),
        );
        assert!(
            main.thread.is_some(),
            "an answer in a group opens the thread"
        );
        assert_eq!(main.pickable(), [0, 1]);
        let answer = main.engine.data.groups[0].messages[1].id;
        main.compose = Compose::Edit(answer.unwrap_or_default());
        main.input.insert("fixed");
        main.on_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            false,
            &mut Settings::default(),
        );
        assert!(
            matches!(main.compose, Compose::Thread(_)),
            "an edit in a thread leaves it taking answers"
        );
        assert!(matches!(main.compose, Compose::Thread(_)));
        main.input.insert("half typed");
        main.popup = None;
        main.on_key(
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            false,
            &mut Settings::default(),
        );
        assert!(main.thread.is_none());
        assert!(matches!(main.compose, Compose::New));
        assert_eq!(
            &*main.input, "",
            "the thread's text stays out of the group's field"
        );
        main.picked = Some(0);
        main.on_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            false,
            &mut Settings::default(),
        );
        assert_eq!(&*main.input, "half typed", "and comes back with the thread");
        // Enter on a message of the open thread keeps what is typed there.
        main.picked = Some(1);
        main.on_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            false,
            &mut Settings::default(),
        );
        assert_eq!(&*main.input, "half typed");
        // Esc out of an edit in the thread never turns the group's text into that edit.
        main.input = Input::default();
        main.stash_draft();
        main.close_thread();
        main.input.insert("for the group");
        main.picked = Some(0);
        main.on_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            false,
            &mut Settings::default(),
        );
        main.compose = Compose::Edit(answer.unwrap_or_default());
        main.input = Input::from("fixed again");
        main.popup = None;
        main.on_key(
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            false,
            &mut Settings::default(),
        );
        assert!(matches!(main.compose, Compose::New));
        assert_eq!(&*main.input, "for the group");
        main.on_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            false,
            &mut Settings::default(),
        );
        assert_eq!(main.engine.data.groups[0].messages[1].text, "fixed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ADR-074: a channel shows only its own rows, keeps its own draft, and
    /// a group with one channel offers no channel list.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_channel_filters_the_feed_and_keeps_its_draft() {
        let dir = std::env::temp_dir().join(format!("termchat-channels-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_default();
        let setup = termchat_engine::Setup {
            relay_url: "ws://127.0.0.1:9/",
            onion_url: None,
            tor: false,
            nickname: "alice",
            password: "correct horse battery staple violin",
        };
        let Ok(engine) = Engine::setup(&dir.join("state"), &setup) else {
            panic!("setup");
        };
        let mut main = Main::new(engine, &dir);
        assert!(main.engine.create_group("team").is_ok());
        main.select(main.engine.data.people());
        let draw = |main: &Main| {
            use ratatui::{Terminal, backend::TestBackend};
            let mut terminal = Terminal::new(TestBackend::new(30, 16)).unwrap();
            let mut hits = Hits::default();
            terminal
                .draw(|f| {
                    crate::ui::sidebar(
                        f,
                        crate::theme::by_name("catppuccin"),
                        &mut hits,
                        main,
                        f.area(),
                    )
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            let lines: Vec<String> = (0..16)
                .map(|y| (0..30).map(|x| buffer[(x, y)].symbol()).collect())
                .collect();
            (hits, lines.join("\n"))
        };
        assert!(!draw(&main).1.contains("#general"));
        assert!(!main.engine.channels_offered(0));
        let Ok(dev) = main.engine.create_group_channel(0, "dev") else {
            panic!("create");
        };
        assert!(main.engine.channels_offered(0));
        main.engine.data.groups[0].add_channel_unread(dev);
        let (hits, text) = draw(&main);
        assert!(text.contains("#general"));
        assert!(
            text.lines()
                .any(|line| line.contains("#dev") && line.contains('1'))
        );
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert!(main.tree_key(key(KeyCode::Down), &hits));
        assert_eq!(main.engine.data.groups[0].channel_unread(&dev), 1);
        assert!(main.tree_key(key(KeyCode::Enter), &draw(&main).0));
        assert_eq!(main.feed, engine::GroupFeed::Channel(dev));
        assert_eq!(main.engine.data.groups[0].channel_unread(&dev), 0);
        assert!(main.tree_key(key(KeyCode::Left), &draw(&main).0));
        let (hits, text) = draw(&main);
        assert!(!text.contains("#dev") && !text.contains("#general"));
        main.list_row(&hits, hits.focus, true);
        let (hits, _) = draw(&main);
        main.list_row(&hits, hits.focus + 1, true);
        assert_eq!(main.feed, engine::GroupFeed::default());
        for (text, channel) in [("hello", [0; 16]), ("build broke", dev)] {
            let mut msg = data::Msg::default();
            msg.text = text.into();
            msg.id = Some(text.len() as u64);
            msg.channel = channel;
            main.engine.data.groups[0].messages.push(msg);
        }
        let shown = |main: &Main| -> Vec<String> {
            let msgs = &main.engine.data.groups[0].messages;
            (0..msgs.len())
                .filter(|&n| main.in_feed(n))
                .map(|n| msgs[n].text.clone())
                .collect()
        };
        assert_eq!(shown(&main), ["hello"]);
        main.input = Input::from("half a thought");
        main.switch_feed(engine::GroupFeed::Channel(dev));
        assert_eq!(shown(&main), ["build broke"]);
        assert!(main.input.is_empty());
        main.switch_feed(engine::GroupFeed::default());
        assert_eq!(&*main.input, "half a thought");
        assert!(main.engine.remove_group_channel(0, dev).is_ok());
        let (hits, text) = draw(&main);
        assert_eq!(text.matches("Earlier channels").count(), 1);
        main.list_row(&hits, hits.focus + 1, true);
        assert_eq!(main.feed, engine::GroupFeed::Former);
        assert_eq!(shown(&main), ["build broke"]);
        main.input = Input::from("text");
        main.send();
        assert_eq!(main.status, FORMER_READ_ONLY);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ADR-071: a hit in a group thread opens that thread at the answer; a
    /// message deleted since the snapshot is not substituted by another row.
    #[tokio::test(flavor = "multi_thread")]
    async fn search_hit_opens_its_thread_and_rejects_a_gone_message() {
        let dir = std::env::temp_dir().join(format!("termchat-search-hit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_default();
        let setup = termchat_engine::Setup {
            relay_url: "ws://127.0.0.1:9/",
            onion_url: None,
            tor: false,
            nickname: "alice",
            password: "correct horse battery staple violin",
        };
        let Ok(engine) = Engine::setup(&dir.join("state"), &setup) else {
            panic!("setup");
        };
        let mut main = Main::new(engine, &dir);
        assert!(main.engine.create_group("team").is_ok());
        assert!(main.engine.send_group(0, "root").is_ok());
        assert!(main.engine.reply_group(0, 0, "needle answer").is_ok());
        let hit = main.engine.search_all("needle", SEARCH_ALL_LIMIT).remove(0);
        assert!(matches!(hit.chat, HitChat::Group(_)));
        assert!(
            main.menu()
                .iter()
                .any(|(c, label)| *c == 'f' && label == "search all chats")
        );
        main.popup = Some(Popup::SearchAll(SearchAllState::default()));
        let mut settings = Settings::default();
        for c in "needle".chars() {
            main.on_key(
                KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE),
                false,
                &mut settings,
            );
        }
        let Some(Popup::SearchAll(state)) = &main.popup else {
            panic!("search closed while typing");
        };
        assert_eq!(&*state.input, "needle");
        assert_eq!(state.hits.len(), 1);
        main.on_key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            false,
            &mut settings,
        );
        assert!(main.popup.is_none());
        assert_eq!(main.selected, main.engine.data.people());
        assert_eq!(main.picked, Some(1));
        assert!(main.thread.is_some(), "the answer's thread is open");
        assert!(matches!(main.compose, Compose::Thread(_)));
        main.engine.data.groups[0].messages[1].deleted = true;
        assert!(!main.open_search_hit(&hit));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ADR-071: Notes matches hidden by the active filter are found too. One
    /// opens with the filter reset, otherwise there is no row to highlight.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_filtered_out_note_hit_opens_with_all_notes_shown() {
        let dir = std::env::temp_dir().join(format!("termchat-search-note-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_default();
        let setup = termchat_engine::Setup {
            relay_url: "ws://127.0.0.1:9/",
            onion_url: None,
            tor: false,
            nickname: "alice",
            password: "correct horse battery staple violin",
        };
        let Ok(engine) = Engine::setup(&dir.join("state"), &setup) else {
            panic!("setup");
        };
        let mut main = Main::new(engine, &dir);
        let Some(notes) = main.engine.notes() else {
            panic!("no notes chat");
        };
        assert!(main.engine.send(notes, "plain needle").is_ok());
        let hit = main.engine.search_all("needle", SEARCH_ALL_LIMIT).remove(0);
        let row = main.engine.data.contacts[notes]
            .messages
            .iter()
            .position(|m| m.text == "plain needle")
            .unwrap_or_default();
        main.note_filter = NoteFilter::Links;
        assert!(main.open_search_hit(&hit));
        assert_eq!(main.note_filter, NoteFilter::All);
        assert_eq!(main.selected, notes);
        assert_eq!(main.picked, Some(row));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Rule 18: no AI menu item or settings tab until the setting is on or an
    /// AI contact exists.
    #[tokio::test(flavor = "multi_thread")]
    async fn ai_leaves_no_trace_until_turned_on_or_used() {
        let dir = std::env::temp_dir().join(format!("termchat-ai-trace-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_default();
        let setup = termchat_engine::Setup {
            relay_url: "ws://127.0.0.1:9/",
            onion_url: None,
            tor: false,
            nickname: "alice",
            password: "correct horse battery staple violin",
        };
        let Ok(engine) = Engine::setup(&dir.join("state"), &setup) else {
            panic!("setup");
        };
        let mut main = Main::new(engine, &dir);
        let ai_items = |main: &Main| {
            main.menu()
                .iter()
                .filter(|(c, _)| matches!(c, 'q' | 'd'))
                .count()
        };
        let off = Settings::default();
        assert_eq!(ai_items(&main), 0, "off: no AI item");
        assert!(!main.settings_tabs(&off).contains(&AI_TAB));

        let on = Settings {
            ai_contacts: true,
            ..Settings::default()
        };
        assert!(
            main.settings_tabs(&on).contains(&AI_TAB),
            "the switch shows the tab at once"
        );
        main.engine.ai_setting = true;
        assert_eq!(ai_items(&main), 2);

        // An existing AI contact keeps everything visible with the setting off.
        main.engine.ai_setting = false;
        main.engine
            .add_ai("http://127.0.0.1:9/v1", "m")
            .expect("add");
        assert_eq!(ai_items(&main), 2);
        assert!(main.settings_tabs(&off).contains(&AI_TAB));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ADR-068: nothing without the setting; the form saves, cycles and clears.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_status_form_needs_the_setting_and_writes_the_status() {
        use crossterm::event::{KeyEvent, KeyModifiers};
        let dir = std::env::temp_dir().join(format!("termchat-status-tui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_default();
        let setup = termchat_engine::Setup {
            relay_url: "ws://127.0.0.1:9/",
            onion_url: None,
            tor: false,
            nickname: "alice",
            password: "correct horse battery staple violin",
        };
        let Ok(engine) = Engine::setup(&dir.join("state"), &setup) else {
            panic!("setup");
        };
        let mut main = Main::new(engine, &dir);
        let key = |code, m| KeyEvent::new(code, m);
        let plain = |code| key(code, KeyModifiers::NONE);
        let ctrl = |c| key(KeyCode::Char(c), KeyModifiers::CONTROL);
        let press = |main: &mut Main, k: KeyEvent| {
            let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
            main.on_key(k, ctrl, &mut Settings::default());
        };

        main.popup = None; // the first-run invite is not what is tested
        assert!(!main.menu().iter().any(|(c, _)| *c == 'h'), "off: no item");
        main.engine.set_status_enabled(true);
        assert!(main.menu().iter().any(|(c, _)| *c == 'h'));
        press(&mut main, ctrl('p'));
        press(&mut main, plain(KeyCode::Char('h')));
        let Some(Popup::SetStatus { .. }) = main.popup else {
            panic!("no form");
        };
        for c in "away".chars() {
            press(&mut main, plain(KeyCode::Char(c)));
        }
        press(&mut main, ctrl('d'));
        press(&mut main, plain(KeyCode::Tab));
        // Between the clock before and after: a second may pass in between.
        let before = termchat_engine::engine::now();
        press(&mut main, plain(KeyCode::Enter));
        let after = termchat_engine::engine::now();
        let w = main.engine.my_status().expect("saved");
        assert!(w.dnd && w.text.as_deref() == Some("away"));
        assert!(
            w.until
                .is_some_and(|u| (before + 3600..=after + 3600).contains(&u))
        );
        assert!(main.popup.is_none(), "saved closes");

        // Reopened: the current values, Ctrl+X clears.
        press(&mut main, ctrl('p'));
        press(&mut main, plain(KeyCode::Char('h')));
        press(&mut main, ctrl('x'));
        assert!(main.engine.my_status().is_none());
        assert!(main.popup.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn timer_step_names_the_next_press() {
        assert_eq!(timer_step(None), "off → 5m");
        assert_eq!(timer_step(Some(3600)), "1h → 1d");
        assert_eq!(timer_step(Some(604_800)), "7d → off");
    }

    #[test]
    fn link_selection_uses_only_rendered_markdown_links() {
        let text = "`[code](code)` ![image](image) https://bare.example\n> [one](https://one)\n- [two](https://two)";
        assert_eq!(link_addresses(text), ["https://one", "https://two"]);
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn former_channels_take_no_later_send() {
        let dir =
            std::env::temp_dir().join(format!("termchat-former-channels-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_default();
        let setup = termchat_engine::Setup {
            relay_url: "ws://127.0.0.1:9/",
            onion_url: None,
            tor: false,
            nickname: "alice",
            password: "correct horse battery staple violin",
        };
        let Ok(engine) = Engine::setup(&dir.join("state"), &setup) else {
            panic!("setup");
        };
        let mut main = Main::new(engine, &dir);
        assert!(main.engine.create_group("team").is_ok());
        main.select(main.engine.data.people());
        assert!(!main.engine.channels_offered(0));
        let Ok(dev) = main.engine.create_group_channel(0, "dev") else {
            panic!("create");
        };
        assert!(main.engine.channels_offered(0));
        for (text, channel) in [("hello", [0; 16]), ("build broke", dev)] {
            let mut msg = data::Msg::default();
            msg.text = text.into();
            msg.id = Some(text.len() as u64);
            msg.channel = channel;
            main.engine.data.groups[0].messages.push(msg);
        }
        let shown = |main: &Main| -> Vec<String> {
            let msgs = &main.engine.data.groups[0].messages;
            (0..msgs.len())
                .filter(|&n| main.in_feed(n))
                .map(|n| msgs[n].text.clone())
                .collect()
        };
        assert_eq!(shown(&main), ["hello"]);
        main.input = Input::from("half a thought");
        main.switch_feed(engine::GroupFeed::Channel(dev));
        assert_eq!(shown(&main), ["build broke"]);
        assert!(main.input.is_empty());
        main.switch_feed(engine::GroupFeed::default());
        assert_eq!(&*main.input, "half a thought");
        assert!(main.engine.remove_group_channel(0, dev).is_ok());
        main.switch_feed(engine::GroupFeed::Former);
        assert_eq!(shown(&main), ["build broke"]);
        main.input = Input::from("text");
        main.send();
        assert_eq!(main.status, FORMER_READ_ONLY);

        main.input = Input::from("archive");
        main.on_popup_key(
            Popup::Later(0),
            KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
            &mut Settings::default(),
        );
        assert!(
            main.engine.data.groups[0].later.is_empty(),
            "former should be read-only"
        );
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn the_pick_follows_its_message_when_rows_move() {
        let dir = std::env::temp_dir().join(format!("termchat-audit-pick-{}", std::process::id()));
        let setup = termchat_engine::Setup {
            relay_url: "ws://127.0.0.1:9/",
            onion_url: None,
            tor: false,
            nickname: "alice",
            password: "correct horse battery staple violin",
        };
        let engine = Engine::setup(&dir.join("state"), &setup).unwrap();
        let mut main = Main::new(engine, &dir);
        let g = main.engine.create_group("team").unwrap();
        main.select(main.engine.data.people() + g);
        for text in ["expires", "chosen", "different"] {
            main.engine.send_group(g, text).unwrap();
        }
        let chosen = main.engine.data.groups[g]
            .messages
            .iter()
            .position(|m| m.text == "chosen")
            .unwrap();
        let mut settings = Settings::default();
        main.on_key(
            KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT),
            false,
            &mut settings,
        );
        main.on_key(
            KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
            false,
            &mut settings,
        );
        assert_eq!(main.picked, Some(chosen));
        main.engine.data.groups[g].messages[chosen - 1].expires_at = Some(engine::now() - 1);
        main.engine.tick();
        main.absorb();
        main.on_key(
            KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE),
            false,
            &mut settings,
        );
        assert_ne!(&*main.input, "different", "editing another message");
    }

    fn vim_key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn vim_hits() -> Hits {
        Hits {
            history: ratatui::layout::Rect::new(0, 0, 80, 11),
            max_scroll: 40,
            ..Hits::default()
        }
    }

    pub(super) fn vim_main(name: &str) -> (std::path::PathBuf, Box<Main>) {
        let dir = std::env::temp_dir().join(format!("termchat-vim-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_default();
        let state = dir.join("state");
        let setup = termchat_engine::Setup {
            relay_url: "ws://127.0.0.1:9/",
            onion_url: None,
            tor: false,
            nickname: "alice",
            password: "correct horse battery staple violin",
        };
        let engine = Engine::setup(&state, &setup).unwrap();
        let mut main = Main::new(engine, &state);
        main.popup = None;
        (dir, main)
    }

    /// ADR-077: Enter on their secret opens it once in a window; the row
    /// keeps only "Secret opened", and a second Enter opens nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_picked_secret_opens_once() {
        let (dir, mut main) = vim_main("once");
        let mut settings = Settings::default();
        let mut msg = Msg {
            text: data::ONCE_WAITING.into(),
            at: now(),
            id: Some(5),
            status: crate::data::Status::Received,
            file: None,
            poll: None,
            event: None,
            once: Some(data::Once::Held("door 4711".into())),
            ..Default::default()
        };
        msg.unfetched = false;
        main.engine.data.contacts.push(Contact {
            key: [7; 32],
            petname: Some("bob".into()),
            messages: vec![msg],
            ..Contact::default()
        });
        let i = main.engine.data.contacts.len() - 1;
        main.select(i);
        main.picked = Some(0);
        main.on_key(vim_key(KeyCode::Enter), false, &mut settings);
        assert!(matches!(&main.popup, Some(Popup::ShowOnce(t)) if t.as_str() == "door 4711"));
        assert_eq!(
            main.engine.data.contacts[i].messages[0].text,
            data::ONCE_OPENED
        );
        main.popup = None;
        main.picked = Some(0);
        main.on_key(vim_key(KeyCode::Enter), false, &mut settings);
        assert!(main.popup.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn announcement_form_and_read_only_composer() {
        let (dir, mut main) = vim_main("announcement");
        let mut settings = Settings::default();
        main.engine.create_group("team").unwrap();
        main.select(main.engine.data.people());
        main.popup = Some(Popup::Channels(0));
        for key in [
            KeyCode::Char('n'),
            KeyCode::Char('x'),
            KeyCode::Tab,
            KeyCode::Enter,
        ] {
            main.on_key(vim_key(key), false, &mut settings);
        }
        let info = main.engine.group_channel_infos(0).unwrap().remove(1);
        assert!(info.admins_only);
        main.popup = None;
        main.switch_feed(engine::GroupFeed::Channel(info.id));
        let group = &mut main.engine.data.groups[0];
        group.channels_heard = group.channels.clone();
        assert!(!main.composer_blocked());
        let group = &mut main.engine.data.groups[0];
        group.admins.clear();
        group.roster.as_mut().unwrap().admin = [9; 32];
        assert!(main.composer_blocked());
        main.on_key(vim_key(KeyCode::Char('a')), false, &mut settings);
        assert!(main.input.is_empty());
        assert!(!main.menu().iter().any(|(_, item)| item == "new poll"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pasted_code_keeps_tabs_and_loses_unsafe_characters() {
        assert_eq!(
            pasted("if x {\r\n\treturn;\u{202e}\r}"),
            "if x {\n\treturn;\n}"
        );
    }

    #[tokio::test]
    async fn rules_form_sets_slow_mode_on_general() {
        let (dir, mut main) = vim_main("rules");
        let mut settings = Settings::default();
        main.engine.create_group("team").unwrap();
        main.select(main.engine.data.people());
        main.popup = Some(Popup::Channels(0));
        for key in [
            KeyCode::Char('r'),
            KeyCode::Right,
            KeyCode::Right,
            KeyCode::Enter,
        ] {
            main.on_key(vim_key(key), false, &mut settings);
        }
        let group = &main.engine.data.groups[0];
        let rules = group.shown_rules(&termchat_core::proto::GENERAL_CHANNEL);
        assert_eq!(rules.map(|r| r.slow), Some(30));
        assert!(matches!(main.popup, Some(Popup::Channels(0))));
        // No speakers on a channel where everyone posts.
        assert!(
            main.speaker_choices(termchat_core::proto::GENERAL_CHANNEL)
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// With the setting off, the new keys still type exactly as before.
    #[tokio::test(flavor = "multi_thread")]
    async fn vim_keys_off_type_as_before() {
        let (dir, mut main) = vim_main("off");
        let mut settings = Settings::default();
        for c in "jkgGhl:/".chars() {
            main.on_key(vim_key(KeyCode::Char(c)), false, &mut settings);
        }
        assert_eq!(&*main.input, "jkgGhl:/");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Insert mode keeps plain typing; Esc leaves it. The interface row
    /// switches the setting on.
    #[tokio::test(flavor = "multi_thread")]
    async fn vim_insert_types_and_esc_returns_to_normal() {
        let (dir, mut main) = vim_main("insert");
        let mut settings = Settings::default();
        assert!(
            main.settings_rows(&settings, 2)
                .iter()
                .any(|(name, _)| name == "Vim keys")
        );
        main.settings_act(2, 2, &mut settings).unwrap();
        assert!(settings.vim_keys);
        assert_eq!(main.vim.mode, VimMode::Normal);

        assert!(main.on_vim_key(
            vim_key(KeyCode::Char('i')),
            false,
            &Hits::default(),
            settings.show_formatting,
        ));
        assert_eq!(main.vim.mode, VimMode::Insert);
        let text = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789:?/";
        for c in text.chars() {
            main.on_key(vim_key(KeyCode::Char(c)), false, &mut settings);
        }
        assert_eq!(&*main.input, text);
        main.on_key(vim_key(KeyCode::Esc), false, &mut settings);
        assert_eq!(main.vim.mode, VimMode::Normal);
        assert!(main.on_vim_key(
            vim_key(KeyCode::Char('a')),
            false,
            &Hits::default(),
            settings.show_formatting,
        ));
        assert_eq!(main.vim.mode, VimMode::Insert);
        main.on_key(vim_key(KeyCode::Esc), false, &mut settings);
        assert_eq!(main.vim.mode, VimMode::Normal);

        // Normal keeps editing keys on the existing draft, but not letters.
        main.input = Input::from("hello world");
        main.on_key(vim_key(KeyCode::Home), false, &mut settings);
        assert_eq!(main.input.cursor_chars(), 0);
        main.on_key(vim_key(KeyCode::Delete), false, &mut settings);
        assert_eq!(&*main.input, "ello world");
        main.on_key(vim_key(KeyCode::End), false, &mut settings);
        main.on_key(vim_key(KeyCode::Backspace), false, &mut settings);
        assert_eq!(&*main.input, "ello worl");
        main.on_key(
            KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL),
            true,
            &mut settings,
        );
        assert_eq!(&*main.input, "ello ");
        main.on_key(
            KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL),
            true,
            &mut settings,
        );
        assert_eq!(&*main.input, "ello ", "Ctrl+U is scrolling in Normal");
        main.on_key(vim_key(KeyCode::Char('x')), false, &mut settings);
        assert_eq!(&*main.input, "ello ");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The list/history targets, half-page keys, gg/G and picked-message
    /// movement follow the vim table.
    #[tokio::test(flavor = "multi_thread")]
    async fn vim_navigation_covers_list_history_and_pick() {
        let (dir, mut main) = vim_main("navigation");
        let first = main.engine.create_group("team").unwrap();
        let second = main.engine.create_group("ops").unwrap();
        let people = main.engine.data.people();
        let mut hits = vim_hits();
        hits.groups = main
            .engine
            .data
            .groups
            .iter()
            .map(|g| crate::ui::GroupRow {
                id: g.id,
                tree: false,
                feed: None,
            })
            .collect();
        main.select(people + first);
        hits.focus = people + first;
        let ctrl_d = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
        let ctrl_u = KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL);

        assert!(main.on_vim_key(vim_key(KeyCode::Char('h')), false, &hits, true));
        assert_eq!(main.vim.target, VimTarget::List);
        assert!(main.on_vim_key(vim_key(KeyCode::Char('j')), false, &hits, true));
        assert_eq!(main.selected, people + second);
        hits.focus = people + second;
        assert!(main.on_vim_key(vim_key(KeyCode::Char('k')), false, &hits, true));
        assert_eq!(main.selected, people + first);
        hits.focus = people + first;
        assert!(main.on_vim_key(vim_key(KeyCode::Enter), false, &hits, true));
        assert_eq!(main.vim.mode, VimMode::Insert, "Enter opens a chat row");
        main.vim.mode = VimMode::Normal;
        assert!(!main.on_vim_key(ctrl_d, true, &hits, true));
        assert!(!main.on_vim_key(ctrl_u, true, &hits, true));
        assert!(main.on_vim_key(vim_key(KeyCode::Char('G')), false, &hits, true));
        assert_eq!(main.selected, people + second);
        hits.focus = people + second;
        assert!(main.on_vim_key(vim_key(KeyCode::Char('g')), false, &hits, true));
        assert_eq!(main.selected, people + second, "one g is harmless");
        assert!(main.on_vim_key(vim_key(KeyCode::Char('g')), false, &hits, true));
        assert_eq!(main.selected, main.from_row(0));

        assert!(main.on_vim_key(vim_key(KeyCode::Char('l')), false, &hits, true));
        assert_eq!(main.vim.target, VimTarget::History);
        assert!(main.on_vim_key(vim_key(KeyCode::Char('k')), false, &hits, true));
        assert_eq!(main.scroll, 1);
        assert!(main.on_vim_key(vim_key(KeyCode::Char('j')), false, &hits, true));
        assert_eq!(main.scroll, 0);
        main.scroll = 10;
        assert!(main.on_vim_key(ctrl_d, true, &hits, true));
        assert_eq!(main.scroll, 5);
        assert!(main.on_vim_key(ctrl_u, true, &hits, true));
        assert_eq!(main.scroll, 10);
        main.scroll = 3;
        assert!(main.on_vim_key(vim_key(KeyCode::Char('g')), false, &hits, true));
        assert_eq!(main.scroll, 3, "one g is harmless");
        assert!(main.on_vim_key(vim_key(KeyCode::Char('g')), false, &hits, true));
        assert_eq!(main.scroll, hits.max_scroll);
        assert!(main.on_vim_key(vim_key(KeyCode::Char('G')), false, &hits, true));
        assert_eq!(main.scroll, 0);
        assert!(main.on_vim_key(vim_key(KeyCode::Enter), false, &hits, true));
        assert_eq!(main.vim.mode, VimMode::Insert, "Enter in history types");
        main.vim.mode = VimMode::Normal;

        let notes = main.engine.notes().unwrap();
        main.select(notes);
        assert!(main.on_vim_key(vim_key(KeyCode::Char('/')), false, &hits, true));
        assert!(matches!(main.popup.take(), Some(Popup::Search(_))));
        main.select(people + first);
        assert!(main.on_vim_key(vim_key(KeyCode::Char('/')), false, &hits, true));
        assert!(matches!(main.popup.take(), Some(Popup::SearchAll(_))));
        assert!(main.on_vim_key(vim_key(KeyCode::Char('?')), false, &hits, true));
        assert!(matches!(
            main.popup.take(),
            Some(Popup::Pager { doc: Doc::Keys, .. })
        ));
        assert!(main.on_vim_key(vim_key(KeyCode::Char('P')), false, &hits, true));
        assert_eq!(main.status, "nothing is pinned");
        main.status.clear();

        let first_id = main.engine.data.groups[first].id;
        main.folded_groups.insert(first_id);
        let tree_focus = Hits {
            groups: vec![crate::ui::GroupRow {
                id: first_id,
                tree: true,
                feed: None,
            }],
            focus: people,
            ..vim_hits()
        };
        main.vim.target = VimTarget::List;
        assert!(main.on_vim_key(vim_key(KeyCode::Enter), false, &tree_focus, true));
        assert!(!main.folded_groups.contains(&first_id));
        assert_eq!(main.vim.mode, VimMode::Normal, "a group header stays put");

        main.select(people + first);
        main.engine.send_group(first, "one").unwrap();
        main.engine.send_group(first, "two").unwrap();
        let all = main.pickable();
        assert!(all.len() >= 2);
        let last = *all.last().unwrap();
        let before_last = all[all.len() - 2];
        let mut enabled = Settings {
            vim_keys: true,
            ..Settings::default()
        };
        let ctrl_n = KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL);
        assert!(!main.on_vim_key(ctrl_n, true, &hits, true));
        main.vim.mode = VimMode::Insert;
        main.on_key(ctrl_n, true, &mut enabled);
        assert_eq!(main.picked, Some(last), "Ctrl+N still picks in vim mode");
        assert_eq!(
            main.vim.mode,
            VimMode::Normal,
            "a pick takes the letter keys"
        );
        main.scroll = 10;
        assert!(main.on_vim_key(ctrl_d, true, &hits, true));
        assert_eq!(main.scroll, 5, "a pick is already in the history");
        assert!(main.on_vim_key(ctrl_u, true, &hits, true));
        assert_eq!(main.scroll, 10);
        assert!(main.on_vim_key(vim_key(KeyCode::Char('k')), false, &hits, true));
        assert_eq!(main.picked, Some(before_last));
        assert!(main.on_vim_key(vim_key(KeyCode::Char('j')), false, &hits, true));
        assert_eq!(main.picked, Some(last));
        assert!(main.on_vim_key(vim_key(KeyCode::Char('g')), false, &hits, true));
        assert!(main.on_vim_key(vim_key(KeyCode::Char('g')), false, &hits, true));
        assert_eq!(main.picked, Some(all[0]));
        assert!(main.on_vim_key(vim_key(KeyCode::Char('G')), false, &hits, true));
        assert_eq!(main.picked, Some(last));
        for code in [
            KeyCode::Char('r'),
            KeyCode::Char('e'),
            KeyCode::Char('d'),
            KeyCode::Char('f'),
            KeyCode::Char('c'),
            KeyCode::Char('l'),
            KeyCode::Char('b'),
            KeyCode::Char('m'),
            KeyCode::Char('x'),
            KeyCode::Char(' '),
            KeyCode::Char('P'),
            KeyCode::Char('p'),
            KeyCode::Char('u'),
            KeyCode::Char('s'),
            KeyCode::Char('v'),
            KeyCode::Char('1'),
        ] {
            assert!(
                !main.on_vim_key(vim_key(code), false, &hits, true),
                "{code:?} stays with the picked message"
            );
        }
        main.on_key(vim_key(KeyCode::Char(' ')), false, &mut enabled);
        assert_eq!(main.marked.len(), 1);
        assert!(main.on_vim_key(vim_key(KeyCode::Enter), false, &hits, true));
        assert_eq!(main.vim.mode, VimMode::Insert);
        assert_eq!(main.picked, None, "typing drops the pick");
        assert_eq!(main.marked.len(), 1);
        main.on_key(vim_key(KeyCode::Char('x')), false, &mut enabled);
        assert_eq!(&*main.input, "x");
        assert!(main.popup.is_none());
        assert!(matches!(main.compose, Compose::New));
        main.on_key(vim_key(KeyCode::Esc), false, &mut enabled);
        assert_eq!(main.vim.mode, VimMode::Normal);
        main.on_key(ctrl_n, true, &mut enabled);
        main.on_key(vim_key(KeyCode::Char('r')), false, &mut enabled);
        assert!(!matches!(main.compose, Compose::New));
        assert_eq!(main.vim.mode, VimMode::Insert, "an answer is typed next");
        main.on_key(vim_key(KeyCode::Esc), false, &mut enabled);
        main.on_key(vim_key(KeyCode::Esc), false, &mut enabled);
        main.on_key(ctrl_n, true, &mut enabled);
        main.on_key(vim_key(KeyCode::Char('x')), false, &mut enabled);
        assert!(
            matches!(main.popup, Some(Popup::DeleteHere)),
            "the same letter is the picked-message action again in Normal"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The real key path handles vim keys before the channel tree: Esc in
    /// Insert is mode change first, not tree cancellation.
    #[tokio::test(flavor = "multi_thread")]
    async fn vim_app_keys_run_before_the_channel_tree() {
        let (dir, main) = vim_main("app");
        let state = dir.join("state");
        let row = crate::ui::GroupRow {
            id: [7; 16],
            tree: true,
            feed: None,
        };
        let hits = Hits {
            groups: vec![row],
            ..Hits::default()
        };
        let mut app = App::new(state);
        app.settings.vim_keys = true;
        app.screen = Screen::Main(main);
        *app.hits.borrow_mut() = hits;
        let Screen::Main(m) = &mut app.screen else {
            panic!("not main")
        };
        m.tree_cursor = Some(row);

        app.on_key(vim_key(KeyCode::Char('i')));
        let Screen::Main(m) = &mut app.screen else {
            panic!("not main")
        };
        assert_eq!(m.vim.mode, VimMode::Insert);
        assert_eq!(m.tree_cursor, None);
        m.tree_cursor = Some(row);
        app.on_key(vim_key(KeyCode::Esc));
        let Screen::Main(m) = &mut app.screen else {
            panic!("not main")
        };
        assert_eq!(m.vim.mode, VimMode::Normal);
        assert_eq!(m.tree_cursor, Some(row), "Esc did not reach the tree");

        app.on_key(vim_key(KeyCode::Char('x')));
        let Screen::Main(m) = &mut app.screen else {
            panic!("not main")
        };
        assert!(m.input.is_empty(), "x does not type in Normal");
        app.on_key(vim_key(KeyCode::Char('i')));
        app.on_key(vim_key(KeyCode::Char('x')));
        let Screen::Main(m) = &app.screen else {
            panic!("not main")
        };
        assert_eq!(&*m.input, "x");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `:` opens the existing command line; a non-empty draft is untouched.
    #[tokio::test(flavor = "multi_thread")]
    async fn vim_colon_runs_the_same_commands() {
        let (dir, mut main) = vim_main("colon");
        let mut settings = Settings {
            vim_keys: true,
            ..Settings::default()
        };
        let g = main.engine.create_group("team").unwrap();
        main.select(main.engine.data.people() + g);
        let hits = Hits::default();

        main.input = Input::from("draft");
        assert!(main.on_vim_key(vim_key(KeyCode::Char(':')), false, &hits, true));
        assert_eq!(&*main.input, "draft");
        assert_eq!(main.vim.mode, VimMode::Normal);
        assert_eq!(main.status, "input not empty");
        assert!(main.on_vim_key(vim_key(KeyCode::Char('h')), false, &hits, true));
        assert!(main.status.is_empty(), "the next key clears the status");

        main.input = Input::default();
        assert!(main.on_vim_key(vim_key(KeyCode::Char(':')), false, &hits, true));
        assert_eq!(&*main.input, "/");
        assert_eq!(main.vim.mode, VimMode::Insert);
        for c in "mute 1d".chars() {
            main.on_key(vim_key(KeyCode::Char(c)), false, &mut settings);
        }
        main.on_key(vim_key(KeyCode::Enter), false, &mut settings);
        assert!(main.input.is_empty(), "{}", main.status);
        assert!(engine::muted(main.engine.data.groups[g].muted_until));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
