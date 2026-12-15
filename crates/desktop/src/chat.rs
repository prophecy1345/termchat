//! The unlocked window: contact list, chat, status bar (ADR-018). The look
//! follows the Android app (ADR-011, section 5).

use crate::synth::Raised;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Align2, Color32, Layout, RichText, Stroke};
use termchat_core::proto::{GENERAL_CHANNEL, REACTIONS, Ref};
use termchat_engine::data::{self, Contact, Group, Msg, MsgKey, Status, reaction_buckets};
use termchat_engine::engine::{GroupFeed, Hit, HitChat, ThreadIndex, hit_row, search_rows};
use termchat_engine::engine::{IntroAnswer, NoteFilter, PendingIntro, note_shown};
use termchat_engine::engine::{
    LATER, OLDER_APP, REACTION_NAMES, TIMERS, age, clean_text, find_reminded, now, span,
};
use termchat_engine::icons::Icon;
use termchat_engine::notify::{self, SOUND_GAP};
use termchat_engine::settings::Settings;
use termchat_engine::{Engine, Happened, reactions, themes};

use crate::dialog::{Dialog, LINK_CONFIRMED, ai_notice};
use crate::{markdown, sprites};

type Key = [u8; 32];

/// What the right side shows: a chat or a group (ADR-027), by index.
#[derive(Clone, Copy)]
pub(crate) enum Open {
    Chat(usize),
    Group(usize),
}

const TOAST_FOR: Duration = Duration::from_secs(5);
const FORMER_READ_ONLY: &str = "former channels are read-only; pick a channel to write";
const MAX_TOASTS: usize = 4;

/// Shown from an incognito invite asked for until it opens (ADR-014).
/// How long a note stays on the status line.
const NOTE_FOR: Duration = Duration::from_secs(6);
/// How long a jump target keeps its accent stroke.
const JUMP_MARK_FOR: Duration = Duration::from_millis(1200);

pub(crate) const MAKING_IDENTITY: &str = "making a new identity; its invite opens in a moment";

/// H11: what the window looks like apart from its colours (`themes::LOOKS`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Look {
    /// Neon glow, grid floor, scanlines, gradient buttons.
    Synth,
    /// No effects: a flat background, soft corners.
    Plain,
    /// Grey chrome, square corners, raised buttons, its own colours.
    Classic,
}

/// The colours the window uses, from a shared theme (`engine::themes`).
pub struct Pal {
    pub look: Look,
    pub bg: Color32,
    pub surface: Color32,
    pub line: Color32,
    pub mine: Color32,
    pub theirs: Color32,
    pub accent: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub warn: Color32,
    pub danger: Color32,
    /// Synthwave neon: the theme's mauve, and a pink between it and red.
    pub mauve: Color32,
    pub pink: Color32,
    /// Each reaction's colour (ADR-025, `reactions::COLOURS`).
    pub reactions: [Color32; 7],
    /// All 17 colours of the theme, for members' names (`themes::name_slot`).
    pub slots: [Color32; 17],
}

impl Pal {
    /// Unknown names give the first theme.
    #[cfg(test)]
    pub fn named(name: &str) -> Self {
        Self::new(name, themes::LOOKS[0])
    }

    /// A theme in a look; "2000s" brings its own colours. Unknown looks give
    /// the first.
    pub fn new(theme: &str, look: &str) -> Self {
        let look = match look {
            "plain" => Look::Plain,
            "2000s" => Look::Classic,
            _ => Look::Synth,
        };
        let c = match look {
            Look::Classic => themes::CLASSIC,
            _ => {
                themes::THEMES
                    .iter()
                    .find(|(n, _)| *n == theme)
                    .unwrap_or(&themes::THEMES[0])
                    .1
            }
        };
        let rgb = |i: usize| {
            let [_, r, g, b] = c[i].to_be_bytes();
            Color32::from_rgb(r, g, b)
        };
        // Indices are `themes::SLOTS`.
        Self {
            look,
            accent: rgb(0),
            bg: rgb(1),
            surface: rgb(2),
            mine: rgb(3),
            theirs: rgb(4),
            line: rgb(5),
            dim: rgb(8),
            text: rgb(9),
            danger: rgb(14),
            mauve: rgb(11),
            // Classic: the navy to blue of title bars of the time.
            pink: match look {
                Look::Classic => Color32::from_rgb(0x3a, 0x6e, 0xa5),
                _ => crate::synth::mix(rgb(11), rgb(14), 0.5),
            },
            warn: rgb(16),
            reactions: reactions::COLOURS.map(rgb),
            slots: std::array::from_fn(rgb),
        }
    }

    /// Hack, the monospace font, also backs the proportional one: it has
    /// ● ○ ↓ and more that the proportional font lacks.
    pub fn fonts(ctx: &egui::Context) {
        let mut fonts = egui::FontDefinitions::default();
        let mono = fonts
            .families
            .get(&egui::FontFamily::Monospace)
            .and_then(|f| f.first())
            .cloned();
        if let Some(hack) = mono {
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .push(hack);
        }
        markdown::add_bold_font(&mut fonts);
        ctx.set_fonts(fonts);
    }

    /// A corner radius made for the synth look, in this look.
    pub fn round(&self, synth: u8) -> u8 {
        match self.look {
            Look::Synth => synth,
            Look::Plain => synth.max(4) * 2,
            Look::Classic => 0,
        }
    }

    /// A light background: the theme is a light one.
    pub fn light(&self) -> bool {
        let [r, g, b, _] = self.bg.to_array();
        u32::from(r) + u32::from(g) + u32::from(b) > 3 * 128
    }

    pub fn apply(&self, ctx: &egui::Context) {
        let light = self.light();
        let mut v = match light {
            true => egui::Visuals::light(),
            false => egui::Visuals::dark(),
        };
        // egui's own widget greys suit only its own dark look: on a light
        // theme buttons, fields and lists came out dark grey with dark text.
        if light {
            let mix = crate::synth::mix;
            let w = &mut v.widgets;
            // The theme's light surface, a frame in its line colour, a touch
            // of accent when hovered or pressed: text keeps the contrast it
            // has everywhere else in the theme.
            for (state, fill) in [
                (&mut w.inactive, self.surface),
                (&mut w.hovered, mix(self.surface, self.accent, 0.12)),
                (&mut w.active, mix(self.surface, self.accent, 0.22)),
                (&mut w.open, mix(self.surface, self.accent, 0.12)),
            ] {
                state.bg_fill = fill;
                state.weak_bg_fill = fill;
                state.bg_stroke = Stroke::new(1.0, self.line);
                state.fg_stroke.color = self.text;
            }
            w.hovered.bg_stroke = Stroke::new(1.0, self.accent);
        }
        v.panel_fill = self.bg;
        v.window_fill = self.surface;
        // Fields a shade off the window they sit in, or they vanish into it.
        v.extreme_bg_color = self.bg;
        v.override_text_color = Some(self.text);
        v.selection.bg_fill = self.mine;
        v.selection.stroke = Stroke::new(1.0, self.accent);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, self.line);
        match self.look {
            // Windows float in a violet glow, like the site's terminal.
            Look::Synth => {
                v.window_shadow = egui::Shadow {
                    offset: [0, 10],
                    blur: 48,
                    spread: 0,
                    color: self.mauve.gamma_multiply(0.18),
                };
                v.window_stroke = Stroke::new(1.0, self.mauve.gamma_multiply(0.35));
            }
            Look::Plain => {
                v.window_shadow = egui::Shadow {
                    offset: [0, 6],
                    blur: 24,
                    spread: 0,
                    color: Color32::from_black_alpha(60),
                };
                v.window_stroke = Stroke::new(1.0, self.line);
            }
            Look::Classic => {
                v.window_shadow = egui::Shadow {
                    offset: [2, 2],
                    blur: 0,
                    spread: 0,
                    color: Color32::from_black_alpha(90),
                };
                v.window_stroke = Stroke::new(1.0, Color32::BLACK);
                // Fields were white then, on grey chrome.
                v.extreme_bg_color = self.theirs;
                // Square, raised controls: a dark edge under every button.
                for w in [
                    &mut v.widgets.inactive,
                    &mut v.widgets.hovered,
                    &mut v.widgets.active,
                    &mut v.widgets.open,
                ] {
                    w.bg_stroke = Stroke::new(1.0, self.dim);
                }
            }
        }
        let r = egui::CornerRadius::same(self.round(2));
        v.window_corner_radius = egui::CornerRadius::same(self.round(6));
        v.menu_corner_radius = r;
        for w in [
            &mut v.widgets.noninteractive,
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
            &mut v.widgets.open,
        ] {
            w.corner_radius = r;
        }
        ctx.set_visuals(v);
        let classic = self.look == Look::Classic;
        ctx.data_mut(|d| d.insert_temp(egui::Id::unique(crate::synth::CLASSIC_KEY), classic));
        // egui's default bar floats over the content and grows on hover,
        // covering message times and picker cells: give it its own column.
        ctx.all_styles_mut(|s| s.spacing.scroll = egui::style::ScrollStyle::solid());
    }
}

struct Toast {
    key: Key,
    /// A group's card opens the group instead (ADR-027).
    group: Option<[u8; 16]>,
    text: String,
    until: Instant,
}

pub struct Chat {
    pub engine: Box<Engine>,
    pub(crate) open: Option<Key>,
    /// The open group, when no chat is open (ADR-027).
    pub(crate) group: Option<[u8; 16]>,
    /// ADR-074: the open group's channel, `#general` unless one was chosen.
    pub(crate) feed: GroupFeed,
    pub(crate) input: String,
    toasts: Vec<Toast>,
    last_sound: Option<Instant>,
    last_tick: Instant,
    /// One line: the last note from the engine.
    pub(crate) status: String,
    /// The status line as last seen, and since when.
    status_seen: (String, Instant),
    pub(crate) dialog: Option<Dialog>,
    /// ADR-046 amendment 1: which notes Notes shows.
    note_filter: NoteFilter,
    /// ADR-044: the received image open over the chat.
    pub(crate) viewer: Option<crate::viewer::Viewer>,
    /// What SEND does with the text (ADR-025).
    compose: Compose,
    /// The open thread's root, when its panel is open.
    thread: Option<MsgKey>,
    /// ADR-064: the pinned message to scroll to once, or (`true`) whose
    /// menu to open once, then forget.
    pin_jump: Option<(MsgKey, bool)>,
    /// The last jump target, marked briefly with the picked-message stroke.
    jump_highlight: Option<(MsgKey, Instant)>,
    /// The open chat's threads, rebuilt when its messages change.
    threads: Option<ThreadIndex>,
    threads_dirty: bool,
    /// The open chat's length when `threads` was built.
    threads_len: usize,
    /// Put the cursor in the field, at the end of its text, next frame.
    pub(crate) focus_input: bool,
    /// Set up only to be linked: show the link code once the relay is reached.
    pub(crate) linking: bool,
    /// Searching the open chat's history, on this device only: the query.
    search: Option<String>,
    /// ADR-061: the emoji picker floating over its button: the search
    /// text and the tab (0 built-in, then one per pack).
    emoji: Option<(String, usize)>,
    /// The picker was opened from the thread panel: its pick goes there.
    emoji_thread: bool,
    /// The thread panel's own field, kept for the thread it was typed in.
    thread_input: String,
    thread_input_of: Option<MsgKey>,
    /// Our message being edited from the thread panel, in its own field.
    thread_edit: Option<u64>,
    /// Put the cursor in the thread's field next frame.
    focus_thread: bool,
    /// Folded list sections: archived, contacts, groups.
    folded: [bool; 3],
    folded_groups: std::collections::HashSet<[u8; 16]>,
    focus_search: bool,
    /// The setting: a system notification while the window is not in front.
    pub(crate) notify: bool,
    /// The chosen sound file, copied from settings by the shell.
    pub(crate) sound_file: Option<PathBuf>,
    /// Messages picked to delete on this device, by id: rows move as older
    /// messages expire. `None`: not picking.
    picked: Option<Vec<Ref>>,
}

/// What SEND does with the typed text (ADR-025).
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Compose {
    #[default]
    New,
    /// An answer to this message; `theirs`: the contact's.
    Reply(Ref),
    /// New text for our message with this id.
    Edit(u64),
}

/// What a click in the history asks for, by message index.
enum Act {
    Save(usize),
    /// ADR-043: ask for an offered document, or turn it down.
    Download(usize),
    Decline(usize),
    /// ADR-046 amendment 1: star a note, or take the star away.
    Star(usize),
    /// ADR-044: open a received image.
    View(usize),
    Forward(usize),
    Reply(usize),
    OpenThread(usize),
    /// ADR-064: pin this message, or take the conversation's pin off.
    Pin(usize),
    Unpin,
    Edit(usize),
    Delete(usize),
    /// ADR-042, amendment 5: a moderator removes this group message.
    Moderate(usize),
    React(usize, u8),
    Vote(usize, u8),
    PollVoters(usize),
    ClosePoll(usize),
    Rsvp(usize, u8),
    EventRemind(usize, u64),
    ChangeEvent(usize),
    CancelEvent(usize),
    /// PLAN Q4: remind us of message `id` then (Unix seconds).
    Remind(u64, u64),
    SaveBlock(termchat_engine::markdown::SavedBlock),
    /// ADR-082: the SSH keys of message `n`.
    SshKey(usize),
    Copied(&'static str),
    /// ADR-061: install a received `.emoji.txt`, or ask its author for one.
    AddPack(usize),
    AskPack(usize),
    /// Pick or unpick a message to delete on this device; starts picking.
    Pick(usize),
    /// ADR-077: open their secret, once.
    OpenOnce(usize),
}

impl Chat {
    pub fn new(engine: Box<Engine>) -> Self {
        let mut chat = Self {
            engine,
            open: None,
            group: None,
            input: String::new(),
            toasts: Vec::new(),
            last_sound: None,
            last_tick: Instant::now(),
            status_seen: (String::new(), Instant::now()),
            status: String::new(),
            dialog: None,
            note_filter: NoteFilter::All,
            viewer: None,
            compose: Compose::New,
            thread: None,
            pin_jump: None,
            feed: GroupFeed::default(),
            jump_highlight: None,
            threads: None,
            threads_dirty: true,
            threads_len: 0,
            focus_input: false,
            linking: false,
            search: None,
            emoji: None,
            emoji_thread: false,
            thread_input: String::new(),
            thread_input_of: None,
            thread_edit: None,
            focus_thread: false,
            focus_search: false,
            folded: [false; 3],
            folded_groups: Default::default(),
            notify: false,
            sound_file: None,
            picked: None,
        };
        chat.engine.resort();
        chat
    }

    /// Takes in relay events and timers. `Some(note)`: everything was erased.
    pub fn step(&mut self, focused: bool, sound: bool, hidden: bool) -> Option<String> {
        self.engine.open = if hidden { None } else { self.open };
        match (!hidden).then(|| self.open_group()).flatten() {
            Some(g) => {
                if self.engine.open_group_feed(g, self.feed).is_err() {
                    // The open channel was removed (ADR-074, section 7).
                    self.switch_feed(GroupFeed::default());
                    self.status = "the channel is no longer available".into();
                }
            }
            None => self.engine.close_group_feed(),
        }
        let mut moved = false;
        while let Ok(ev) = self.engine.events.try_recv() {
            self.engine.on_relay(ev);
            moved = true;
        }
        if self.last_tick.elapsed() >= Duration::from_secs(1) {
            self.last_tick = Instant::now();
            self.engine.tick();
        }
        if moved {
            self.engine.resort();
        }
        if let Some(i) = self.engine.open.and_then(|k| self.engine.index(&k)) {
            self.engine.data.contacts[i].unread = 0;
        }
        self.toasts.retain(|t| t.until > Instant::now());
        // A note is news, not a state: it goes after a while, as on Android.
        if self.status != self.status_seen.0 {
            self.status_seen = (self.status.clone(), Instant::now());
        } else if self.status_seen.1.elapsed() >= NOTE_FOR && !self.status_waits() {
            self.status.clear();
        }
        if self.linking
            && self.dialog.is_none()
            && let Ok(code) = self.engine.link_code()
        {
            self.linking = false;
            self.status.clear();
            self.dialog = Some(Dialog::LinkCode(code));
        }
        self.absorb(focused, sound)
    }

    /// The open chat's or group's messages; none when nothing is open.
    fn open_msgs(&self) -> &[Msg] {
        if let Some(g) = self.open_group() {
            &self.engine.data.groups[g].messages
        } else if let Some(i) = self.open.and_then(|k| self.engine.index(&k)) {
            &self.engine.data.contacts[i].messages
        } else {
            &[]
        }
    }

    /// The thread of `key`, root first; empty when it is gone.
    fn thread_rows(&self, key: MsgKey) -> Vec<usize> {
        let msgs = self.open_msgs();
        match (key.row(msgs), &self.threads) {
            (Some(row), Some(index)) => index.rows(row, msgs),
            _ => Vec::new(),
        }
    }

    /// The root of row `n`'s thread, or `n` itself when it can start one.
    fn thread_root(&self, msgs: &[Msg], n: usize) -> Option<MsgKey> {
        let index = self.threads.as_ref()?;
        let root = *index.rows(n, msgs).first()?;
        msgs.get(root).map(MsgKey::of)
    }

    fn refresh_threads(&mut self, changed: bool) {
        let len = self.open_msgs().len();
        // Expiry drops rows without an event: a stale index would point at the wrong ones.
        if !changed && !self.threads_dirty && len == self.threads_len {
            return;
        }
        self.threads_dirty = false;
        self.threads_len = len;
        // W2: threads are a group's; a direct chat keeps plain answers.
        self.threads = self.open_group().and_then(|g| self.engine.group_threads(g));
        let Some(key) = self.thread else {
            return;
        };
        if self.thread_rows(key).is_empty() {
            self.thread = None;
        }
    }

    fn absorb(&mut self, focused: bool, sound: bool) -> Option<String> {
        let changed = !self.engine.happened.is_empty();
        // The link is done or gone: the "confirmed, waiting" line has said its piece.
        if self.status.starts_with(LINK_CONFIRMED) && self.engine.pending_link().is_none() {
            self.status.clear();
        }
        // ADR-028: a device waiting for the fingerprint check asks at once,
        // over its own link code, which has done its job.
        if matches!(self.dialog, None | Some(Dialog::LinkCode(_)))
            && let Some(i) = self.engine.pending_link()
        {
            self.dialog = Some(Dialog::Link(i));
        }
        for h in std::mem::take(&mut self.engine.happened) {
            match h {
                Happened::Alert { key, request } => self.alert(key, request, focused, sound),
                Happened::Note(n) => self.status = n,
                Happened::Notice(n) => self.dialog = Some(Dialog::Notice(n)),
                Happened::GroupAlert { group, in_view } => {
                    self.group_alert(group, in_view, focused, sound)
                }
                Happened::Reminder { key, .. } => self.reminder(Some(key), None, focused, sound),
                Happened::GroupReminder { group, .. } => {
                    self.reminder(None, Some(group), focused, sound)
                }
                Happened::Wiped(n) => return Some(n),
                Happened::WipeAnyway(why) => self.dialog = Some(Dialog::WipeAnyway(why)),
                Happened::Invite(text) => {
                    if self.status == MAKING_IDENTITY {
                        self.status.clear();
                    }
                    self.dialog = Some(Dialog::Invite {
                        text,
                        kind: crate::dialog::Share::Incognito,
                    })
                }
            }
        }
        self.refresh_threads(changed);
        None
    }

    /// A card and a sound, with the name but never the text (ADR-008).
    fn alert(&mut self, key: Key, request: bool, focused: bool, sound: bool) {
        if focused && self.open == Some(key) {
            return;
        }
        let Some(c) = self
            .engine
            .index(&key)
            .map(|i| &self.engine.data.contacts[i])
        else {
            return;
        };
        let what = match request {
            true => "contact request",
            false => "new message",
        };
        if self.toasts.len() >= MAX_TOASTS {
            self.toasts.remove(0);
        }
        self.toasts.push(Toast {
            key,
            group: None,
            text: format!("{what} · {}", self.engine.name(c)),
            until: Instant::now() + TOAST_FOR,
        });
        self.ring(focused, sound);
    }

    /// A card and a sound for a group, with its name, never the text.
    /// `in_view`: it landed in the open channel (ADR-074).
    fn group_alert(&mut self, id: [u8; 16], in_view: bool, focused: bool, sound: bool) {
        if focused && in_view && self.group == Some(id) {
            return;
        }
        let Some(g) = self.engine.data.groups.iter().find(|g| g.id == id) else {
            return;
        };
        if self.toasts.len() >= MAX_TOASTS {
            self.toasts.remove(0);
        }
        self.toasts.push(Toast {
            key: [0; 32],
            group: Some(id),
            text: format!("new message · # {}", termchat_engine::clean(g.name())),
            until: Instant::now() + TOAST_FOR,
        });
        self.ring(focused, sound);
    }

    /// PLAN Q4: a card and a sound for a reminder that came due, even in a
    /// muted or open chat; the text waits in the chat, over the input.
    fn reminder(&mut self, key: Option<Key>, group: Option<[u8; 16]>, focused: bool, sound: bool) {
        let d = &self.engine.data;
        let name = match (key, group) {
            (Some(k), _) => self
                .engine
                .index(&k)
                .map(|i| self.engine.name(&d.contacts[i])),
            (_, Some(id)) => d
                .groups
                .iter()
                .find(|g| g.id == id)
                .map(|g| format!("# {}", termchat_engine::clean(g.name()))),
            _ => None,
        };
        let Some(name) = name else { return };
        if self.toasts.len() >= MAX_TOASTS {
            self.toasts.remove(0);
        }
        self.toasts.push(Toast {
            key: key.unwrap_or([0; 32]),
            group,
            text: format!("reminder · {name}"),
            until: Instant::now() + TOAST_FOR,
        });
        self.ring(focused, sound);
    }

    /// The sound and, when the window is not in front, the system
    /// notification; at most once per `SOUND_GAP`.
    fn ring(&mut self, focused: bool, sound: bool) {
        let shout = self.notify && !focused;
        if self.last_sound.is_some_and(|t| t.elapsed() < SOUND_GAP) || !(sound || shout) {
            return;
        }
        self.last_sound = Some(Instant::now());
        if sound {
            notify::sound_custom(self.sound_file.as_deref());
        }
        if shout {
            crate::badge::alert();
        }
    }

    pub(crate) fn unread(&self) -> u64 {
        self.engine.unread()
    }

    pub(crate) fn select(&mut self, key: Key) {
        self.stash_draft();
        self.open = Some(key);
        self.group = None;
        self.switched();
    }

    pub(crate) fn select_group(&mut self, g: usize) {
        self.stash_draft();
        let id = self.engine.data.groups.get(g).map(|g| g.id);
        if id != self.group {
            self.feed = GroupFeed::default();
        }
        self.group = id;
        self.open = None;
        self.switched();
    }

    /// ADR-074: where new content for group `g` goes: the open channel, or
    /// `#general` when the group is not open. The former view takes none
    /// (audit 2026-12-12, finding 7).
    pub(crate) fn write_channel(&self, g: usize) -> Result<[u8; 16], String> {
        match self.open_group() == Some(g) {
            true => self.feed.channel().ok_or_else(|| FORMER_READ_ONLY.into()),
            false => Ok(GENERAL_CHANNEL),
        }
    }

    /// ADR-074: opens another feed of the open group; the typed text stays
    /// with its channel, a thread or an answer in progress ends.
    pub(crate) fn switch_feed(&mut self, feed: GroupFeed) {
        let Some(g) = self.open_group() else { return };
        self.stash_draft();
        self.feed = feed;
        self.switched();
        let _ = self.engine.open_group_feed(g, feed);
    }

    /// A line that stands for something still going on, ended by its own event.
    fn status_waits(&self) -> bool {
        self.status.starts_with(LINK_CONFIRMED) || self.status == MAKING_IDENTITY
    }

    fn switched(&mut self) {
        // A note belongs to the chat it was said in.
        if !self.status_waits() {
            self.status.clear();
        }
        self.compose = Compose::New;
        self.picked = None;
        self.search = None;
        self.jump_highlight = None;
        self.thread = None;
        self.threads = None;
        self.threads_dirty = true;
        self.input = self.draft_slot().map(|d| d.clone()).unwrap_or_default();
    }

    /// The unsent text of the open chat or group, where its draft is kept.
    fn draft_slot(&mut self) -> Option<&mut String> {
        if let Some(g) = self.open_group() {
            // ADR-074: one draft per channel; the former view takes none.
            let channel = self.feed.channel()?;
            return Some(self.engine.data.groups[g].channel_draft_slot(channel));
        }
        let i = self.open.and_then(|k| self.engine.index(&k))?;
        Some(&mut self.engine.data.contacts[i].draft)
    }

    pub(crate) fn composer_text(&self) -> String {
        self.input.clone()
    }

    pub(crate) fn clear_composer(&mut self) {
        self.input.clear();
        if let Some(draft) = self.draft_slot() {
            draft.clear();
        }
    }

    /// Text being typed becomes the open chat's draft; an edit of a sent
    /// message does not.
    fn stash_draft(&mut self) {
        let text = match self.compose {
            Compose::Edit(_) => String::new(),
            _ => self.input.clone(),
        };
        if let Some(draft) = self.draft_slot() {
            *draft = text;
        }
    }

    /// Saves the state with the draft being typed: on lock and on quit.
    pub(crate) fn persist(&mut self) {
        self.stash_draft();
        self.engine.persist();
    }

    pub(crate) fn open_group(&self) -> Option<usize> {
        let id = self.group?;
        self.engine.data.groups.iter().position(|g| g.id == id)
    }

    fn msgs(&self, at: Open) -> &[Msg] {
        match at {
            Open::Chat(i) => &self.engine.data.contacts[i].messages,
            Open::Group(g) => &self.engine.data.groups[g].messages,
        }
    }

    /// Draws the window. True: the user asked to lock.
    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Pal, s: &mut Settings) -> bool {
        let mut lock = false;
        // ADR-077: an opened secret goes when the window loses focus.
        if matches!(self.dialog, Some(Dialog::ShowOnce(_))) && !ui.input(|i| i.focused) {
            self.dialog = None;
        }
        // A file dropped on the window: the send dialog, for a look first.
        let dropped = ui.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()));
        if let Some(path) = dropped
            && self.dialog.is_none()
            && (self.open.is_some() || self.open_group().is_some())
        {
            self.dialog = Some(Dialog::SendFile {
                path: path.display().to_string(),
                error: String::new(),
            });
        }
        if let Some((_, at)) = self.jump_highlight {
            let age = at.elapsed();
            if age >= JUMP_MARK_FOR {
                self.jump_highlight = None;
            } else {
                ui.ctx().request_repaint_after(JUMP_MARK_FOR - age);
            }
        }
        let find = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F));
        if find && self.dialog.is_none() {
            if self.open.is_some() || self.open_group().is_some() {
                self.open_search();
            } else {
                self.dialog = Some(Dialog::search_all());
            }
        }
        // Cmd+K (Ctrl+K): jump to a chat by name. F1, or Cmd+/ where the
        // layout has / on that key: the keyboard shortcuts.
        if self.dialog.is_none() {
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::K)) {
                self.dialog = Some(Dialog::Jump {
                    query: String::new(),
                    focus: true,
                });
            } else if ui.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, egui::Key::F1)
                    || i.consume_key(egui::Modifiers::COMMAND, egui::Key::Slash)
            }) {
                self.dialog = Some(Dialog::Keys);
            }
        }
        egui::Panel::bottom("status")
            .frame(egui::Frame::new().fill(p.surface).inner_margin(6))
            .show(ui, |ui| self.status_bar(ui, p));
        egui::Panel::left("contacts")
            .resizable(false)
            .exact_size(260.0)
            .frame(egui::Frame::new().fill(p.bg).inner_margin(10))
            .show(ui, |ui| lock = self.sidebar(ui, p));
        if self.thread.is_some() {
            egui::Panel::right("thread")
                .exact_size(340.0)
                .frame(
                    egui::Frame::new()
                        .fill(p.bg)
                        .inner_margin(10)
                        .stroke(Stroke::new(1.0, p.line)),
                )
                .show(ui, |ui| self.thread_panel(ui, p, s.show_formatting));
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.bg).inner_margin(0))
            .show(ui, |ui| self.chat(ui, p, s.show_formatting));
        self.toasts(ui.ctx(), p);
        self.dialogs(ui.ctx(), p, s);
        self.viewer(ui.ctx(), p);
        lock
    }

    /// ADR-046 amendment 1: one row of filters over Notes. A filter clicked
    /// again goes back to All (amendment 3); tags sit in one drop-down.
    fn note_filters(&mut self, ui: &mut egui::Ui, p: &Pal) {
        let tags = self.engine.note_tags();
        // The last note with this tag is gone: nothing left to show under it.
        if let NoteFilter::Tag(t) = &self.note_filter
            && !tags.iter().any(|(x, _)| x == t)
        {
            self.note_filter = NoteFilter::All;
        }
        egui::Frame::new()
            .fill(p.bg)
            .inner_margin(egui::Margin::symmetric(12, 6))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (f, label) in [
                        (NoteFilter::All, "All"),
                        (NoteFilter::Favorites, "Favorites"),
                        (NoteFilter::Links, "Links"),
                    ] {
                        let on = self.note_filter == f;
                        if ui.selectable_label(on, label).clicked() {
                            self.note_filter = if on { NoteFilter::All } else { f };
                        }
                    }
                    if tags.is_empty() {
                        return;
                    }
                    let picked = match &self.note_filter {
                        NoteFilter::Tag(t) => Some(t.clone()),
                        _ => None,
                    };
                    let shown = picked.as_ref().map_or("By Tags".to_string(), |t| {
                        format!("#{}", termchat_engine::clean(t))
                    });
                    egui::ComboBox::from_id_salt("note_tags")
                        .selected_text(shown)
                        .show_ui(ui, |ui| {
                            for (tag, n) in tags {
                                let label = format!("#{} {n}", termchat_engine::clean(&tag));
                                let on = picked.as_ref() == Some(&tag);
                                if ui.selectable_label(on, label).clicked() {
                                    self.note_filter = if on {
                                        NoteFilter::All
                                    } else {
                                        NoteFilter::Tag(tag)
                                    };
                                }
                            }
                        });
                    if picked.is_some()
                        && sprites::button(ui, p, Icon::Close, "Show every note").clicked()
                    {
                        self.note_filter = NoteFilter::All;
                    }
                });
            });
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, p: &Pal) -> bool {
        ui.horizontal(|ui| {
            crate::logo::mark(ui, 26.0);
            ui.label(RichText::new("termchat.app").strong().size(16.0));
        });
        ui.add_space(8.0);
        // ADR-046 amendment 1: Notes has a row of its own, above the people.
        let notes = self.engine.notes();
        let (requests, contacts): (Vec<_>, Vec<_>) = (0..self.engine.data.people())
            .filter(|&i| Some(i) != notes)
            .partition(|&i| self.engine.is_request(&self.engine.data.contacts[i].key));
        let (archived, contacts): (Vec<_>, Vec<_>) = contacts
            .into_iter()
            .partition(|&i| self.engine.data.contacts[i].archived);
        let mut picked = None;
        let mut picked_group = None;
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .max_height(ui.available_height() - 36.0)
            .show(ui, |ui| {
                if let Some(i) = notes {
                    if let Some(k) = self.row(ui, p, i) {
                        picked = Some(k);
                    }
                    ui.add_space(10.0);
                }
                if !requests.is_empty() {
                    let n = requests.len();
                    ui.label(RichText::new(format!("Requests  {n}")).color(p.dim));
                    for &i in &requests {
                        if let Some(k) = self.row(ui, p, i) {
                            picked = Some(k);
                        }
                    }
                    ui.add_space(10.0);
                }
                // Archived over the contacts, each section folds (owner, 2026-11-22).
                for (fold, title, rows) in [(0, "Archived", &archived), (1, "Contacts", &contacts)]
                {
                    if rows.is_empty() && fold == 0 {
                        continue;
                    }
                    if heading(ui, p, title, rows.len(), self.folded[fold]) {
                        self.folded[fold] = !self.folded[fold];
                    }
                    if !self.folded[fold] {
                        for &i in rows {
                            if let Some(k) = self.row(ui, p, i) {
                                picked = Some(k);
                            }
                        }
                    }
                    ui.add_space(10.0);
                }
                if contacts.is_empty() && requests.is_empty() && archived.is_empty() {
                    ui.label(RichText::new("no contacts yet").color(p.dim));
                    ui.add_space(10.0);
                }
                // ADR-027: small private groups, after the contacts.
                let groups = self.engine.data.groups.len();
                ui.horizontal(|ui| {
                    if heading(ui, p, "Groups", groups, self.folded[2]) {
                        self.folded[2] = !self.folded[2];
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if sprites::button(ui, p, Icon::Plus, "A new private group").clicked() {
                            self.dialog = Some(Dialog::NewGroup {
                                name: String::new(),
                                error: String::new(),
                            });
                        }
                    });
                });
                let groups = if self.folded[2] { 0 } else { groups };
                for g in 0..groups {
                    let rows = self.engine.channel_rows(g);
                    let group = &self.engine.data.groups[g];
                    let folded = (rows.len() > 1).then(|| self.folded_groups.contains(&group.id));
                    if self.group_row(ui, p, g, folded) {
                        match folded {
                            None => picked_group = Some((g, GroupFeed::default())),
                            Some(true) => {
                                self.folded_groups.remove(&group.id);
                            }
                            Some(false) => {
                                self.folded_groups.insert(group.id);
                            }
                        }
                    }
                    if folded == Some(false) {
                        for (feed, c) in rows {
                            let open = self.group == Some(group.id) && self.feed == feed;
                            let muted = termchat_engine::engine::muted(group.muted_until)
                                || termchat_engine::engine::muted(c.mute_until);
                            let label = if c.former {
                                "Earlier channels".into()
                            } else {
                                format!("#{}", termchat_engine::clean(&c.name))
                            };
                            let count = if c.unread > 0 && !muted {
                                c.unread.to_string()
                            } else {
                                String::new()
                            };
                            let colour = if muted { p.dim } else { p.text };
                            let text = RichText::new(label).monospace().color(colour);
                            // right_text grows, so the name sits on the left like a nested file.
                            let button = egui::Button::new(text)
                                .right_text(RichText::new(count).monospace().color(colour))
                                .frame(open)
                                .fill(if open {
                                    p.surface
                                } else {
                                    Color32::TRANSPARENT
                                });
                            ui.horizontal(|ui| {
                                ui.add_space(16.0);
                                if ui
                                    .add_sized([ui.available_width(), 24.0], button)
                                    .raised()
                                    .clicked()
                                {
                                    picked_group = Some((g, feed));
                                }
                            });
                        }
                    }
                }
            });
        if let Some(k) = picked {
            self.select(k);
        }
        if let Some((g, feed)) = picked_group {
            self.select_group(g);
            if self.feed != feed {
                self.switch_feed(feed);
            }
        }
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            ui.horizontal(|ui| {
                let add = ui.button("Add").raised();
                egui::Popup::menu(&add).show(|ui| {
                    if ui.button("Contact from invite").raised().clicked() {
                        self.dialog = Some(Dialog::add());
                        ui.close();
                    }
                    if self.engine.ai_shown() && ui.button("AI contact").raised().clicked() {
                        self.dialog = Some(Dialog::new_ai());
                        ui.close();
                    }
                });
                if ui
                    .button("Invite")
                    .raised()
                    .on_hover_text("Your invite, to send to a friend")
                    .clicked()
                {
                    match self.engine.invite() {
                        Ok(text) => {
                            self.dialog = Some(Dialog::Invite {
                                text,
                                kind: crate::dialog::Share::Once,
                            })
                        }
                        Err(e) => self.status = e,
                    }
                }
                if ui.button("Settings").raised().clicked() {
                    self.dialog = Some(Dialog::Settings(0));
                }
                ui.button("Lock")
                    .raised()
                    .raised()
                    .on_hover_text("Ask for the password again")
                    .clicked()
            })
            .inner
        })
        .inner
    }

    /// One contact in the list; its key if clicked.
    fn row(&self, ui: &mut egui::Ui, p: &Pal, i: usize) -> Option<Key> {
        let c = &self.engine.data.contacts[i];
        let name = self.engine.name(c);
        let open = self.open == Some(c.key);
        let fill = match open {
            true => p.surface,
            false => Color32::TRANSPARENT,
        };
        let r = egui::Frame::new()
            .fill(fill)
            .corner_radius(p.round(4))
            .inner_margin(6)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    avatar(ui, p, &name, c.icon.as_deref(), 32.0);
                    ui.vertical(|ui| {
                        let colour = if c.blocked || c.left || c.archived {
                            p.dim
                        } else {
                            p.text
                        };
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if c.pinned {
                                sprites::icon(ui, Icon::Pin, 1.0, p.accent).on_hover_text("pinned");
                            }
                            ui.label(RichText::new(name).monospace().color(colour));
                            if termchat_engine::engine::muted(c.muted_until) {
                                sprites::icon(ui, Icon::Muted, 1.0, p.dim).on_hover_text("muted");
                            }
                            if self.engine.status_of(c).is_some_and(|w| w.dnd) {
                                sprites::icon(ui, Icon::Moon, 1.0, p.dim)
                                    .on_hover_text("do not disturb");
                            }
                        });
                        let (state, ok) = match self.engine.needs_invite(c) {
                            true => ("NEEDS A NEW INVITE".into(), false),
                            false => {
                                let (state, ok) = list_state(c, self.engine.is_request(&c.key));
                                match self.engine.status_of(c) {
                                    Some(w) => (
                                        format!(
                                            "{state} · {}",
                                            termchat_engine::engine::status_label(w).to_uppercase()
                                        ),
                                        ok,
                                    ),
                                    _ => (state.into(), ok),
                                }
                            }
                        };
                        ui.label(caps(&state, if ok { p.accent } else { p.warn }));
                    });
                    if c.unread > 0 {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let n = if c.unread > 99 {
                                "99+".into()
                            } else {
                                c.unread.to_string()
                            };
                            ui.label(RichText::new(n).strong().color(p.accent));
                        });
                    }
                });
            })
            .response
            .interact(egui::Sense::click());
        r.clicked().then_some(c.key)
    }

    /// One group in the list; true if clicked.
    fn group_row(&self, ui: &mut egui::Ui, p: &Pal, g: usize, folded: Option<bool>) -> bool {
        let group = &self.engine.data.groups[g];
        let name = termchat_engine::clean(group.name());
        let fill = match self.group == Some(group.id) && folded != Some(false) {
            true => p.surface,
            false => Color32::TRANSPARENT,
        };
        egui::Frame::new()
            .fill(fill)
            .corner_radius(p.round(4))
            .inner_margin(6)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    avatar(ui, p, &format!("# {name}"), group.icon.as_deref(), 32.0);
                    ui.vertical(|ui| {
                        let colour = if group.left { p.dim } else { p.text };
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if let Some(folded) = folded {
                                sprites::icon(
                                    ui,
                                    if folded { Icon::Folded } else { Icon::Unfolded },
                                    1.0,
                                    p.dim,
                                );
                            }
                            ui.add(
                                egui::Label::new(RichText::new(&name).monospace().color(colour))
                                    .selectable(false),
                            );
                            if termchat_engine::engine::muted(group.muted_until) {
                                sprites::icon(ui, Icon::Muted, 1.0, p.dim).on_hover_text("muted");
                            }
                        });
                        let (state, ok) = group_state(group);
                        ui.label(caps(&state, if ok { p.accent } else { p.dim }));
                    });
                    if group.unread > 0 {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let n = group.unread.min(99).to_string();
                            ui.label(RichText::new(n).strong().color(p.accent));
                        });
                    }
                });
            })
            .response
            .interact(egui::Sense::click())
            .clicked()
    }

    fn group_chat(&mut self, ui: &mut egui::Ui, p: &Pal, g: usize, show_formatting: bool) {
        self.group_header(ui, p, g);
        self.search_bar(ui, p);
        self.history(ui, p, Open::Group(g), show_formatting);
    }

    /// The input at the bottom, then the history of chat or group `at`.
    fn history(&mut self, ui: &mut egui::Ui, p: &Pal, at: Open, show_formatting: bool) {
        egui::Panel::bottom("input")
            .frame(egui::Frame::new().fill(p.bg).inner_margin(10))
            .show(ui, |ui| self.input_row(ui, p, at));
        egui::CentralPanel::default()
            .frame(egui::Frame::new().inner_margin(12))
            .show(ui, |ui| {
                let all = ui.max_rect().expand(12.0);
                crate::synth::backdrop(ui, p, all, false);
                self.pin_bar(ui, p, at);
                let jump = self.pin_jump;
                let (can_pin, pinned) = match at {
                    Open::Chat(i) => (self.engine.can_pin(i), self.engine.pin_view(i)),
                    Open::Group(g) => (self.engine.can_pin_group(g), self.engine.group_pin_view(g)),
                };
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        let data = &self.engine.data;
                        let (filter, group, rich) = match at {
                            Open::Chat(i) => {
                                let notes = data.contacts[i].notes;
                                (
                                    notes.then_some(&self.note_filter),
                                    None,
                                    self.engine.rich(i),
                                )
                            }
                            Open::Group(g) => (None, Some(&data.groups[g]), true),
                        };
                        let view = View {
                            filter,
                            msgs: self.msgs(at),
                            packs: match at {
                                Open::Group(g) => self.engine.group_packs(g),
                                Open::Chat(_) => &self.engine.data.drawable_packs,
                            },
                            group,
                            polls: match at {
                                Open::Group(g) => Some((&self.engine, g)),
                                Open::Chat(_) => None,
                            },
                            reactions: group.map(|g| g.reactions_by_message()).unwrap_or_default(),
                            me: self.engine.me(),
                            rich,
                            show_formatting,
                            query: self.search.as_deref(),
                            picked: self.picked.as_deref(),
                            threads: self.threads.as_ref(),
                            rows: None,
                            can_pin,
                            ssh: match at {
                                Open::Chat(i) => Some((&self.engine, i)),
                                Open::Group(_) => None,
                            },
                            feed: matches!(at, Open::Group(_)).then_some(self.feed),
                            pinned,
                            jump,
                            jump_highlight: self.jump_highlight.map(|(key, _)| key),
                        };
                        if let Some(act) = messages(ui, p, view) {
                            self.act(at, act);
                        }
                    });
                // A jump into a thread waits for its panel, drawn next frame.
                if self.thread.is_none() {
                    self.pin_jump = None;
                }
            });
    }

    /// ADR-064: the pinned message as a row over the history; a click jumps
    /// to it, opening its thread when it answers in one.
    fn pin_bar(&mut self, ui: &mut egui::Ui, p: &Pal, at: Open) {
        let key = match at {
            Open::Chat(i) => self.engine.pin_view(i),
            Open::Group(g) => self.engine.group_pin_view(g),
        };
        let Some(key) = key else { return };
        let Some(row) = key.row(self.msgs(at)) else {
            return;
        };
        let m = &self.msgs(at)[row];
        let text = m
            .file
            .as_ref()
            .map_or_else(|| m.text.clone(), |f| f.label());
        let first = text.lines().next().unwrap_or_default();
        let preview: String = first.chars().take(80).collect();
        let preview = match preview.len() < first.len() {
            true => format!("{preview}…"),
            false => preview,
        };
        let frame = egui::Frame::new()
            .fill(p.bg)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    sprites::icon(ui, Icon::Pin, 1.0, p.accent);
                    let packs = match at {
                        Open::Group(g) => self.engine.group_packs(g),
                        Open::Chat(_) => &self.engine.data.drawable_packs,
                    };
                    markdown::show(ui, p, &preview, false, packs);
                });
            });
        let click = ui.interact(
            frame.response.rect,
            ui.make_persistent_id("pin-bar"),
            egui::Sense::click(),
        );
        // A right click opens the message's own menu, as on the message.
        let menu = click.secondary_clicked();
        if click.clicked() || menu {
            if let Some(root) = self.thread_root(self.msgs(at), row) {
                self.thread = Some(root);
                self.focus_thread = true;
            }
            self.jump_to_message(key, menu);
        }
    }

    fn group_header(&mut self, ui: &mut egui::Ui, p: &Pal, g: usize) {
        let group = &self.engine.data.groups[g];
        let name = termchat_engine::clean(group.name());
        let admin = group.is_admin();
        let mut next = None;
        let mut search = false;
        let mut search_all = false;
        let mut mute_next = false;
        egui::Panel::top("chat-header")
            .frame(
                egui::Frame::new()
                    .fill(p.bg)
                    .inner_margin(12)
                    .stroke(Stroke::new(1.0, p.line)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    avatar(ui, p, &format!("# {name}"), group.icon.as_deref(), 40.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&name).strong().size(16.0));
                        let (mut state, ok) = group_state(group);
                        if admin {
                            let main = group.main_admin() == Some(self.engine.me());
                            state.push_str(if main {
                                " · YOU ARE MAIN ADMIN"
                            } else {
                                " · YOU ARE AN ADMIN"
                            });
                        }
                        ui.label(caps(&state, if ok { p.accent } else { p.dim }));
                        // ADR-038: say why its messages are not here yet.
                        if self.engine.group_connecting(g) {
                            ui.label(caps("CONNECTING…", p.warn));
                        }
                        // ADR-074: with one channel the header stays as it was.
                        if self.engine.channels_offered(g) {
                            let infos = self.engine.group_channel_infos(g).unwrap_or_default();
                            let here = match self.feed {
                                GroupFeed::Channel(id) => infos
                                    .iter()
                                    .find(|c| c.id == id)
                                    .map(|c| format!("#{}", termchat_engine::clean(&c.name))),
                                GroupFeed::Former => Some("Former channels".into()),
                            }
                            .unwrap_or_default();
                            let others: usize = infos
                                .iter()
                                .filter(|c| GroupFeed::Channel(c.id) != self.feed)
                                .map(|c| c.unread)
                                .sum();
                            let text = match others {
                                0 => here,
                                n => format!("{here}  ·  {n} unread elsewhere"),
                            };
                            if ui
                                .link(RichText::new(text).color(p.accent))
                                .on_hover_text("Channels")
                                .clicked()
                            {
                                next = Some(Dialog::channels());
                            }
                        }
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let more = sprites::button(ui, p, Icon::Menu, "Group menu");
                        let profile = self.engine.group_profile(g);
                        let pack_item =
                            self.engine.group_pack_menu(g) || self.engine.group_pack(g).is_some();
                        let channels =
                            self.engine.channels_offered(g) || self.engine.can_edit_channels(g);
                        egui::Popup::menu(&more).show(|ui| {
                            match group_menu(
                                ui,
                                p,
                                group,
                                self.feed
                                    .channel()
                                    .is_some_and(|id| self.engine.group_replies_only(g, id)),
                                &profile,
                                pack_item,
                                channels,
                            ) {
                                Some(Menu::Open(d)) => next = Some(d),
                                Some(Menu::Search) => search = true,
                                Some(Menu::SearchAll) => search_all = true,
                                Some(Menu::Mute) => mute_next = true,
                                _ => {}
                            }
                        });
                    });
                });
            });
        if let Some(d) = next {
            self.dialog = Some(d);
        }
        if search {
            self.open_search();
        }
        if search_all {
            self.dialog = Some(Dialog::search_all());
        }
        if mute_next {
            self.engine.cycle_group_mute(g);
        }
    }

    fn open_search(&mut self) {
        if self.search.is_none() {
            self.search = Some(String::new());
            self.focus_search = true;
        }
    }

    /// The search field over the history, while a search is open.
    fn search_bar(&mut self, ui: &mut egui::Ui, p: &Pal) {
        let Some(query) = self.search.as_mut() else {
            return;
        };
        let mut focus = std::mem::take(&mut self.focus_search);
        let mut close = false;
        egui::Panel::top("search")
            .frame(egui::Frame::new().fill(p.bg).inner_margin(8))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let field = ui.add(
                        egui::TextEdit::singleline(query)
                            .hint_text("Search this chat")
                            .desired_width(ui.available_width() - 40.0),
                    );
                    if std::mem::take(&mut focus) {
                        field.request_focus();
                    }
                    close = sprites::button(ui, p, Icon::Close, "Close the search").clicked()
                        || ui.input(|i| i.key_pressed(egui::Key::Escape));
                });
            });
        if close {
            self.search = None;
        }
    }

    fn chat(&mut self, ui: &mut egui::Ui, p: &Pal, show_formatting: bool) {
        if let Some(g) = self.open_group() {
            return self.group_chat(ui, p, g, show_formatting);
        }
        let Some(i) = self.open.and_then(|k| self.engine.index(&k)) else {
            ui.centered_and_justified(|ui| {
                crate::synth::backdrop(ui, p, ui.max_rect(), true);
                ui.label(RichText::new("Pick a contact on the left.").color(p.dim));
            });
            return;
        };
        let request = self.engine.is_request(&self.engine.data.contacts[i].key);
        self.header(ui, p, i, request);
        self.search_bar(ui, p);
        if self.engine.data.contacts[i].notes {
            self.note_filters(ui, p);
        }
        self.history(ui, p, Open::Chat(i), show_formatting);
    }

    fn thread_panel(&mut self, ui: &mut egui::Ui, p: &Pal, show_formatting: bool) {
        let Some(g) = self.open_group() else {
            self.thread = None;
            return;
        };
        let at = Open::Group(g);
        let Some(key) = self.thread else {
            return;
        };
        let rows = self.thread_rows(key);
        if rows.is_empty() {
            self.thread = None;
            return;
        }
        let mut close = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Thread").strong().size(15.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if sprites::button(ui, p, Icon::Close, "Close thread").clicked() {
                    close = true;
                }
            });
        });
        ui.separator();
        if self.thread_input_of != Some(key) {
            self.thread_input.clear();
            self.thread_input_of = Some(key);
            self.thread_edit = None;
        }
        // The composer at the very bottom, SEND on the right as in the chat.
        let mut send = false;
        egui::Panel::bottom("thread-composer")
            .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                top: 6,
                ..Default::default()
            }))
            .show(ui, |ui| {
                if let Some(end) = self.engine.group_own_muted_until(g) {
                    ui.label(
                        RichText::new(format!(
                            "Muted until {} UTC",
                            termchat_engine::engine::utc_minute(end)
                        ))
                        .color(p.warn),
                    );
                    return;
                }
                // Its own formatting and emoji: they act on this field only.
                let id = thread_field_id();
                if self.thread_edit.is_some() {
                    let esc = self.emoji.is_none()
                        && ui.memory(|m| m.has_focus(id))
                        && ui
                            .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
                    ui.horizontal(|ui| {
                        sprites::icon(ui, Icon::Edit, 1.0, p.accent);
                        let cancel = ui
                            .add(
                                egui::Label::new(
                                    RichText::new("Editing your message…").color(p.accent),
                                )
                                .truncate()
                                .sense(egui::Sense::click()),
                            )
                            .on_hover_text("Click or Esc to cancel");
                        if cancel.clicked() || esc {
                            self.thread_edit = None;
                            self.thread_input.clear();
                        }
                    });
                }
                if std::mem::take(&mut self.focus_thread) {
                    ui.memory_mut(|m| m.request_focus(id));
                }
                let (format, emoji) = markdown::toolbar(ui, p);
                let ctrl_j = ui.memory(|m| m.has_focus(id))
                    && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::J));
                if emoji.clicked() || ctrl_j {
                    self.toggle_emoji(true);
                }
                self.emoji_picker(ui.ctx(), p, emoji.rect, true);
                if let Some(icon) = format {
                    let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                    let cursor =
                        markdown::insert(&mut self.thread_input, state.cursor.char_range(), icon);
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::one(cursor)));
                    state.store(ui.ctx(), id);
                    ui.memory_mut(|m| m.request_focus(id));
                }
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    send = crate::synth::button(ui, p, "SEND", egui::vec2(64.0, 28.0)).clicked();
                    ui.add(
                        egui::TextEdit::multiline(&mut self.thread_input)
                            .id(id)
                            .desired_width(ui.available_width())
                            .desired_rows(2)
                            .hint_text("Reply in thread")
                            .font(egui::TextStyle::Monospace),
                    );
                });
            });
        // The group's own rendering: names, Markdown, the action menu.
        let act = egui::ScrollArea::vertical()
            .auto_shrink(false)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                let group = &self.engine.data.groups[g];
                let view = View {
                    filter: None,
                    msgs: self.msgs(at),
                    packs: self.engine.group_packs(g),
                    group: Some(group),
                    polls: Some((&self.engine, g)),
                    reactions: group.reactions_by_message(),
                    me: self.engine.me(),
                    rich: true,
                    show_formatting,
                    query: None,
                    picked: None,
                    threads: self.threads.as_ref(),
                    rows: Some(&rows),
                    can_pin: self.engine.can_pin_group(g),
                    ssh: None,
                    feed: None,
                    pinned: self.engine.group_pin_view(g),
                    jump: self.pin_jump,
                    jump_highlight: self.jump_highlight.map(|(key, _)| key),
                };
                messages(ui, p, view)
            })
            .inner;
        // ADR-064: the panel draws before the feed; a jump into it is used here.
        self.pin_jump = None;
        match act {
            // Edited in the thread's own field, never the group's.
            Some(Act::Edit(n)) => {
                if let Some((text, id)) = self
                    .msgs(at)
                    .get(n)
                    .filter(|m| m.mine)
                    .map(|m| (m.text.clone(), m.id))
                {
                    self.thread_input = text;
                    self.thread_edit = id;
                    self.focus_thread = true;
                }
            }
            Some(act) => self.act(at, act),
            None => {}
        }
        if close {
            self.thread = None;
            self.thread_edit = None;
            return;
        }
        if !send || self.thread_input.trim().is_empty() {
            return;
        }
        self.threads_dirty = true;
        let text = std::mem::take(&mut self.thread_input);
        let done = match self.thread_edit {
            Some(id) => match self.locate(at, Ref { id, theirs: false }) {
                Some(n) => self.engine.edit_group_message(g, n, &text),
                None => Err("the message is gone; Esc to stop editing".into()),
            },
            None => match key.row(self.msgs(at)) {
                Some(row) => self.engine.reply_group_in_thread(g, row, &text),
                None => Err("the thread is gone".into()),
            },
        };
        match done {
            Ok(()) => self.thread_edit = None,
            Err(e) => {
                self.thread_input = text;
                self.status = e;
            }
        }
    }

    /// Open the emoji picker for the chat's field or the thread's, or close it.
    fn toggle_emoji(&mut self, thread: bool) {
        self.emoji = match self.emoji {
            Some(_) if self.emoji_thread == thread => None,
            _ => Some((String::new(), 0)),
        };
        self.emoji_thread = thread;
    }

    fn act(&mut self, at: Open, act: Act) {
        self.threads_dirty = true;
        let msgs = self.msgs(at);
        let target = |n: usize| {
            let m: &Msg = &msgs[n];
            m.id.map(|id| Ref {
                id,
                theirs: !m.mine,
            })
        };
        let rich = match at {
            Open::Chat(i) => self.engine.rich(i),
            Open::Group(_) => true,
        };
        match act {
            Act::SaveBlock(block) => {
                if let Some(path) = rfd::FileDialog::new().set_file_name(block.name).save_file() {
                    self.status = match data::save_new_at(&path, block.text.as_bytes()) {
                        Ok(()) => format!("saved to {}", path.display()),
                        Err(e) => format!("cannot save: {e}"),
                    };
                }
            }
            Act::SshKey(n) => {
                if let Open::Chat(i) = at {
                    self.dialog = match self.engine.ssh_offer(i, n) {
                        termchat_engine::ssh::Offer::Keys(keys) => {
                            let c = &self.engine.data.contacts[i];
                            let from = if c.notes {
                                String::new()
                            } else {
                                self.engine.name(c)
                            };
                            Some(Dialog::ssh_key(from, keys, 0))
                        }
                        termchat_engine::ssh::Offer::Verify => Some(Dialog::Verify),
                        termchat_engine::ssh::Offer::None => None,
                    };
                }
            }
            Act::Copied(what) => self.status = what.into(),
            Act::OpenOnce(n) => match at {
                Open::Chat(i) => match self.engine.open_once(i, n) {
                    Ok(text) => self.dialog = Some(Dialog::ShowOnce(text)),
                    Err(e) => self.status = e,
                },
                Open::Group(_) => {}
            },
            Act::AddPack(n) => {
                let got = match at {
                    Open::Chat(i) => self.engine.file_bytes(i, n),
                    Open::Group(g) => self.engine.group_file_bytes(g, n),
                };
                self.status = match got.map(|(_, b)| self.engine.install_emoji_pack(&b)) {
                    Some(Ok((info, true))) => format!("emoji pack {} installed", info.name),
                    Some(Ok((info, false))) => {
                        format!("emoji pack {} is already installed", info.name)
                    }
                    Some(Err(e)) => e,
                    None => "the document is not whole here".into(),
                };
            }
            Act::AskPack(n) => {
                let text = msgs.get(n).map(|m| m.text.clone()).unwrap_or_default();
                if let Some(r) = self.engine.missing_emoji_pack(&text) {
                    let pack = r.pack.unwrap_or_default();
                    let sent = match at {
                        Open::Chat(i) => self.engine.ask_emoji_pack(i, &pack, &r.name),
                        Open::Group(g) => self.engine.ask_emoji_pack_group(g, n, &pack, &r.name),
                    };
                    self.status = sent
                        .err()
                        .unwrap_or_else(|| "asked for the emoji pack".into());
                }
            }
            Act::Save(n) => {
                if let Some(f) = msgs.get(n).and_then(|m| m.file.as_ref()) {
                    self.dialog = Some(Dialog::save_file(f.id));
                }
            }
            Act::View(n) => {
                let bytes = match at {
                    Open::Chat(i) => self.engine.image_bytes(i, n),
                    Open::Group(g) => self.engine.group_image_bytes(g, n),
                };
                let name = msgs.get(n).map(|m| m.text.clone()).unwrap_or_default();
                let id = msgs
                    .get(n)
                    .and_then(|m| m.file.as_ref())
                    .map_or(0, |f| f.id);
                match bytes {
                    Ok(bytes) => {
                        let name = termchat_engine::engine::clean_text(&name);
                        self.viewer = Some(crate::viewer::Viewer::open(id, name, bytes));
                    }
                    Err(e) => self.status = e,
                }
            }
            Act::Star(n) => {
                if let Err(e) = self.engine.toggle_star(n) {
                    self.status = e;
                }
            }
            Act::Download(n) => {
                if let Open::Chat(i) = at
                    && let Err(e) = self.engine.download_file(i, n)
                {
                    self.status = e;
                }
            }
            Act::Decline(n) => {
                if let Open::Chat(i) = at {
                    self.engine.discard_file(i, n);
                }
            }
            Act::Forward(n) => {
                self.dialog = msgs.get(n).map(|m| Dialog::Forward {
                    key: MsgKey::of(m),
                    confirm_ai: None,
                });
            }
            Act::Remind(id, when) => {
                let done = match at {
                    Open::Chat(i) => self.engine.remind(i, id, when),
                    Open::Group(g) => self.engine.remind_group(g, id, when),
                };
                if let Err(e) = done {
                    self.status = e;
                }
            }
            Act::Pick(n) => {
                if let Some(r) = target(n) {
                    let picked = self.picked.get_or_insert_with(Vec::new);
                    match picked.iter().position(|p| *p == r) {
                        Some(k) => drop(picked.remove(k)),
                        None => picked.push(r),
                    }
                    // The last one unpicked ends picking.
                    if picked.is_empty() {
                        self.picked = None;
                    }
                }
            }
            _ if !rich => self.status = OLDER_APP.into(),
            Act::OpenThread(n) => {
                let key = self.thread_root(msgs, n);
                match key {
                    Some(k) if self.thread != Some(k) => {
                        self.thread = Some(k);
                        self.focus_thread = true;
                    }
                    _ => self.thread = None,
                }
            }
            // W2: in a group an answer goes into the message's thread.
            Act::Reply(n) if self.thread_root(msgs, n).is_some() => {
                self.thread = self.thread_root(msgs, n);
                self.focus_thread = true;
            }
            Act::Reply(n) => {
                self.compose = target(n).map_or(Compose::New, Compose::Reply);
                self.focus_input = true;
            }
            Act::Edit(n) => {
                if let Some(Ref { id, .. }) = target(n) {
                    self.input = msgs[n].text.clone();
                    self.compose = Compose::Edit(id);
                    self.focus_input = true;
                }
            }
            Act::Delete(n) => {
                self.dialog = msgs.get(n).map(|m| Dialog::DeleteMessage(MsgKey::of(m)));
            }
            Act::Moderate(n) => {
                self.dialog = msgs.get(n).map(|m| Dialog::ModerateMessage(MsgKey::of(m)));
            }
            Act::React(n, r) => {
                let done = match at {
                    Open::Chat(i) => {
                        // The same one again takes it back.
                        let to = (msgs[n].my_reaction != Some(r)).then_some(r);
                        self.engine.react(i, n, to)
                    }
                    Open::Group(g) => {
                        let mine = my_group_reaction(
                            &self.engine.data.groups[g],
                            &msgs[n],
                            self.engine.me(),
                        );
                        let to = (mine != Some(r)).then_some(r);
                        self.engine.react_group(g, n, to)
                    }
                };
                if let Err(e) = done {
                    self.status = e;
                }
            }
            Act::Pin(n) => {
                let done = match at {
                    Open::Chat(i) => self.engine.pin_message(i, n),
                    Open::Group(g) => self.engine.pin_group_message(g, n),
                };
                if let Err(e) = done {
                    self.status = e;
                }
            }
            Act::Unpin => {
                let done = match at {
                    Open::Chat(i) => self.engine.unpin(i),
                    Open::Group(g) => self.engine.unpin_group(g),
                };
                if let Err(e) = done {
                    self.status = e;
                }
            }
            Act::Vote(row, choice) => {
                if let Open::Group(g) = at
                    && let Err(e) = self.engine.toggle_poll_option(g, row, choice)
                {
                    self.status = e;
                }
            }
            Act::PollVoters(row) => {
                if let Open::Group(g) = at
                    && let Some(msg) = msgs.get(row)
                    && let Some(id) = msg.id
                {
                    self.dialog = Some(Dialog::PollVoters {
                        group: self.engine.data.groups[g].id,
                        author: msg.author,
                        id,
                    });
                }
            }
            Act::ClosePoll(row) => {
                if let Open::Group(g) = at
                    && let Err(e) = self.engine.close_poll(g, row)
                {
                    self.status = e;
                }
            }
            Act::Rsvp(row, answer) => {
                if let Open::Group(g) = at
                    && let Err(e) = self.engine.answer_event(g, row, answer)
                {
                    self.status = e;
                }
            }
            Act::EventRemind(row, offset) => {
                if let Open::Group(g) = at
                    && let Err(e) = self.engine.remind_event(g, row, offset)
                {
                    self.status = e;
                }
            }
            Act::ChangeEvent(row) => {
                if let Open::Group(g) = at
                    && let Some(msg) = msgs.get(row)
                    && let Some(event) = self.engine.group_event(g, row)
                    && let Some(id) = msg.id
                {
                    self.dialog = Some(Dialog::NewEvent {
                        group: self.engine.data.groups[g].id,
                        title: String::new(),
                        start: termchat_engine::engine::event_time::show_event_time(
                            event.starts_at,
                        )
                        .trim_end_matches(" UTC")
                        .to_string(),
                        minutes: event
                            .duration
                            .map(|d| (d / 60).to_string())
                            .unwrap_or_default(),
                        place: String::new(),
                        target: Some((msg.author, id)),
                        error: String::new(),
                    });
                }
            }
            Act::CancelEvent(row) => {
                if let Open::Group(g) = at
                    && let Err(e) = self.engine.cancel_event(g, row)
                {
                    self.status = e;
                }
            }
        }
    }

    /// Where the message `r` points at is now. In a group the id alone names it.
    /// Deletes the picked messages of the open chat or group on this device.
    pub(crate) fn delete_picked(&mut self) -> Result<usize, String> {
        let at = match (
            self.open_group(),
            self.open.and_then(|k| self.engine.index(&k)),
        ) {
            (Some(g), _) => Open::Group(g),
            (None, Some(i)) => Open::Chat(i),
            (None, None) => return Ok(0),
        };
        let picked = self.picked.take().unwrap_or_default();
        let rows: Vec<usize> = picked.iter().filter_map(|r| self.locate(at, *r)).collect();
        match at {
            Open::Chat(i) => self.engine.delete_here(i, &rows),
            Open::Group(g) => self.engine.delete_group_here(g, &rows),
        }
    }

    /// PLAN Q4: what waits to go later here, each with Cancel; a reminder
    /// that came due, with Done.
    /// What waits in the open chat or group: one button, the list in its
    /// own window, so many reminders never crowd the input.
    fn later_strip(&mut self, ui: &mut egui::Ui, p: &Pal, at: Open) {
        let list = self.later_of(at).0;
        if list.is_empty() {
            return;
        }
        let due = list.iter().any(|l| l.rung);
        let label = RichText::new(format!("Reminders ({})", list.len()))
            .monospace()
            .color(if due { p.accent } else { p.dim });
        if ui.small_button(label).raised().clicked() {
            self.dialog = Some(Dialog::Reminders);
        }
    }

    /// The open chat's or group's waiting list and its messages.
    pub(crate) fn later_of(&self, at: Open) -> (&[data::Later], &[Msg]) {
        match at {
            Open::Chat(i) => {
                let c = &self.engine.data.contacts[i];
                (&c.later, &c.messages)
            }
            Open::Group(g) => {
                let g = &self.engine.data.groups[g];
                (&g.later, &g.messages)
            }
        }
    }

    /// The chat or group on screen, if any.
    pub(crate) fn open_at(&self) -> Option<Open> {
        match self.open_group() {
            Some(g) => Some(Open::Group(g)),
            None => self
                .open
                .and_then(|k| self.engine.index(&k))
                .map(Open::Chat),
        }
    }

    /// Cancels, or clears once rung, item `n` of the open list.
    pub(crate) fn drop_later(&mut self, at: Open, n: usize) {
        let done = match at {
            Open::Chat(i) => self.engine.cancel_later(i, n),
            Open::Group(g) => self.engine.cancel_group_later(g, n),
        };
        if let Err(e) = done {
            self.status = e;
        }
    }

    /// Scrolls to the message item `n` reminds of, into its thread if any.
    pub(crate) fn show_later(&mut self, at: Open, n: usize) {
        let (list, msgs) = self.later_of(at);
        let Some(m) = list.get(n).and_then(|l| find_reminded(msgs, l)) else {
            return;
        };
        let key = MsgKey::of(m);
        if let Some(row) = key.row(msgs)
            && let Some(root) = self.thread_root(msgs, row)
        {
            self.thread = Some(root);
            self.focus_thread = true;
        }
        self.jump_to_message(key, false);
    }

    /// Scrolls to `key` once and marks it briefly, as every message jump does.
    pub(crate) fn jump_to_message(&mut self, key: MsgKey, menu: bool) {
        // ADR-074: the target may live in another channel of the group.
        if let Some(g) = self.open_group() {
            let group = &self.engine.data.groups[g];
            let feed = key
                .row(&group.messages)
                .map(|n| group.feed_of(&group.messages[n]));
            if let Some(feed) = feed.filter(|f| *f != self.feed) {
                self.switch_feed(feed);
            }
        }
        self.pin_jump = Some((key, menu));
        self.jump_highlight = Some((key, Instant::now()));
    }

    /// ADR-071: opens the hit's conversation at exactly its message. False:
    /// the conversation or message is gone; nothing else is substituted.
    pub(crate) fn open_search_hit(&mut self, hit: &Hit) -> bool {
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
                if hit_row(msgs, &hit.key, hit.row).is_none() {
                    return false;
                }
                self.select(key);
                self.jump_to_message(hit.key, false);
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
                let threads = self.engine.group_threads(g);
                let root = threads
                    .as_ref()
                    .filter(|t| t.in_thread(row))
                    .and_then(|t| t.root(row))
                    .and_then(|root| msgs.get(root))
                    .map(MsgKey::of);
                let feed = self.engine.data.groups[g].feed_of(&msgs[row]);
                self.select_group(g);
                // Group, then channel, then thread: a channel switch closes
                // the thread (audit 2026-12-12, finding 12).
                if feed != self.feed {
                    self.switch_feed(feed);
                }
                if let Some(root) = root {
                    self.thread = Some(root);
                    self.focus_thread = true;
                }
                self.jump_to_message(hit.key, false);
                true
            }
        }
    }

    /// Instead of the input while picking: how many, Delete, Cancel.
    fn pick_bar(&mut self, ui: &mut egui::Ui, p: &Pal) {
        let n = self.picked.as_ref().map_or(0, Vec::len);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("{n} selected"))
                    .monospace()
                    .color(p.dim),
            );
            let delete = ui
                .add_enabled(n > 0, egui::Button::new("Delete here"))
                .raised()
                .raised();
            if delete.clicked() {
                self.dialog = Some(Dialog::DeletePicked);
            }
            if ui.button("Cancel").raised().clicked() {
                self.picked = None;
            }
        });
    }

    fn locate(&self, at: Open, r: Ref) -> Option<usize> {
        let group = matches!(at, Open::Group(_));
        self.msgs(at)
            .iter()
            .position(|m| m.id == Some(r.id) && (group || m.mine != r.theirs) && !m.deleted)
    }

    fn header(&mut self, ui: &mut egui::Ui, p: &Pal, i: usize, request: bool) {
        let c = &self.engine.data.contacts[i];
        let name = self.engine.name(c);
        let mut accept = false;
        let mut next = None;
        let mut join = None;
        // ADR-045: our answer to an introduction in this chat.
        let mut intro: Option<(u64, Option<IntroAnswer>, bool)> = None;
        egui::Panel::top("chat-header")
            .frame(
                egui::Frame::new()
                    .fill(p.bg)
                    .inner_margin(12)
                    .stroke(Stroke::new(1.0, p.line)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    avatar(ui, p, &name, c.icon.as_deref(), 40.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&name).strong().size(16.0));
                        let (state, ok) = match self.engine.needs_invite(c) {
                            true => (
                                "NEEDS A NEW INVITE: ASK THEM FOR ONE, OR SEND YOURS".into(),
                                false,
                            ),
                            false => {
                                let (state, ok) = chat_state(c);
                                match self.engine.status_of(c) {
                                    Some(w) if !c.ai => (
                                        format!(
                                            "{state} · {}",
                                            termchat_engine::engine::status_label(w).to_uppercase()
                                        ),
                                        ok,
                                    ),
                                    _ => (state.into(), ok),
                                }
                            }
                        };
                        if c.ai {
                            // ADR-059: one line, all three facts: an AI, no
                            // end-to-end encryption, where the text goes.
                            let base = self
                                .engine
                                .ai_settings_at(i)
                                .map(|s| s.base_url)
                                .unwrap_or_default();
                            let tip = ai_notice(&base).1;
                            let host = termchat_engine::Engine::validate_ai_endpoint(&base)
                                .map(|e| e.host)
                                .unwrap_or(base);
                            ui.label(caps(&format!("{state} · {host}"), p.warn))
                                .on_hover_text(tip);
                        } else {
                            ui.label(caps(&state, if ok { p.accent } else { p.warn }));
                        }
                        // ADR-038: say why its messages are not here yet.
                        if self.engine.chat_connecting(&c.key) {
                            ui.label(caps("CONNECTING…", p.warn));
                        }
                        if let Some(prof) = self.engine.profile_of(c) {
                            let as_ = termchat_engine::clean(&prof.nickname).to_uppercase();
                            ui.label(caps(&format!("INCOGNITO AS {as_}"), p.dim));
                        }
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let more = sprites::button(ui, p, Icon::Menu, "Chat menu");
                        egui::Popup::menu(&more).show(|ui| {
                            next = chat_menu(ui, p, c, request, self.engine.status_enabled())
                        });
                        if request {
                            accept = ui.button("Accept").raised().clicked();
                            ui.label(RichText::new("contact request").color(p.warn));
                        }
                    });
                });
                // ADR-027: their group invites, answered here.
                for (n, inv) in self.engine.data.group_invites.iter().enumerate() {
                    if inv.from != c.key || request {
                        continue;
                    }
                    ui.horizontal(|ui| {
                        let what = termchat_engine::clean(&inv.roster.name);
                        ui.label(
                            RichText::new(format!("invites you to the group \"{what}\""))
                                .color(p.warn),
                        );
                        if ui.button("Join").raised().clicked() {
                            join = Some((n, true));
                        }
                        if ui.button("Decline").raised().clicked() {
                            join = Some((n, false));
                        }
                    });
                }
                // ADR-045: an introduction waiting for our answer.
                match self.engine.pending_intro(i) {
                    Some(PendingIntro::Ask {
                        id,
                        nickname,
                        fingerprint,
                    }) => {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "wants to introduce you to {nickname}·{fingerprint}"
                                ))
                                .color(p.warn),
                            );
                            if ui.button("Allow").raised().clicked() {
                                intro = Some((id, Some(IntroAnswer::Allow), false));
                            }
                            if ui
                                .button("Allow incognito")
                                .raised()
                                .on_hover_text("They meet a new identity of yours, not this one")
                                .clicked()
                            {
                                intro = Some((id, Some(IntroAnswer::AllowIncognito), false));
                            }
                            if ui.button("Decline").raised().clicked() {
                                intro = Some((id, Some(IntroAnswer::Decline), false));
                            }
                        });
                    }
                    Some(PendingIntro::Offer {
                        id,
                        nickname,
                        fingerprint,
                    }) => {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("introduces {nickname}·{fingerprint}"))
                                    .color(p.warn),
                            );
                            if ui.button("Add").raised().clicked() {
                                intro = Some((id, None, true));
                            }
                            if ui.button("Ignore").raised().clicked() {
                                intro = Some((id, None, false));
                            }
                        });
                    }
                    None => {}
                }
                let waiting = c.hidden.len() + c.held_back as usize;
                if request && waiting > 0 {
                    ui.label(
                        RichText::new(format!("{waiting} messages hidden until you accept"))
                            .color(p.dim),
                    );
                }
            });
        if accept {
            self.engine.accept(i);
        }
        let answered = match intro {
            Some((id, Some(a), _)) => self.engine.answer_intro(i, id, a).map(|_| None),
            Some((id, None, add)) => self.engine.answer_offer(i, id, add),
            None => Ok(None),
        };
        match answered {
            Ok(Some(j)) => self.open = Some(self.engine.data.contacts[j].key),
            Ok(None) => {}
            Err(e) => self.status = e,
        }
        match join {
            Some((n, true)) => match self.engine.accept_group(n) {
                Ok(g) => self.select_group(g),
                Err(e) => self.status = e,
            },
            Some((n, false)) => self.engine.decline_group(n),
            None => {}
        }
        match next {
            Some(Menu::Open(d)) => self.dialog = Some(d),
            Some(Menu::Search) => {
                self.open_search();
            }
            Some(Menu::SearchAll) => self.dialog = Some(Dialog::search_all()),
            Some(Menu::Pin) => {
                self.engine.edit(i, |c| c.pinned = !c.pinned);
                self.engine.resort();
            }
            Some(Menu::Archive) => {
                self.engine.edit(i, |c| c.archived = !c.archived);
                self.engine.resort();
            }
            Some(Menu::Mute) => {
                self.engine.cycle_chat_mute(i);
            }
            Some(Menu::Block) => {
                let on = !self.engine.data.contacts[i].blocked;
                self.engine.block(i, on);
            }
            Some(Menu::NoHistory) => self.engine.edit(i, |c| c.set_no_history(!c.no_history)),
            Some(Menu::DndNotify) => {
                let on = !self.engine.data.contacts[i].dnd_notify;
                self.engine.set_dnd_notify(i, on);
            }
            Some(Menu::Report) => {
                if let Some(text) = self.engine.report_text(i) {
                    self.dialog = Some(Dialog::Report(text));
                }
            }
            None => {}
        }
    }

    /// ADR-061: the picker floats above its button and leaves the chat
    /// usable. A pick inserts and keeps it open; Esc, the button or a click
    /// elsewhere closes it.
    fn emoji_picker(&mut self, ctx: &egui::Context, p: &Pal, anchor: egui::Rect, thread: bool) {
        const CELL: f32 = 34.0;
        const GAP: f32 = 4.0;
        if self.emoji_thread != thread {
            return;
        }
        let Some((mut query, mut tab)) = self.emoji.take() else {
            return;
        };
        let mut keep = !ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let choices = match self.open_group() {
            Some(g) => self.engine.emoji_choices_in_group(g),
            None => self.engine.emoji_choices(),
        };
        // ADR-069: the group's pack has its own tab even beside one of ours
        // with the same name.
        let mut tabs: Vec<(Option<&str>, bool)> = Vec::new();
        for choice in &choices {
            let tab = (choice.pack.as_deref(), choice.group);
            if !tabs.contains(&tab) {
                tabs.push(tab);
            }
        }
        if tab >= tabs.len() {
            tab = 0;
        }
        let mut chosen = None;
        let area = egui::Area::new(egui::Id::unique("emoji picker"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::LEFT_BOTTOM)
            .fixed_pos(anchor.left_top() - egui::vec2(0.0, 4.0))
            .constrain(true)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .fill(p.surface)
                    .stroke(Stroke::new(1.0, p.line))
                    .show(ui, |ui| {
                        ui.set_width(5.0 * CELL + 4.0 * GAP + 12.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut query)
                                .hint_text("Search")
                                .desired_width(f32::INFINITY),
                        );
                        ui.add_space(6.0);
                        if tabs.len() > 1 {
                            egui::ScrollArea::horizontal()
                                .id_salt("emoji tabs")
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        for (n, (pack, group)) in tabs.iter().enumerate() {
                                            let label = match group {
                                                true => format!(
                                                    "G·{}",
                                                    termchat_engine::emoji::tab_label(*pack)
                                                        .chars()
                                                        .take(6)
                                                        .collect::<String>()
                                                ),
                                                false => termchat_engine::emoji::tab_label(*pack),
                                            };
                                            let r = ui
                                                .add_sized(
                                                    [64.0, 22.0],
                                                    egui::Button::selectable(tab == n, label),
                                                )
                                                .raised();
                                            let hover = match group {
                                                true => format!(
                                                    "Group pack {}",
                                                    pack.unwrap_or_default()
                                                ),
                                                false => pack.unwrap_or("built-in").to_string(),
                                            };
                                            if r.on_hover_text(hover).clicked() {
                                                tab = n;
                                            }
                                        }
                                    });
                                });
                            ui.add_space(4.0);
                        }
                        // A search looks in every pack; otherwise the tab's.
                        let q = query.to_lowercase();
                        let shown: Vec<_> = choices
                            .iter()
                            .filter(|c| match q.is_empty() {
                                true => (c.pack.as_deref(), c.group) == tabs[tab],
                                false => {
                                    c.name.contains(&q)
                                        || c.pack.as_deref().unwrap_or_default().contains(&q)
                                }
                            })
                            .collect();
                        egui::ScrollArea::vertical()
                            .max_height(5.0 * (CELL + GAP))
                            .show(ui, |ui| {
                                if shown.is_empty() {
                                    ui.label(RichText::new("No matching emoji").color(p.dim));
                                }
                                for row in shown.chunks(5) {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = GAP;
                                        for choice in row {
                                            let (rect, r) = ui.allocate_exact_size(
                                                egui::vec2(CELL, CELL),
                                                egui::Sense::click(),
                                            );
                                            let edge = if r.hovered() {
                                                p.accent
                                            } else if choice.shadowed {
                                                p.line
                                            } else {
                                                p.surface
                                            };
                                            ui.painter().rect_stroke(
                                                rect,
                                                3,
                                                Stroke::new(1.0, edge),
                                                egui::StrokeKind::Inside,
                                            );
                                            let size = markdown::emoji_size(&choice.rows, 2.0);
                                            let min = rect.center() - size / 2.0;
                                            markdown::paint_emoji(
                                                ui.painter(),
                                                p,
                                                &choice.rows,
                                                min.round(),
                                                2.0,
                                            );
                                            if r.on_hover_text(&choice.reference).clicked() {
                                                chosen = Some(choice.reference.clone());
                                            }
                                        }
                                    });
                                    ui.add_space(GAP);
                                }
                            });
                    });
            });
        let outside = ctx.input(|i| {
            i.pointer.any_click()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|at| !area.response.rect.contains(at) && !anchor.contains(at))
        });
        if outside {
            keep = false;
        }
        if let Some(reference) = chosen {
            if thread {
                self.thread_input.push_str(&reference);
                ctx.memory_mut(|m| m.request_focus(thread_field_id()));
            } else {
                self.input.push_str(&reference);
                self.focus_input = true;
            }
        }
        if keep {
            self.emoji = Some((query, tab));
        }
    }

    fn input_row(&mut self, ui: &mut egui::Ui, p: &Pal, at: Open) {
        if self.picked.is_some() {
            return self.pick_bar(ui, p);
        }
        if let Open::Group(g) = at
            && let Some(end) = self.engine.group_own_muted_until(g)
        {
            ui.add_space(8.0);
            ui.label(
                RichText::new(format!(
                    "Muted until {} UTC",
                    termchat_engine::engine::utc_minute(end)
                ))
                .color(p.warn),
            );
            ui.label(RichText::new("A moderator can lift it.").color(p.dim));
            return;
        }
        if let Open::Group(g) = at
            && self
                .feed
                .channel()
                .is_some_and(|id| self.engine.group_replies_only(g, id))
        {
            ui.label("Only admins can post. Reply in a thread.");
            return;
        }
        // ADR-074 I16: slow mode, with the wait after our own post.
        if let Open::Group(g) = at
            && let Some((slow, wait)) = self
                .feed
                .channel()
                .and_then(|id| self.engine.group_slow(g, id))
        {
            let text = match wait {
                Some(s) => {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_secs(1));
                    format!("Slow mode: next message in {s} s")
                }
                None => format!(
                    "Slow mode: one message every {}",
                    termchat_engine::engine::slow_label(slow)
                ),
            };
            ui.label(RichText::new(text).color(p.dim));
        }
        let ai = matches!(at, Open::Chat(i) if self.engine.data.contacts[i].ai);
        let timer = match at {
            Open::Chat(i) => self.engine.data.contacts[i].expires_in,
            Open::Group(g) => self.engine.data.groups[g].timer(),
        };
        let label = |t: Option<u32>| {
            RichText::new(match t {
                Some(s) => format!("timer {}", span(u64::from(s))),
                None => "timer off".into(),
            })
            .monospace()
        };
        let file_text = RichText::new("File");
        let timer_text = label(timer);
        // SEND is as wide as the two buttons under it; the timer button keeps
        // the width of its longest label, so nothing jumps when it changes.
        let width = |t: &RichText| {
            egui::WidgetText::from(t.clone())
                .into_galley(ui, None, f32::INFINITY, egui::TextStyle::Button)
                .size()
                .x
                + 2.0 * ui.spacing().button_padding.x
        };
        let timer_width = TIMERS.iter().map(|t| width(&label(*t))).fold(0.0, f32::max);
        let send_width = width(&file_text) + ui.spacing().item_spacing.x + timer_width;
        // Three lines on view, wrapped; the rest scrolls inside the frame.
        let font = egui::TextStyle::Monospace.resolve(ui.style());
        let rows = ui
            .fonts_mut(|f| f.layout_no_wrap("x\nx\nx".into(), font, Color32::WHITE))
            .size()
            .y;
        // The field's frame: text, margins, stroke. The buttons span it exactly.
        let (margin, stroke_width): (i8, f32) = (6, 1.0);
        let field_height = rows + 2.0 * (f32::from(margin) + stroke_width);
        let mut send = false;
        let mut later = None;
        let mut once = false;
        let contact_chat = self.open_group().is_none()
            && self
                .open
                .and_then(|k| self.engine.index(&k))
                .is_some_and(|i| {
                    let c = &self.engine.data.contacts[i];
                    !c.notes && !c.ai && !c.own
                });
        self.later_strip(ui, p, at);
        let banner = match self.compose {
            Compose::New => None,
            Compose::Reply(r) => Some(match self.locate(at, r) {
                Some(n) => {
                    let text = clean_text(&self.msgs(at)[n].text);
                    let first = text.lines().next().unwrap_or_default().to_string();
                    (Icon::Reply, format!("Answering: {first}"))
                }
                None => (Icon::Reply, "Answering a message that is gone".into()),
            }),
            Compose::Edit(_) => Some((Icon::Edit, "Editing your message…".into())),
        };
        if let Some((icon, banner)) = banner {
            // An open emoji picker takes Esc first.
            let esc = self.emoji.is_none()
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
            ui.horizontal(|ui| {
                sprites::icon(ui, icon, 1.0, p.accent);
                // The strip itself cancels: a click, or Esc.
                let cancel = ui
                    .add(
                        egui::Label::new(RichText::new(banner).color(p.accent))
                            .truncate()
                            .sense(egui::Sense::click()),
                    )
                    .on_hover_text("Click or Esc to cancel");
                if cancel.clicked() || esc {
                    if matches!(self.compose, Compose::Edit(_)) {
                        self.input.clear();
                    }
                    self.compose = Compose::New;
                }
            });
        }
        let id = ui.make_persistent_id(("composer", self.open, self.group));
        let (format, emoji) = markdown::toolbar(ui, p);
        let ctrl_j = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::J));
        if emoji.clicked() || ctrl_j {
            self.toggle_emoji(false);
        }
        self.emoji_picker(ui.ctx(), p, emoji.rect, false);
        if let Some(icon) = format {
            let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            let selection = if self.focus_input {
                None
            } else {
                state.cursor.char_range()
            };
            let cursor = markdown::insert(&mut self.input, selection, icon);
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(cursor)));
            state.store(ui.ctx(), id);
            self.focus_input = false;
            ui.memory_mut(|m| m.request_focus(id));
        }
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let column = Layout::top_down(Align::Min);
                let size = egui::vec2(send_width, field_height);
                ui.allocate_ui_with_layout(size, column, |ui| {
                    ui.set_min_height(field_height);
                    let button = crate::synth::button(ui, p, "SEND", egui::vec2(send_width, 28.0));
                    send = button.clicked();
                    // PLAN Q4: a new message can wait to go later.
                    if matches!(self.compose, Compose::New) {
                        let button = button.on_hover_text("Right-click: send later");
                        button.context_menu(|ui| {
                            for s in LATER {
                                if ui.button(format!("Send in {}", span(s))).raised().clicked() {
                                    later = Some(now() + s);
                                    ui.close();
                                }
                            }
                            // ADR-077: a secret, to a contact only.
                            if contact_chat {
                                ui.separator();
                                if ui.button("Send once").raised().clicked() {
                                    once = true;
                                    ui.close();
                                }
                            }
                        });
                    }
                    // File and the timer sit on the field's bottom edge.
                    ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                        ui.horizontal(|ui| {
                            let file = ui
                                .add(egui::Button::new(file_text).corner_radius(p.round(2)))
                                .raised()
                                .on_hover_text(if ai {
                                    "A UTF-8 text file up to 256 KiB or an image up to 10 MiB"
                                } else {
                                    "Send a file, up to 25 MiB"
                                });
                            if file.clicked() {
                                self.dialog = Some(Dialog::SendFile {
                                    path: String::new(),
                                    error: String::new(),
                                });
                            }
                            let t = ui
                                .add(
                                    egui::Button::new(timer_text)
                                        .corner_radius(p.round(2))
                                        .min_size(egui::vec2(timer_width, 0.0)),
                                )
                                .raised()
                                .on_hover_text(match at {
                                    Open::Chat(_) => {
                                        "Disappearing messages: click for the next timer"
                                    }
                                    Open::Group(_) => {
                                        "Disappearing messages: the group's admin sets it"
                                    }
                                });
                            if t.clicked() {
                                let done = match at {
                                    Open::Chat(i) => Ok(self.engine.cycle_chat_timer(i)),
                                    Open::Group(g) => self.engine.cycle_group_timer(g),
                                };
                                if let Err(e) = done {
                                    self.status = e;
                                }
                            }
                        });
                    });
                });
                let focused = ui.memory(|m| m.has_focus(id));
                // Enter sends; Shift+Enter breaks the line.
                let enter = focused
                    && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
                send |= enter;
                let v = ui.visuals();
                let stroke = match focused {
                    true => v.selection.stroke,
                    false => v.widgets.noninteractive.bg_stroke,
                };
                let stroke = Stroke::new(stroke_width, stroke.color);
                egui::Frame::new()
                    .fill(v.extreme_bg_color)
                    .stroke(stroke)
                    .corner_radius(p.round(4))
                    .inner_margin(egui::Margin::symmetric(8, margin))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(rows)
                            .min_scrolled_height(rows)
                            .auto_shrink([false, true])
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                            )
                            .show(ui, |ui| {
                                if std::mem::take(&mut self.focus_input) {
                                    let end = egui::text::CCursor::new(self.input.chars().count());
                                    let mut state = egui::TextEdit::load_state(ui.ctx(), id)
                                        .unwrap_or_default();
                                    state
                                        .cursor
                                        .set_char_range(Some(egui::text::CCursorRange::one(end)));
                                    state.store(ui.ctx(), id);
                                    ui.memory_mut(|m| m.request_focus(id));
                                }
                                ui.add(
                                    egui::TextEdit::multiline(&mut self.input)
                                        .id(id)
                                        .frame(egui::Frame::NONE)
                                        .margin(egui::Margin::ZERO)
                                        .min_size(egui::vec2(0.0, rows))
                                        .desired_width(f32::INFINITY)
                                        .hint_text(if ai {
                                            "Message to the AI"
                                        } else {
                                            "Encrypted message"
                                        })
                                        .font(egui::TextStyle::Monospace),
                                )
                            });
                    });
            });
        });
        if once {
            self.dialog = Some(Dialog::SendOnce {
                text: Default::default(),
                error: String::new(),
            });
        }
        if let Some(at_time) = later
            && !self.input.trim().is_empty()
        {
            let done = match at {
                Open::Chat(i) => self.engine.send_later(i, &self.input, at_time),
                Open::Group(g) => self.write_channel(g).and_then(|channel| {
                    self.engine
                        .send_group_later_in_channel(g, channel, &self.input, at_time)
                }),
            };
            match done {
                Ok(()) => {
                    self.input.clear();
                    if let Some(draft) = self.draft_slot() {
                        draft.clear();
                    }
                }
                Err(e) => self.status = e,
            }
            return;
        }
        if !send || self.input.trim().is_empty() {
            return;
        }
        self.threads_dirty = true;
        let text = std::mem::take(&mut self.input);
        let gone = "the message you answer is gone; Esc to write without it";
        let sent = match (self.compose, at) {
            (Compose::New, Open::Chat(i)) => self.engine.send(i, &text),
            (Compose::New, Open::Group(g)) => match self.feed.channel() {
                Some(channel) => self.engine.send_group_in_channel(g, channel, &text),
                None => Err(FORMER_READ_ONLY.into()),
            },
            (Compose::Reply(r), _) => match (self.locate(at, r), at) {
                (Some(n), Open::Chat(i)) => self.engine.reply(i, n, &text),
                (Some(n), Open::Group(g)) => self.engine.reply_group(g, n, &text),
                (None, _) => Err(gone.into()),
            },
            (Compose::Edit(id), _) => match (self.locate(at, Ref { id, theirs: false }), at) {
                (Some(n), Open::Chat(i)) => self.engine.edit_message(i, n, &text),
                (Some(n), Open::Group(g)) => self.engine.edit_group_message(g, n, &text),
                (None, _) => Err("the message is gone; Esc to stop editing".into()),
            },
        };
        match sent {
            Ok(()) => {
                self.compose = Compose::New;
                if let Some(draft) = self.draft_slot() {
                    draft.clear();
                }
            }
            Err(e) => {
                self.input = text;
                self.status = e;
            }
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui, p: &Pal) {
        let (mut backup, mut news) = (false, false);
        let mut status_dialog = false;
        let unread_news = self.engine.news_unread();
        let e = &self.engine;
        ui.horizontal(|ui| {
            let (text, ok) = match (e.connected, e.data.tor) {
                (true, true) => ("online via Tor", true),
                (false, true) => ("connecting via Tor…", false),
                (true, false) => ("online", true),
                (false, false) => ("connecting…", false),
            };
            sprites::labelled(
                ui,
                Icon::Dot,
                RichText::new(text),
                if ok { p.accent } else { p.warn },
            );
            ui.label(RichText::new(termchat_engine::clean(&e.data.nickname)).color(p.dim));
            if e.status_enabled() {
                let label = e
                    .my_status()
                    .map(termchat_engine::engine::status_label)
                    .unwrap_or_else(|| "set status".into());
                if ui.link(RichText::new(label).color(p.mauve)).clicked() {
                    status_dialog = true;
                }
            }
            if e.needs_backup() {
                sprites::icon(ui, Icon::Warning, 1.0, p.warn);
                backup = ui
                    .link(RichText::new("no backup yet").color(p.warn))
                    .clicked();
            }
            let note = match &e.update {
                Some(v) => format!("termchat.app {v} is out"),
                None => "new in this version".into(),
            };
            if unread_news {
                news = ui.link(RichText::new(note).color(p.accent)).clicked();
            }
            ui.label(RichText::new(&self.status).color(p.warn));
        });
        if backup {
            self.dialog = Some(Dialog::backup());
        }
        if news {
            self.dialog = Some(Dialog::News);
        }
        if status_dialog {
            self.dialog = Some(Dialog::set_status(&self.engine));
        }
    }

    fn toasts(&mut self, ctx: &egui::Context, p: &Pal) {
        let mut picked = None;
        for (n, t) in self.toasts.iter().enumerate() {
            let y = -40.0 - 52.0 * n as f32;
            egui::Area::new(egui::Id::unique(("toast", n)))
                .anchor(Align2::RIGHT_BOTTOM, [-16.0, y])
                .show(ctx, |ui| {
                    let r = egui::Frame::new()
                        .fill(p.surface)
                        .stroke(Stroke::new(1.0, p.accent))
                        .corner_radius(p.round(4))
                        .inner_margin(10)
                        .show(ui, |ui| ui.label(&t.text))
                        .response
                        .interact(egui::Sense::click());
                    if r.clicked() {
                        picked = Some(n);
                    }
                });
        }
        if let Some(n) = picked {
            let t = self.toasts.remove(n);
            match t.group {
                Some(id) => {
                    if let Some(g) = self.engine.data.groups.iter().position(|g| g.id == id) {
                        self.select_group(g);
                    }
                }
                None => self.select(t.key),
            }
        }
    }
}

/// What the chat menu asked for.
enum Menu {
    Open(Dialog),
    Search,
    SearchAll,
    Mute,
    Pin,
    Archive,
    Block,
    NoHistory,
    Report,
    /// ADR-068: their messages ring even while we ask not to be disturbed.
    DndNotify,
}

/// A heading over a group of menu items.
fn menu_heading(ui: &mut egui::Ui, p: &Pal, title: &str, first: bool) {
    if !first {
        ui.separator();
    }
    ui.label(caps(title, p.dim));
}

/// The menu of the open chat, in sections; what would lose something last, in red.
fn chat_menu(
    ui: &mut egui::Ui,
    p: &Pal,
    c: &Contact,
    request: bool,
    status_on: bool,
) -> Option<Menu> {
    let verified = if c.verified {
        "verified"
    } else {
        "not verified"
    };
    let red = |s: &str| RichText::new(s).color(p.danger);
    ui.set_min_width(180.0);
    let mut next = None;
    let mut pick = |ui: &mut egui::Ui, label: RichText, m: Menu| {
        if ui.button(label).raised().clicked() {
            next = Some(m);
        }
    };
    menu_heading(ui, p, "CHAT", true);
    pick(ui, RichText::new("Search"), Menu::Search);
    pick(ui, RichText::new("Search all chats"), Menu::SearchAll);
    pick(ui, RichText::new("Export"), Menu::Open(Dialog::Export));
    // ADR-046: Notes is no one to mute, name, pin, verify, block or delete.
    if c.notes {
        pick(ui, RichText::new("Icon"), Menu::Open(Dialog::Icon));
        pick(ui, red("Clear history"), Menu::Open(Dialog::ClearHistory));
    } else if c.ai {
        menu_heading(ui, p, "AI", false);
        let mute = termchat_engine::engine::mute_label(c.muted_until);
        pick(ui, RichText::new(format!("Mute: {mute}")), Menu::Mute);
        let rename = Dialog::Rename(c.petname.clone().unwrap_or_default());
        pick(ui, RichText::new("Rename"), Menu::Open(rename));
        pick(ui, RichText::new("Icon"), Menu::Open(Dialog::Icon));
        pick(
            ui,
            RichText::new("AI settings"),
            Menu::Open(Dialog::Settings(4)),
        );
        ui.separator();
        pick(ui, red("Clear history"), Menu::Open(Dialog::ClearHistory));
        pick(ui, red("Delete"), Menu::Open(Dialog::Delete));
    } else {
        let history = if c.no_history {
            "Keep history"
        } else {
            "No history"
        };
        pick(ui, RichText::new(history), Menu::NoHistory);
        menu_heading(ui, p, "CONTACT", false);
        let mute = termchat_engine::engine::mute_label(c.muted_until);
        pick(ui, RichText::new(format!("Mute: {mute}")), Menu::Mute);
        pick(
            ui,
            RichText::new(if c.pinned { "Unpin" } else { "Pin" }),
            Menu::Pin,
        );
        let archive = if c.archived { "Unarchive" } else { "Archive" };
        pick(ui, RichText::new(archive), Menu::Archive);
        if status_on {
            let notify = if c.dnd_notify {
                "Notify during do not disturb: on"
            } else {
                "Notify during do not disturb: off"
            };
            pick(ui, RichText::new(notify), Menu::DndNotify);
        }
        let rename = Dialog::Rename(c.petname.clone().unwrap_or_default());
        pick(ui, RichText::new("Rename"), Menu::Open(rename));
        pick(ui, RichText::new("Icon"), Menu::Open(Dialog::Icon));
        if !request {
            pick(
                ui,
                RichText::new("Introduce"),
                Menu::Open(Dialog::Introduce),
            );
        }
        let safety = format!("Safety number ({verified})");
        pick(ui, RichText::new(safety), Menu::Open(Dialog::Verify));
        ui.separator();
        pick(ui, red("Clear history"), Menu::Open(Dialog::ClearHistory));
        let block = if c.blocked { "Unblock" } else { "Block" };
        pick(ui, red(block), Menu::Block);
        pick(ui, red("Report"), Menu::Report);
        let delete = if request { "Reject request" } else { "Delete" };
        pick(ui, red(delete), Menu::Open(Dialog::Delete));
    }
    if next.is_some() {
        ui.close();
    }
    next
}

/// The menu of the open group, in the same sections as a chat's.
fn group_menu(
    ui: &mut egui::Ui,
    p: &Pal,
    group: &Group,
    restricted: bool,
    profile: &(Option<String>, Option<u8>),
    pack_item: bool,
    channels: bool,
) -> Option<Menu> {
    ui.set_min_width(180.0);
    let mut next = None;
    let mut pick = |ui: &mut egui::Ui, label: RichText, m: Menu| {
        if ui.button(label).raised().clicked() {
            next = Some(m);
        }
    };
    menu_heading(ui, p, "CHAT", true);
    if !group.left && !restricted {
        let poll = Dialog::NewPoll {
            group: group.id,
            question: String::new(),
            options: vec![String::new(); 2],
            multi: false,
            error: String::new(),
        };
        pick(ui, RichText::new("New poll"), Menu::Open(poll));
        let event = Dialog::NewEvent {
            group: group.id,
            title: String::new(),
            start: String::new(),
            minutes: String::new(),
            place: String::new(),
            target: None,
            error: String::new(),
        };
        pick(ui, RichText::new("New event"), Menu::Open(event));
    }
    pick(ui, RichText::new("Search"), Menu::Search);
    pick(ui, RichText::new("Search all chats"), Menu::SearchAll);
    pick(ui, RichText::new("Export"), Menu::Open(Dialog::Export));
    menu_heading(ui, p, "GROUP", false);
    pick(ui, RichText::new("Members"), Menu::Open(Dialog::Members));
    // ADR-074, rule 18: once a group has channels, or for the main admin.
    if channels {
        pick(
            ui,
            RichText::new("Channels"),
            Menu::Open(Dialog::channels()),
        );
    }
    if !group.left {
        pick(
            ui,
            RichText::new("Your group profile"),
            Menu::Open(Dialog::GroupProfile {
                nickname: profile.0.clone().unwrap_or_default(),
                icon: profile.1,
                error: String::new(),
            }),
        );
    }
    // ADR-069, rule 18: only the main admin with a pack to attach, or any
    // member of a group that has one.
    if pack_item {
        pick(
            ui,
            RichText::new("Group emoji pack"),
            Menu::Open(Dialog::GroupPack(String::new())),
        );
    }
    pick(
        ui,
        RichText::new("Moderation log"),
        Menu::Open(Dialog::ModLog),
    );
    if group.is_admin() {
        pick(
            ui,
            RichText::new("Invite"),
            Menu::Open(Dialog::InviteToGroup(String::new())),
        );
    }
    let mute = termchat_engine::engine::mute_label(group.muted_until);
    pick(ui, RichText::new(format!("Mute: {mute}")), Menu::Mute);
    pick(ui, RichText::new("Icon"), Menu::Open(Dialog::Icon));
    ui.separator();
    pick(
        ui,
        RichText::new("Clear history").color(p.danger),
        Menu::Open(Dialog::ClearHistory),
    );
    if !group.left {
        pick(
            ui,
            RichText::new("Leave").color(p.danger),
            Menu::Open(Dialog::LeaveGroup),
        );
    }
    if next.is_some() {
        ui.close();
    }
    next
}

/// What the history draws: a chat's messages, or a group's (ADR-027).
struct View<'a> {
    msgs: &'a [Msg],
    packs: &'a [termchat_engine::emoji::Pack],
    group: Option<&'a Group>,
    polls: Option<(&'a Engine, usize)>,
    /// The group's reactions by message, gathered once per frame.
    reactions: termchat_engine::data::Reactions,
    me: Key,
    /// The other side reads answers and reactions (ADR-025); always in a group.
    rich: bool,
    show_formatting: bool,
    /// Search shows source text. An empty search still shows all messages.
    query: Option<&'a str>,
    /// ADR-046 amendment 1: in Notes, the filter chosen.
    filter: Option<&'a NoteFilter>,
    /// Picking messages to delete: a click picks instead.
    picked: Option<&'a [Ref]>,
    threads: Option<&'a ThreadIndex>,
    /// The thread panel: only these rows, in this order, with no quote and
    /// no way into a thread (audit 2026-12-06b, finding 8).
    rows: Option<&'a [usize]>,
    /// ADR-064: the menu offers Pin, and Unpin on the pinned message.
    can_pin: bool,
    /// ADR-082: a 1:1 chat or Notes, where an SSH key may be offered.
    ssh: Option<(&'a Engine, usize)>,
    /// ADR-074: the group feed on screen; `None` outside groups.
    feed: Option<GroupFeed>,
    pinned: Option<MsgKey>,
    /// ADR-064: scroll to the row with this key once, or open its menu.
    jump: Option<(MsgKey, bool)>,
    /// The current jump target, while its accent stroke shows.
    jump_highlight: Option<MsgKey>,
}

/// Our reaction to `m` in group `g`.
fn my_group_reaction(g: &Group, m: &Msg, me: Key) -> Option<u8> {
    let id = m.id?;
    g.reactions_to(id).find(|(k, _)| *k == me).map(|(_, r)| r)
}

/// The thread panel's field; one panel is open at a time.
fn thread_field_id() -> egui::Id {
    egui::Id::unique("thread-composer")
}

/// The history; what a click on a message asks for.
fn messages(ui: &mut egui::Ui, p: &Pal, v: View) -> Option<Act> {
    let width = ui.available_width();
    let mut act = None;
    let mut last_author = None;
    let formatted = v.show_formatting && v.query.is_none();
    let searching = v.query.is_some_and(|q| !q.trim().is_empty());
    let matches = if searching {
        search_rows(v.msgs, v.query.unwrap_or_default())
    } else {
        Vec::new()
    };
    let mut found = 0;
    let order: Box<dyn Iterator<Item = usize>> = match v.rows {
        Some(rows) => Box::new(rows.iter().copied()),
        None => Box::new(0..v.msgs.len()),
    };
    let in_panel = v.rows.is_some();
    for n in order {
        let Some(m) = v.msgs.get(n) else {
            continue;
        };
        // The Notes filter first: a hit it hides is no hit (L.2).
        if v.filter.is_some_and(|f| !note_shown(m, f)) {
            continue;
        }
        // ADR-074: a group shows the open channel only, its search too.
        if !in_panel
            && let (Some(feed), Some(g)) = (v.feed, v.group)
            && !feed.shows(g, m)
        {
            continue;
        }
        // W2: a group's thread answers live in the thread; a search finds them all.
        if !searching && !in_panel && v.threads.is_some_and(|t| t.in_thread(n)) {
            continue;
        }
        let text = match &m.file {
            Some(f) => clean_text(&f.label()),
            // A poll's question is plain text, never Markdown (ADR-057).
            None if !formatted
                || m.status == Status::System
                || m.poll.is_some()
                || m.event.is_some() =>
            {
                clean_text(&m.text)
            }
            None => String::new(),
        };
        if searching {
            if matches.binary_search(&n).is_err() {
                continue;
            }
            found += 1;
        }
        if m.status == Status::System {
            ui.vertical_centered(|ui| {
                egui::Frame::new()
                    .stroke(Stroke::new(1.0, p.line))
                    .corner_radius(p.round(2))
                    .inner_margin(6)
                    .show(ui, |ui| match text.strip_prefix("⚠ ") {
                        Some(rest) => sprites::labelled(
                            ui,
                            Icon::Warning,
                            RichText::new(rest).monospace(),
                            p.warn,
                        ),
                        None => {
                            ui.label(RichText::new(text).monospace().color(p.dim));
                        }
                    });
            });
            ui.add_space(6.0);
            last_author = None;
            continue;
        }
        let theirs = m.id.and_then(|id| v.reactions.get(&id));
        let my_reaction = match v.group {
            Some(_) => theirs
                .into_iter()
                .flatten()
                .find(|(k, _)| *k == v.me)
                .map(|&(_, r)| r),
            None => m.my_reaction,
        };
        // In a group, who wrote it, over each run of their messages.
        if let Some(g) = v.group
            && !m.mine
            && last_author != Some(m.author)
        {
            let who = m
                .author
                .and_then(|k| g.display_name_of(&k))
                .unwrap_or_else(|| "someone".into());
            let colour = m.author.map_or(p.mauve, |k| p.slots[themes::name_slot(&k)]);
            ui.label(RichText::new(who).small().color(colour));
        }
        last_author = Some(m.author);
        let mut mark = match &m.status {
            Status::Queued | Status::Sending(_) => " · sending".to_string(),
            // ADR-041: drawn as checks after the time.
            Status::Sent => String::new(),
            Status::Failed(why) => format!(" · failed: {why}"),
            _ => String::new(),
        };
        if m.edited {
            mark.push_str(" · edited");
        }
        let align = if m.mine { Align::Max } else { Align::Min };
        let me = m.id.map(|id| Ref {
            id,
            theirs: !m.mine,
        });
        let on = me.is_some_and(|r| v.picked.is_some_and(|p| p.contains(&r)));
        let key = MsgKey::of(m);
        let jump = v.jump.filter(|(k, _)| *k == key);
        let highlighted = v.jump_highlight == Some(key);
        ui.with_layout(Layout::top_down(align), |ui| {
            ui.set_max_width(width * 0.7);
            let mut links = Vec::new();
            // egui gives a click to the widget placed last. The bubble's own
            // click goes under its content, at last frame's rect, so the poll
            // options and buttons inside the bubble still get theirs.
            let under_id = ui.make_persistent_id(("bubble", n, m.at));
            let under = ui
                .ctx()
                .data(|d| d.get_temp::<egui::Rect>(under_id))
                .map(|rect| ui.interact(rect, under_id, egui::Sense::click()));
            let bubble = egui::Frame::new()
                .fill(if m.mine { p.mine } else { p.theirs })
                .stroke(match on || highlighted {
                    true => Stroke::new(2.0, p.accent),
                    false => Stroke::NONE,
                })
                .corner_radius(p.round(4))
                .inner_margin(egui::Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    // In a thread every answer is to its first message: no quote.
                    if let Some(r) = m.reply_to.filter(|_| !in_panel) {
                        let quoted = v.msgs.iter().find(|q| {
                            !q.deleted
                                && match v.group {
                                    Some(_) => m.quotes_in_group(q),
                                    None => q.id == Some(r.id) && q.mine != r.theirs,
                                }
                        });
                        sprites::lead(ui, Icon::Reply, 1.0, p.dim, |ui| {
                            if let Some(q) =
                                quoted.filter(|q| formatted && q.file.is_none() && q.poll.is_none())
                            {
                                links.extend(markdown::show(ui, p, &q.text, true, v.packs));
                            } else {
                                let quote = match quoted {
                                    Some(q) => clean_text(&q.text)
                                        .lines()
                                        .next()
                                        .unwrap_or_default()
                                        .to_string(),
                                    None => "message no longer here".into(),
                                };
                                let quote = RichText::new(quote).monospace().italics().color(p.dim);
                                ui.add(egui::Label::new(quote).truncate());
                            }
                        });
                    }
                    match () {
                        // ADR-077: a line, and for their unopened secret a Show button.
                        _ if m.once.is_some() => {
                            // No `horizontal`: in a bubble that sizes to its text it gets no width.
                            ui.label(RichText::new(text).monospace().italics());
                            let held = matches!(m.once, Some(termchat_engine::data::Once::Held(_)));
                            if !m.mine
                                && held
                                && v.picked.is_none()
                                && ui.button("Show").raised().clicked()
                            {
                                act = Some(Act::OpenOnce(n));
                            }
                        }
                        _ if m.deleted => {
                            let removed = m.removed_by.map(|key| {
                                let who = v
                                    .group
                                    .and_then(|g| g.display_name_of(&key))
                                    .unwrap_or_else(|| "someone".into());
                                format!("Message removed by {who}")
                            });
                            ui.label(
                                RichText::new(removed.unwrap_or_else(|| "message deleted".into()))
                                    .italics()
                                    .color(p.dim),
                            );
                        }
                        _ if m.file.is_some() => {
                            sprites::lead(ui, Icon::Document, 1.0, p.accent, |ui| {
                                ui.label(RichText::new(text).monospace());
                            });
                        }
                        // An event's title heads its card, left-aligned as the card is.
                        _ if m.event.is_some() => {
                            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                ui.label(RichText::new(text).strong().size(16.0).color(p.text));
                            });
                        }
                        _ if !formatted || m.poll.is_some() => {
                            ui.label(RichText::new(text).monospace());
                        }
                        _ => links.extend(markdown::show(ui, p, &m.text, false, v.packs)),
                    }
                    if let Some(poll) = v.polls.and_then(|(engine, g)| engine.group_poll(g, n)) {
                        let active = poll.active && v.picked.is_none();
                        let w = ui.available_width().clamp(160.0, 320.0);
                        let font = egui::TextStyle::Body.resolve(ui.style());
                        for (i, option) in poll.options.iter().enumerate() {
                            if poll_option(ui, p, &font, w, option, poll.voters, active) {
                                act = Some(Act::Vote(n, i as u8));
                            }
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.label(format!(
                                "{} voted{}",
                                poll.voters,
                                if poll.closed { " · closed" } else { "" }
                            ));
                            if v.picked.is_none() && ui.button("Voters").raised().clicked() {
                                act = Some(Act::PollVoters(n));
                            }
                            if v.picked.is_none()
                                && m.mine
                                && poll.active
                                && ui.button("Close poll").raised().clicked()
                            {
                                act = Some(Act::ClosePoll(n));
                            }
                        });
                    }
                    if m.event.is_some() {
                        let event = v.polls.and_then(|(engine, g)| engine.group_event(g, n));
                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                            if let Some(event) = event {
                                event_card(ui, p, &event, m.mine, v.picked.is_none(), n, &mut act);
                            }
                        });
                    }
                })
                .response;
            if jump.is_some_and(|(_, menu)| !menu) {
                bubble.scroll_to_me(Some(Align::Center));
            }
            ui.ctx().data_mut(|d| d.insert_temp(under_id, bubble.rect));
            let pointable = v.rich && m.id.is_some() && !m.deleted && m.once.is_none();
            // ADR-046: a note answers no one and takes no reactions.
            let note = v.filter.is_some();
            if v.picked.is_some() {
                if me.is_some() && under.as_ref().is_some_and(|r| r.clicked()) {
                    act = Some(Act::Pick(n));
                }
            } else if let Some(r) = under.filter(|_| pointable || (m.file.is_none() && !m.deleted))
            {
                let r = r.on_hover_text(match (note, m.mine) {
                    (true, _) => "Right-click: forward, edit, delete",
                    (false, true) => {
                        "Double-click: answer. Right-click: react, forward, edit, delete"
                    }
                    (false, false) => "Double-click: answer. Right-click: react, forward",
                });
                // As in most desktop messengers.
                if pointable && r.double_clicked() && !note {
                    act = Some(Act::Reply(n));
                }
                let menu = egui::Popup::context_menu(&r);
                // ADR-064: a right click on the pin bar opens this menu.
                let menu = match jump.is_some_and(|(_, menu)| menu) {
                    true => menu.open_memory(egui::SetOpenCommand::Bool(true)),
                    false => menu,
                };
                menu.show(|ui| {
                    if m.file.is_none() {
                        let blocks = termchat_engine::markdown::save_blocks(&m.text);
                        if !blocks.is_empty() {
                            egui::ScrollArea::vertical()
                                .max_height(150.0)
                                .show(ui, |ui| {
                                    for block in blocks {
                                        if ui.button(&block.label).raised().clicked() {
                                            act = Some(Act::SaveBlock(block));
                                            ui.close();
                                        }
                                    }
                                });
                        }
                    }
                    let offer = v.ssh.map(|(engine, i)| engine.ssh_offer(i, n));
                    let label = match offer {
                        Some(termchat_engine::ssh::Offer::Keys(_)) => Some("Add SSH key"),
                        Some(termchat_engine::ssh::Offer::Verify) => {
                            Some("Verify this contact to add the key")
                        }
                        _ => None,
                    };
                    if let Some(label) = label
                        && ui.button(label).raised().clicked()
                    {
                        act = Some(Act::SshKey(n));
                        ui.close();
                    }
                    if m.file.is_none()
                        && m.once.is_none()
                        && ui.button("Copy text").raised().clicked()
                    {
                        ui.ctx().copy_text(clean_text(&m.text));
                        act = Some(Act::Copied("message copied"));
                        ui.close();
                    }
                    if !pointable {
                        return;
                    }
                    if !note {
                        ui.horizontal(|ui| {
                            for r in 0..REACTIONS {
                                let on = my_reaction == Some(r);
                                let hint = REACTION_NAMES[usize::from(r)];
                                if sprite(ui, p, r, 2.0, on).on_hover_text(hint).clicked() {
                                    act = Some(Act::React(n, r));
                                    ui.close();
                                }
                            }
                        });
                        ui.separator();
                        if ui.button("Answer").raised().clicked() {
                            act = Some(Act::Reply(n));
                            ui.close();
                        }
                        if !in_panel
                            && v.threads.and_then(|t| t.summary(n)).is_some()
                            && ui.button("Open thread").raised().clicked()
                        {
                            act = Some(Act::OpenThread(n));
                            ui.close();
                        }
                        // ADR-064: the pinned message offers Unpin, any other Pin.
                        if v.can_pin {
                            let pinned = v.pinned == Some(MsgKey::of(m));
                            if ui
                                .button(if pinned { "Unpin" } else { "Pin" })
                                .raised()
                                .raised()
                                .clicked()
                            {
                                act = Some(if pinned { Act::Unpin } else { Act::Pin(n) });
                                ui.close();
                            }
                        }
                    }
                    if m.forwardable().is_some() && ui.button("Forward").raised().clicked() {
                        act = Some(Act::Forward(n));
                        ui.close();
                    }
                    if !m.mine
                        && m.file.is_none()
                        && termchat_engine::emoji::missing_pack_reference(&m.text, v.packs)
                            .is_some()
                        && ui.button("Ask for pack").raised().clicked()
                    {
                        act = Some(Act::AskPack(n));
                        ui.close();
                    }
                    if m.expires_at.is_none()
                        && let Some(id) = m.id
                    {
                        ui.menu_button("Remind me", |ui| {
                            for s in LATER {
                                if ui.button(format!("In {}", span(s))).raised().clicked() {
                                    act = Some(Act::Remind(id, now() + s));
                                    ui.close();
                                }
                            }
                        });
                    }
                    if m.mine
                        && m.file.is_none()
                        && m.poll.is_none()
                        && m.event.is_none()
                        && v.polls.is_none_or(|(e, g)| e.group_edit_allowed(g, n))
                        && ui.button("Edit").raised().clicked()
                    {
                        act = Some(Act::Edit(n));
                        ui.close();
                    }
                    let delete = match v.group {
                        Some(_) => "Delete for everyone",
                        None if note => "Delete",
                        None => "Delete for both",
                    };
                    if m.mine && ui.button(delete).raised().clicked() {
                        act = Some(Act::Delete(n));
                        ui.close();
                    }
                    if !m.mine
                        && v.polls.is_some_and(|(e, g)| e.can_mod_delete(g, n))
                        && ui.button("Delete for everyone").raised().clicked()
                    {
                        act = Some(Act::Moderate(n));
                        ui.close();
                    }
                    if ui.button("Select").raised().clicked() {
                        act = Some(Act::Pick(n));
                        ui.close();
                    }
                });
            }
            if v.picked.is_none()
                && markdown::copy_link(ui, ui.make_persistent_id(("message links", n)), links)
            {
                act = Some(Act::Copied("address copied"));
            }
            if let Some(summary) = v.threads.and_then(|t| t.summary(n)).filter(|_| !in_panel) {
                let label = format!(
                    "{} repl{} · last {}",
                    summary.count,
                    if summary.count == 1 { "y" } else { "ies" },
                    termchat_engine::engine::age(summary.last_at)
                );
                if ui
                    .link(RichText::new(label).small().color(p.accent))
                    .clicked()
                {
                    act = Some(Act::OpenThread(n));
                }
            }
            let unsaved = m
                .file
                .as_ref()
                .is_some_and(|f| !m.mine && f.complete() && f.held());
            // ADR-046 amendment 1: a note is starred or not.
            if v.filter.is_some() && m.mine && !m.deleted {
                let (label, colour) = match m.my_reaction {
                    Some(_) => ("Starred", p.accent),
                    None => ("Star", p.dim),
                };
                if ui
                    .link(RichText::new(label).small().color(colour))
                    .clicked()
                {
                    act = Some(Act::Star(n));
                }
            }
            // ADR-044: decoded only on this click. One row, right under the file.
            let image = m.file.as_ref().is_some_and(|f| !m.mine && f.viewable());
            let offered = m.file.as_ref().is_some_and(|f| !m.mine && f.offered());
            if image || unsaved || offered {
                ui.horizontal(|ui| {
                    if image && ui.link(RichText::new("View").color(p.accent)).clicked() {
                        act = Some(Act::View(n));
                    }
                    if unsaved && ui.link(RichText::new("Save").color(p.accent)).clicked() {
                        act = Some(Act::Save(n));
                    }
                    if unsaved
                        && m.file
                            .as_ref()
                            .is_some_and(|f| f.name.ends_with(".emoji.txt"))
                        && ui.link(RichText::new("Add pack").color(p.accent)).clicked()
                    {
                        act = Some(Act::AddPack(n));
                    }
                    if offered && ui.link(RichText::new("Download").color(p.accent)).clicked() {
                        act = Some(Act::Download(n));
                    }
                    if offered && ui.link(RichText::new("Decline").color(p.dim)).clicked() {
                        act = Some(Act::Decline(n));
                    }
                });
            }
            let colour = if matches!(m.status, Status::Failed(_)) {
                p.danger
            } else {
                p.dim
            };
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{}{mark}", age(m.at)))
                        .small()
                        .color(colour),
                );
                if m.mine && m.status == Status::Sent {
                    let (icon, tint, hint) = match (m.read, m.delivered) {
                        (true, _) => (Icon::Checks, p.accent, "read"),
                        (_, true) => (Icon::Checks, p.dim, "delivered"),
                        _ => (Icon::Check, p.dim, "sent"),
                    };
                    crate::sprites::icon(ui, icon, 1.0, tint).on_hover_text(hint);
                }
                // In a group: each reaction once, how many, and who on hover.
                if let (Some(g), Some(list)) = (v.group, theirs) {
                    let who = |k: &Key| match *k == v.me {
                        true => "you".to_string(),
                        false => g.display_name_of(k).unwrap_or_else(|| "someone".into()),
                    };
                    for (r, keys) in reaction_buckets(list) {
                        let names: Vec<String> = keys.iter().map(who).collect();
                        let hint =
                            format!("{}: {}", REACTION_NAMES[usize::from(r)], names.join(", "));
                        sprite(ui, p, r, 1.5, false).on_hover_text(hint);
                        if names.len() > 1 {
                            ui.label(RichText::new(names.len().to_string()).small().color(p.dim));
                        }
                    }
                }
                // Theirs, then ours (ADR-025); in Notes ours is the star.
                let reacts = match v.filter {
                    Some(_) => [(None, false), (None, true)],
                    None => [(m.their_reaction, false), (m.my_reaction, true)],
                };
                for (r, mine) in reacts {
                    if let Some(r) = r {
                        let who = if mine { "you" } else { "they" };
                        let hint = format!("{who}: {}", REACTION_NAMES[usize::from(r)]);
                        sprite(ui, p, r, 1.5, false).on_hover_text(hint);
                    }
                }
            });
        });
        ui.add_space(4.0);
    }
    if searching && found == 0 {
        ui.vertical_centered(|ui| ui.label(RichText::new("Nothing found.").color(p.dim)));
    }
    act
}

/// Reaction `r` as its arcade sprite, `px` points a pixel, with a soft glow
/// (ADR-025). `on`: ours, framed.
fn sprite(ui: &mut egui::Ui, p: &Pal, r: u8, px: f32, on: bool) -> egui::Response {
    // `paint` rounds to whole screen pixels: 1.5 becomes 2 on a 1x screen,
    // so size the box from the rounded size or the edge is cut off.
    let ppp = ui.ctx().pixels_per_point();
    let px = (px * ppp).round().max(1.0) / ppp;
    let side = 11.0 * px + 4.0;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::click());
    let name = REACTION_NAMES[usize::from(r).min(REACTION_NAMES.len() - 1)];
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    let colour = p.reactions[usize::from(r).min(6)];
    let painter = ui.painter_at(rect.expand(2.0));
    if on || response.hovered() {
        painter.rect_stroke(rect, 2, Stroke::new(1.0, colour), egui::StrokeKind::Inside);
    }
    let origin = rect.min + egui::vec2(2.0, 2.0);
    crate::sprites::paint(&painter, origin, px, reactions::pixels(r), colour, true);
    response
}

/// A list heading that folds its section; `true` when it was clicked.
fn heading(ui: &mut egui::Ui, p: &Pal, title: &str, n: usize, folded: bool) -> bool {
    let r = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let fold = if folded { Icon::Folded } else { Icon::Unfolded };
            sprites::icon(ui, fold, 1.0, p.dim);
            let text = RichText::new(format!("{title}  {n}")).color(p.dim);
            // Not selectable: a selectable label takes the click from the heading.
            ui.add(egui::Label::new(text).selectable(false));
        })
        .response
        .interact(egui::Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, title));
    r.on_hover_text(if folded { "Show" } else { "Hide" })
        .clicked()
}

/// A square with initials, like the Android app; the "·fingerprint" a
/// name may carry (ADR-007) is not part of them.
/// The chat's square: its local icon if one was chosen, else its initials.
fn avatar(ui: &mut egui::Ui, p: &Pal, name: &str, icon: Option<&str>, size: f32) {
    let icon = icon.and_then(termchat_engine::contact_icons::ContactIcon::from_name);
    if let Some(icon) = icon {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
        ui.painter().rect_filled(rect, 4, p.surface);
        let glyph = egui::Rect::from_center_size(rect.center(), egui::vec2(size, size) * 0.45);
        sprites::contact_icon(ui.painter(), glyph, icon, p.text);
        return;
    }
    let initials: String = name
        .split('·')
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .take(2)
        .filter_map(|w| w.chars().next())
        .flat_map(char::to_uppercase)
        .collect();
    let initials = if initials.is_empty() {
        "?".into()
    } else {
        initials
    };
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    ui.painter().rect_filled(rect, 4, p.surface);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        initials,
        egui::FontId::proportional(size * 0.4),
        p.text,
    );
}

fn caps(text: &str, colour: Color32) -> RichText {
    RichText::new(text).monospace().small().color(colour)
}

/// The line under a name in the list, and whether it is good news.
fn list_state(c: &Contact, request: bool) -> (&'static str, bool) {
    match () {
        // ADR-046.
        _ if c.notes => ("ONLY ON YOUR DEVICES", true),
        _ if c.ai => ("AI · NOT ENCRYPTED", false),
        _ if request => ("CONTACT REQUEST", false),
        _ if c.left => ("LEFT", false),
        _ if c.blocked => ("BLOCKED", false),
        _ if !c.verified => ("NOT VERIFIED", false),
        _ => ("ENCRYPTED", true),
    }
}

/// The line under a group's name: its size, or that we are out of it.
fn group_state(g: &Group) -> (String, bool) {
    match (g.left, g.members().len()) {
        (true, _) => ("NO LONGER A MEMBER".into(), false),
        // Until the relay has made its queue.
        (false, 0) => ("SETTING UP…".into(), false),
        (false, 1) => ("1 MEMBER".into(), true),
        (false, n) => (format!("{n} MEMBERS"), true),
    }
}

/// The line under the name in the chat header.
fn chat_state(c: &Contact) -> (&'static str, bool) {
    match () {
        _ if c.notes => ("ONLY ON YOUR DEVICES", true),
        _ if c.ai => ("AI · NOT END-TO-END ENCRYPTED", false),
        _ if c.left => ("LEFT", false),
        _ if c.blocked => ("BLOCKED", false),
        _ if c.verified => ("ENCRYPTED · VERIFIED", true),
        _ => ("ENCRYPTED · NOT VERIFIED", false),
    }
}

/// ADR-066: an event's card under its title, left to right even in our own
/// right-aligned bubble; the chosen answer and reminder are outlined.
fn event_card(
    ui: &mut egui::Ui,
    p: &Pal,
    event: &termchat_engine::data::EventView,
    mine: bool,
    open: bool,
    n: usize,
    act: &mut Option<Act>,
) {
    let when = termchat_engine::engine::event_time::show_event_time(event.starts_at);
    let length = event
        .duration
        .map(|d| format!(" · {} min", d / 60))
        .unwrap_or_default();
    ui.label(RichText::new(format!("{when}{length}")).color(p.accent));
    if let Some(place) = &event.place {
        ui.label(place.as_str());
    }
    if event.changed {
        ui.label(RichText::new("time changed").color(p.warn));
    }
    if event.cancelled {
        ui.label(RichText::new("cancelled").color(p.warn));
    }
    ui.add_space(4.0);
    ui.label(format!(
        "going {} · maybe {} · can't go {}",
        event.going.len(),
        event.maybe.len(),
        event.cant_go.len()
    ));
    for (label, answers) in [
        ("Going", &event.going),
        ("Maybe", &event.maybe),
        ("Can't go", &event.cant_go),
    ] {
        if !answers.is_empty() {
            let names: Vec<_> = answers.iter().map(|a| a.name.as_str()).collect();
            ui.label(RichText::new(format!("{label}: {}", names.join(", "))).color(p.dim));
        }
    }
    if !open {
        return;
    }
    let chip = |ui: &mut egui::Ui, label: &str, on: bool, enabled: bool| {
        let colour = if on { p.accent } else { p.text };
        let button = egui::Button::new(RichText::new(label).color(colour))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::new(1.0, if on { p.accent } else { p.line }))
            .selected(on);
        ui.add_enabled(enabled, button).raised().clicked()
    };
    let row = Layout::left_to_right(Align::Center).with_main_wrap(true);
    ui.add_space(4.0);
    ui.with_layout(row, |ui| {
        for (label, answer) in [("Going", 1), ("Maybe", 2), ("Can't go", 3)] {
            let on = event.own_answer == answer;
            if chip(ui, label, on, event.active) {
                *act = Some(Act::Rsvp(n, if on { 0 } else { answer }));
            }
        }
    });
    if !event.cancelled {
        ui.add_space(2.0);
        ui.label(RichText::new("Remind me").color(p.dim));
        ui.with_layout(row, |ui| {
            for (label, offset) in [
                ("At start", 0),
                ("15 min before", 900),
                ("1 hour before", 3600),
            ] {
                // Pressed again, the reminder goes.
                if chip(ui, label, event.reminder == Some(offset), true) {
                    *act = Some(Act::EventRemind(n, offset));
                }
            }
        });
    }
    if mine {
        ui.add_space(2.0);
        ui.separator();
        ui.with_layout(row, |ui| {
            if ui.button("Change time").raised().clicked() {
                *act = Some(Act::ChangeEvent(n));
            }
            if !event.cancelled && ui.button("Cancel event").raised().clicked() {
                *act = Some(Act::CancelEvent(n));
            }
        });
    }
}

/// One poll option as a single clickable row `w` wide: a square that is
/// filled when chosen, the text, the count, and a thin share line below.
/// True when clicked.
fn poll_option(
    ui: &mut egui::Ui,
    p: &Pal,
    font: &egui::FontId,
    w: f32,
    option: &termchat_engine::data::PollOption,
    voters: usize,
    active: bool,
) -> bool {
    const BOX: f32 = 10.0;
    const GAP: f32 = 8.0;
    let count = option.voters.len();
    let galley = ui.painter().layout(
        option.text.clone(),
        font.clone(),
        p.text,
        (w - BOX - 2.0 * GAP - 24.0).max(40.0),
    );
    let h = galley.size().y + 10.0;
    let sense = if active {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, h), sense);
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::CheckBox, active, option.selected, &option.text)
    });
    let painter = ui.painter();
    if active && resp.hovered() {
        painter.rect_filled(rect, 2.0, p.accent.gamma_multiply(0.12));
    }
    let mid = rect.top() + galley.size().y / 2.0 + 2.0;
    let square = egui::Rect::from_center_size(
        egui::pos2(rect.left() + BOX / 2.0 + 1.0, mid),
        egui::vec2(BOX, BOX),
    );
    painter.rect_stroke(
        square,
        0.0,
        Stroke::new(1.0, p.accent),
        egui::StrokeKind::Inside,
    );
    if option.selected {
        painter.rect_filled(square.shrink(2.5), 0.0, p.accent);
    }
    painter.galley(
        egui::pos2(square.right() + GAP, rect.top() + 2.0),
        galley,
        p.text,
    );
    painter.text(
        egui::pos2(rect.right(), mid),
        Align2::RIGHT_CENTER,
        count.to_string(),
        font.clone(),
        p.dim,
    );
    let line = egui::Rect::from_min_size(
        egui::pos2(rect.left(), rect.bottom() - 3.0),
        egui::vec2(w, 2.0),
    );
    painter.rect_filled(line, 0.0, p.line);
    let share = count as f32 / voters.max(1) as f32;
    painter.rect_filled(
        egui::Rect::from_min_size(line.min, egui::vec2(w * share, 2.0)),
        0.0,
        p.accent,
    );
    resp.clicked()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // tests only
    use super::*;
    use termchat_engine::engine::now;

    #[test]
    fn every_theme_name_resolves_and_unknown_is_the_first() {
        assert_eq!(
            Pal::named("termchat").accent,
            Color32::from_rgb(0xc3, 0xe6, 0x6e)
        );
        assert_eq!(Pal::named("nope").bg, Pal::named(themes::THEMES[0].0).bg);
        // H11: a look keeps the theme's colours, except 2000s with its own.
        assert_eq!(Pal::new("nord", "plain").bg, Pal::named("nord").bg);
        assert_eq!(Pal::new("nope", "nope").look, Look::Synth);
        let classic = Pal::new("nord", "2000s");
        assert_eq!(
            (classic.look, classic.bg),
            (Look::Classic, Color32::from_rgb(0xd4, 0xd0, 0xc8))
        );
        assert_eq!(classic.round(4), 0);
    }

    /// ADR-074: each channel keeps its own draft, new content goes to the
    /// open channel, and the former view takes no text.
    #[test]
    fn a_channel_keeps_its_draft_and_takes_new_content() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _rt = rt.enter();
        let dir =
            std::env::temp_dir().join(format!("termchat-gui-channels-{}", std::process::id()));
        let setup = termchat_engine::Setup {
            relay_url: "ws://127.0.0.1:9/",
            onion_url: None,
            tor: false,
            nickname: "me",
            password: "correct horse battery staple violin",
        };
        let mut engine = Engine::setup(&dir.join("state"), &setup).unwrap();
        engine.create_group("team").unwrap();
        let dev = engine.create_group_channel(0, "dev").unwrap();
        let mut chat = Chat::new(engine);
        chat.select_group(0);
        assert_eq!(chat.write_channel(0), Ok(GENERAL_CHANNEL));
        chat.input = "for general".into();
        chat.switch_feed(GroupFeed::Channel(dev));
        assert_eq!(chat.input, "");
        assert_eq!(chat.write_channel(0), Ok(dev));
        chat.input = "for dev".into();
        chat.switch_feed(GroupFeed::default());
        assert_eq!(chat.input, "for general");
        chat.switch_feed(GroupFeed::Channel(dev));
        assert_eq!(chat.input, "for dev");
        chat.engine.remove_group_channel(0, dev).unwrap();
        chat.switch_feed(GroupFeed::Former);
        assert_eq!(chat.input, "");
        assert!(
            chat.write_channel(0).is_err(),
            "former channels take nothing"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn closing_a_thread_keeps_what_was_typed() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _rt = rt.enter();
        let dir = std::env::temp_dir().join(format!("termchat-gui-thread-{}", std::process::id()));
        let setup = termchat_engine::Setup {
            relay_url: "ws://127.0.0.1:9/",
            onion_url: None,
            tor: false,
            nickname: "me",
            password: "correct horse battery staple violin",
        };
        let mut engine = Engine::setup(&dir.join("state"), &setup).unwrap();
        engine.create_group("team").unwrap();
        engine.send_group(0, "root").unwrap();
        engine.reply_group(0, 0, "answer").unwrap();
        let mut chat = Chat::new(engine);
        chat.select_group(0);
        chat.refresh_threads(true);
        chat.act(Open::Group(0), Act::OpenThread(0));
        assert!(chat.thread.is_some());
        chat.input = "half typed".into();
        chat.act(Open::Group(0), Act::OpenThread(0));
        assert!(chat.thread.is_none(), "a second Open thread closes it");
        assert_eq!(chat.input, "half typed");
        chat.act(Open::Group(0), Act::Reply(0));
        assert!(
            chat.thread.is_some(),
            "an answer in a group opens the thread"
        );
        chat.thread = None;
        // A row gone on its timer sends no event: the index follows anyway.
        chat.refresh_threads(false);
        assert!(chat.threads.as_ref().is_some_and(|t| !t.is_empty()));
        chat.engine.data.groups[0].messages.remove(0);
        chat.refresh_threads(false);
        assert!(chat.threads.as_ref().is_some_and(|t| t.is_empty()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_search_hit_opens_its_thread_and_marks_the_target() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _rt = rt.enter();
        let dir = std::env::temp_dir().join(format!("termchat-gui-search-{}", std::process::id()));
        let setup = termchat_engine::Setup {
            relay_url: "ws://127.0.0.1:9/",
            onion_url: None,
            tor: false,
            nickname: "me",
            password: "correct horse battery staple violin",
        };
        let mut engine = Engine::setup(&dir.join("state"), &setup).unwrap();
        engine.create_group("team").unwrap();
        engine.send_group(0, "root").unwrap();
        engine.reply_group(0, 0, "answer needle").unwrap();
        let hits = engine.search_all("needle", 50);
        assert_eq!(hits.len(), 1);
        let hit = hits[0].clone();
        let mut chat = Chat::new(engine);
        assert!(chat.open_search_hit(&hit));
        let group = &chat.engine.data.groups[0];
        assert_eq!(chat.group, Some(group.id));
        assert_eq!(chat.thread, Some(MsgKey::of(&group.messages[0])));
        assert_eq!(chat.pin_jump, Some((hit.key, false)));
        assert_eq!(chat.jump_highlight.map(|(key, _)| key), Some(hit.key));
        chat.engine.data.groups[0].messages[hit.row].deleted = true;
        assert!(!chat.open_search_hit(&hit), "a gone hit is not substituted");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every text the frame drew.
    fn texts(out: &egui::FullOutput) -> String {
        fn walk(s: &egui::Shape, acc: &mut String) {
            match s {
                egui::Shape::Text(t) => {
                    acc.push_str(t.galley.text());
                    acc.push('\n');
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, acc)),
                _ => {}
            }
        }
        let mut acc = String::new();
        for c in &out.shapes {
            walk(&c.shape, &mut acc);
        }
        acc
    }

    /// The whole window, headless: list, header, bubbles, card, status bar.
    #[test]
    fn unlocked_window_draws_a_chat() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _rt = rt.enter();
        let dir = std::env::temp_dir().join(format!("termchat-gui-{}", std::process::id()));
        let setup = termchat_engine::Setup {
            // Nothing listens there: the engine keeps trying, offline.
            relay_url: "ws://127.0.0.1:9/",
            onion_url: None,
            tor: false,
            nickname: "me",
            password: "correct horse battery staple violin",
        };
        let mut engine = Engine::setup(&dir.join("state"), &setup).unwrap();
        let msg = |mine, text: &str, status| termchat_engine::data::Msg {
            mine,
            text: text.into(),
            at: now(),
            expires_at: None,
            status,
            file: None,
            unfetched: false,
            poll: None,
            event: None,
            once: None,
            ..Default::default()
        };
        engine.data.push_person(Contact {
            key: [1; 32],
            petname: Some("Alice Smith".into()),
            unread: 2,
            // A contact with a queue: one without would need a new invite (ADR-023).
            theirs: Some(termchat_engine::data::Addr {
                relay_url: "ws://127.0.0.1:9/".into(),
                onion_url: None,
                send_id: [3; 16],
            }),
            understands: termchat_core::proto::UNDERSTANDS,
            messages: vec![
                {
                    let mut m = msg(
                        false,
                        "hi there **жирный** [сайт](https://example.org)",
                        Status::Received,
                    );
                    m.id = Some(7);
                    m.their_reaction = Some(1);
                    m
                },
                {
                    // ADR-025: an answer, edited, with our reaction.
                    let mut m = msg(true, "hello", Status::Sent);
                    m.id = Some(8);
                    m.reply_to = Some(Ref {
                        id: 7,
                        theirs: true,
                    });
                    m.edited = true;
                    m.my_reaction = Some(6);
                    m
                },
                {
                    let mut m = msg(false, "gone", Status::Received);
                    m.id = Some(9);
                    m.wipe();
                    m
                },
                msg(false, "request accepted", Status::System),
                {
                    let mut m = msg(false, "notes.txt", Status::Received);
                    m.file = Some(termchat_engine::data::FileMsg {
                        name: "notes.txt".into(),
                        size: 5,
                        done: 1,
                        data: Some(b"hello".to_vec()),
                        id: 0,
                        large: None,
                        picture: false,
                    });
                    m
                },
            ],
            ..Contact::default()
        });
        let mut chat = Chat::new(engine);
        let mut settings = Settings::default();
        let (ctx, pal) = (egui::Context::default(), Pal::named("termchat"));
        Pal::fonts(&ctx);
        pal.apply(&ctx);
        let frame = |chat: &mut Chat, settings: &mut Settings| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                chat.ui(ui, &pal, settings);
            });
            // No GPU here to take the font atlas.
            out.textures_delta.clear();
            out
        };
        let shown = texts(&frame(&mut chat, &mut settings));
        assert!(shown.contains("Pick a contact"), "{shown}");
        // ADR-046: Notes has its own row, apart from the contacts.
        assert!(
            shown.contains("Contacts  1") && shown.contains("NOT VERIFIED"),
            "{shown}"
        );
        assert!(
            shown.contains("Notes") && shown.contains("ONLY ON YOUR DEVICES"),
            "{shown}"
        );

        // A note goes once you leave the chat; one for a link under way stays.
        chat.status = "their app knows no second devices yet".into();
        chat.select([1; 32]);
        assert!(chat.status.is_empty());
        chat.status = MAKING_IDENTITY.into();
        chat.select([1; 32]);
        assert_eq!(chat.status, MAKING_IDENTITY);
        // And goes by itself after a while.
        chat.status = "invite copied".into();
        chat.step(true, false, false);
        chat.status_seen.1 -= NOTE_FOR;
        chat.step(true, false, false);
        assert!(chat.status.is_empty());
        chat.status.clear();
        // As after an update: this version's notes are not read yet.
        chat.engine.data.news_seen.clear();
        chat.alert([1; 32], false, false, false);
        chat.engine.data.contacts[0].unread = 2;
        assert!(chat.step(false, false, true).is_none());
        assert_eq!(chat.unread(), 2, "a hidden chat still has unread messages");
        assert!(chat.step(true, false, false).is_none());
        assert_eq!(
            chat.engine.data.contacts[0].unread, 0,
            "an open chat is read"
        );
        frame(&mut chat, &mut settings);
        let shown = texts(&frame(&mut chat, &mut settings));
        for want in [
            "ENCRYPTED · NOT VERIFIED",
            "hi there",
            "hello",
            "request accepted",
            "notes.txt",
            "Save",
            "new in this version",
            "· edited",
            "message deleted",
        ] {
            assert!(shown.contains(want), "{want} missing in:\n{shown}");
        }
        assert!(shown.contains("new message · Alice Smith"), "the card");
        assert!(shown.contains("connecting"), "the status bar");
        let rendered = "hi there жирный сайт <https://example.org>";
        assert_eq!(shown.matches(rendered).count(), 2, "{shown}");
        let source = "hi there **жирный** [сайт](https://example.org)";
        settings.show_formatting = false;
        let shown = texts(&frame(&mut chat, &mut settings));
        assert!(
            shown.contains(source) && !shown.contains(rendered),
            "{shown}"
        );
        settings.show_formatting = true;
        chat.search = Some("hi there".into());
        let shown = texts(&frame(&mut chat, &mut settings));
        assert!(
            shown.contains(source) && !shown.contains(rendered),
            "{shown}"
        );
        chat.search = Some("notes".into());
        let shown = texts(&frame(&mut chat, &mut settings));
        assert!(shown.contains("notes.txt"), "{shown}");
        chat.search = Some("5 B".into());
        let shown = texts(&frame(&mut chat, &mut settings));
        assert!(
            !shown.contains("notes.txt · 5 B") && shown.contains("Nothing found."),
            "{shown}"
        );
        chat.search = None;
        let alice = chat.engine.index(&[1; 32]).unwrap();
        chat.act(Open::Chat(alice), Act::Reply(0));
        let shown = texts(&frame(&mut chat, &mut settings));
        assert!(shown.contains("Answering: hi there"), "{shown}");
        // Icons are sprites, never an emoji or a stand-in glyph.
        for glyph in ['📌', '📄', '↳', '⚠', '✓', '●', '○', '×', '•'] {
            assert!(!shown.contains(glyph), "{glyph} in:\n{shown}");
        }

        // No relay here, so no invite queue: an invite made by hand to draw.
        let invite = termchat_core::proto::Invite {
            version: termchat_core::proto::INVITE_VERSION,
            relay_url: "wss://relay.example.org/".into(),
            onion_url: None,
            identity: chat.engine.core().identity(),
            queue: [1; 16],
            code: [2; 16],
        }
        .encode();
        let key = |n: usize| MsgKey::of(&chat.engine.data.contacts[alice].messages[n]);
        let forward_key = key(0);
        let dialogs = [
            (Dialog::Verify, "Safety number"),
            (Dialog::Rename(String::new()), "Rename"),
            (Dialog::Icon, "Icon"),
            (Dialog::Delete, "Delete the contact"),
            (Dialog::DeleteMessage(key(1)), "Delete the message"),
            (
                Dialog::Forward {
                    key: key(0),
                    confirm_ai: None,
                },
                "Forward to",
            ),
            (Dialog::Export, "Export this chat"),
            (Dialog::Report("x".into()), "Report to the relay operator"),
            (Dialog::Settings(0), "Settings"),
            (Dialog::Settings(3), "Wipe everything"),
            (Dialog::backup(), "Back up your identity"),
            (Dialog::add(), "Add a contact"),
            (
                Dialog::Invite {
                    text: invite,
                    kind: crate::dialog::Share::Once,
                },
                "YOUR FINGERPRINT",
            ),
            (Dialog::Notice("all good".into()), "all good"),
            (Dialog::save_file(0), "Save a file"),
            (
                Dialog::SendFile {
                    path: String::new(),
                    error: String::new(),
                },
                "Send a file",
            ),
            (Dialog::Password(Default::default()), "Change password"),
            (Dialog::Duress(Default::default()), "Duress password"),
            (
                Dialog::Bridges {
                    text: Default::default(),
                    error: String::new(),
                },
                "none: Tor connects directly",
            ),
            (
                Dialog::Wipe {
                    typed: String::new(),
                    error: String::new(),
                },
                "Type WIPE or MOVED",
            ),
            (Dialog::WipeAnyway("offline".into()), "Wipe without telling"),
            // The newest heading: older ones may be scrolled out of sight.
            (Dialog::News, env!("CARGO_PKG_VERSION")),
        ];
        for (d, want) in dialogs {
            chat.dialog = Some(d);
            frame(&mut chat, &mut settings);
            let shown = texts(&frame(&mut chat, &mut settings));
            assert!(shown.contains(want), "{want} missing in:\n{shown}");
            assert!(chat.dialog.is_some(), "{want}: stays open until answered");
        }

        chat.dialog = None;
        let ai = chat
            .engine
            .add_ai("http://127.0.0.1:11434/v1", "test-model")
            .unwrap();
        let ai_key = chat.engine.data.contacts[ai].key;
        chat.select(ai_key);
        frame(&mut chat, &mut settings);
        let shown = texts(&frame(&mut chat, &mut settings));
        for want in [
            "AI · NOT END-TO-END ENCRYPTED · 127.0.0.1",
            "Message to the AI",
        ] {
            assert!(
                shown.contains(want),
                "{want} missing in:
{shown}"
            );
        }
        assert!(!shown.contains("ENCRYPTED · VERIFIED"), "{shown}");
        chat.dialog = Some(Dialog::Settings(4));
        // The AI list scrolls: its size settles over a few frames.
        frame(&mut chat, &mut settings);
        frame(&mut chat, &mut settings);
        let shown = texts(&frame(&mut chat, &mut settings));
        for want in [
            "AI contact enabled",
            "Model: test-model",
            "API key: not stored",
            "Replace API key",
            "Clear memory",
            "Delete AI contact",
        ] {
            assert!(
                shown.contains(want),
                "{want} missing in:
{shown}"
            );
        }
        chat.select([1; 32]);
        chat.dialog = Some(Dialog::Forward {
            key: forward_key,
            confirm_ai: Some(ai),
        });
        frame(&mut chat, &mut settings);
        let shown = texts(&frame(&mut chat, &mut settings));
        for want in [
            "sent to the model provider",
            "A disappearing local copy is still plain text at the provider.",
            "Press Enter again",
        ] {
            if want != "Press Enter again" {
                assert!(
                    shown.contains(want),
                    "{want} missing in:
{shown}"
                );
            }
        }

        // ADR-027: a group in the list, its history with authors and
        // counted reactions, and its dialogs.
        chat.dialog = None;
        let g = chat.engine.create_group("team").unwrap();
        chat.select_group(g);
        let me = chat.engine.me();
        let group = &mut chat.engine.data.groups[g];
        let mut said = msg(true, "group hello", Status::Sent);
        said.id = Some(7);
        said.author = Some(me);
        let said_key = MsgKey::of(&said);
        group.messages.push(said);
        group.set_reaction(7, me, Some(1));
        let shown = texts(&frame(&mut chat, &mut settings));
        for want in ["Groups  1", "team", "SETTING UP…", "group hello"] {
            assert!(shown.contains(want), "{want} missing in:\n{shown}");
        }
        assert!(!shown.contains("#general"));
        let dev = chat.engine.create_group_channel(g, "dev").unwrap();
        chat.engine.data.groups[g].add_channel_unread(dev);
        let shown = texts(&frame(&mut chat, &mut settings));
        assert!(
            shown.contains("#general") && shown.contains("#dev\n1"),
            "{shown}"
        );
        let out = frame(&mut chat, &mut settings);
        let x = |label: &str| {
            out.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == label => Some(t.pos.x),
                _ => None,
            })
        };
        // Channels sit on the left under the group, like nested files.
        let (channel, name) = (x("#dev").unwrap(), x("team").unwrap());
        assert!(channel < name, "#dev at {channel}, team at {name}");
        let mut click = |chat: &mut Chat, label: &str| {
            let out = frame(chat, &mut settings);
            let pos = out
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == label => {
                        Some(t.pos + egui::vec2(3., 4.))
                    }
                    _ => None,
                })
                .unwrap();
            for pressed in [true, false] {
                let events = vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ];
                let _ = ctx.run_ui(
                    egui::RawInput {
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        chat.ui(ui, &pal, &mut settings);
                    },
                );
            }
        };
        click(&mut chat, "#dev");
        assert_eq!(chat.feed, GroupFeed::Channel(dev));
        click(&mut chat, "team");
        assert!(!texts(&frame(&mut chat, &mut settings)).contains("#general"));
        let dialogs = [
            (
                Dialog::NewGroup {
                    name: String::new(),
                    error: String::new(),
                },
                "New group",
            ),
            (Dialog::Members, "team · members"),
            (Dialog::InviteToGroup(String::new()), "Invite to the group"),
            (Dialog::RemoveMember([1; 32]), "Remove from the group"),
            (
                Dialog::Admin(crate::dialog::AdminChange::Make, [1; 32]),
                "Make an admin",
            ),
            (
                Dialog::Admin(crate::dialog::AdminChange::HandOver(false), [1; 32]),
                "Hand the group over",
            ),
            (Dialog::LeaveGroup, "Leave the group"),
            (Dialog::ClearHistory, "Clear the history"),
            (Dialog::DeletePicked, "Delete the selected"),
            (Dialog::DeleteMessage(said_key), "Delete it for everyone"),
        ];
        for (d, want) in dialogs {
            chat.dialog = Some(d);
            frame(&mut chat, &mut settings);
            let shown = texts(&frame(&mut chat, &mut settings));
            assert!(shown.contains(want), "{want} missing in:\n{shown}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ADR-068: hidden without the setting; theirs after the security mark,
    /// ours in the status bar, the form drawn.
    #[test]
    fn the_window_shows_statuses_only_with_the_setting() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _rt = rt.enter();
        let dir = std::env::temp_dir().join(format!("termchat-gui-status-{}", std::process::id()));
        let setup = termchat_engine::Setup {
            relay_url: "ws://127.0.0.1:9/",
            onion_url: None,
            tor: false,
            nickname: "me",
            password: "correct horse battery staple violin",
        };
        let mut engine = Engine::setup(&dir.join("state"), &setup).unwrap();
        engine.data.push_person(Contact {
            key: [1; 32],
            petname: Some("Alice".into()),
            verified: true,
            // A contact with a queue: one without would need a new invite.
            theirs: Some(termchat_engine::data::Addr {
                relay_url: "ws://127.0.0.1:9/".into(),
                onion_url: None,
                send_id: [3; 16],
            }),
            status: Some(termchat_engine::data::StatusWrite {
                seq: 1,
                device: [9; 32],
                dnd: true,
                text: Some("away".into()),
                until: None,
            }),
            ..Contact::default()
        });
        let mut chat = Chat::new(engine);
        let mut settings = Settings::default();
        let (ctx, pal) = (egui::Context::default(), Pal::named("termchat"));
        Pal::fonts(&ctx);
        pal.apply(&ctx);
        let frame = |chat: &mut Chat, settings: &mut Settings| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                chat.ui(ui, &pal, settings);
            });
            out.textures_delta.clear();
            out
        };

        // Off: nothing of it anywhere, though a write is stored.
        frame(&mut chat, &mut settings);
        let shown = texts(&frame(&mut chat, &mut settings));
        assert!(shown.contains("Alice"), "the list itself is drawn: {shown}");
        assert!(
            !shown.contains("set status") && !shown.contains("AWAY"),
            "{shown}"
        );

        chat.engine.set_status_enabled(true);
        chat.engine.set_my_status(true, Some("busy"), None).unwrap();
        chat.select([1; 32]);
        frame(&mut chat, &mut settings);
        let shown = texts(&frame(&mut chat, &mut settings));
        assert!(
            shown.contains("ENCRYPTED · VERIFIED · DO NOT DISTURB · AWAY"),
            "{shown}"
        );
        assert!(shown.contains("do not disturb · busy"), "{shown}");
        chat.dialog = Some(Dialog::set_status(&chat.engine));
        frame(&mut chat, &mut settings);
        let shown = texts(&frame(&mut chat, &mut settings));
        for want in ["Set status", "Do not disturb", "No end", "busy"] {
            assert!(
                shown.contains(want),
                "{want} missing in:
{shown}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn a_search_hit_in_another_channel_keeps_its_thread() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _rt = rt.enter();
        let dir = std::env::temp_dir().join(format!(
            "termchat-gui-search-channel-{}",
            std::process::id()
        ));
        let setup = termchat_engine::Setup {
            relay_url: "ws://127.0.0.1:9/",
            onion_url: None,
            tor: false,
            nickname: "me",
            password: "correct horse battery staple violin",
        };
        let mut engine = Engine::setup(&dir.join("state"), &setup).unwrap();
        engine.create_group("team").unwrap();
        engine.send_group(0, "root").unwrap();
        engine.reply_group(0, 0, "answer needle").unwrap();
        let dev = engine.create_group_channel(0, "dev").unwrap();
        for msg in &mut engine.data.groups[0].messages {
            msg.channel = dev;
        }
        let hits = engine.search_all("needle", 50);
        assert_eq!(hits.len(), 1);
        let hit = hits[0].clone();
        let mut chat = Chat::new(engine);
        assert!(chat.open_search_hit(&hit));
        assert_eq!(chat.feed, GroupFeed::Channel(dev));
        let group = &chat.engine.data.groups[0];
        assert_eq!(chat.group, Some(group.id));
        assert_eq!(chat.thread, Some(MsgKey::of(&group.messages[0])));
        assert_eq!(chat.pin_jump, Some((hit.key, false)));
        assert_eq!(chat.jump_highlight.map(|(key, _)| key), Some(hit.key));
        chat.engine.data.groups[0].messages[hit.row].deleted = true;
        assert!(!chat.open_search_hit(&hit), "a gone hit is not substituted");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
