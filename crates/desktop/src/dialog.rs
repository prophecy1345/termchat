//! Windows over the chat: contacts, invites, the safety number, settings,
//! backup (ADR-018). The engine does the work; these only ask and show.

use crate::synth::Raised;
use eframe::egui::{self, RichText};
use termchat_core::{fingerprint, safety_number};
use termchat_engine::engine::{
    AiFilePreview, GroupFeed, Hit, clean_text, find_reminded, later_label, later_text, news,
};
use termchat_engine::icons::Icon;
use termchat_engine::settings::{LOCK_CHOICES, Settings};
use termchat_engine::{data, themes};
use zeroize::Zeroizing;

use crate::chat::{Chat, Pal};

/// A message acted on from a dialog went meanwhile (it expired, or was deleted).
const GONE: &str = "the message is gone";
/// ADR-071: the first page of hits every client shows.
const SEARCH_ALL_LIMIT: usize = 50;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Share {
    /// Works once.
    Once,
    /// Reusable until renewed.
    Public,
    /// Works once, from a new identity of its own (ADR-014).
    Incognito,
}

/// Shown after "The same" until the other screen agrees too.
pub(crate) const LINK_CONFIRMED: &str = "confirmed: linking finishes when the other screen agrees";

pub enum Dialog {
    Notice(String),
    /// ADR-077: a secret for the open contact to open once, typed masked.
    SendOnce {
        text: zeroize::Zeroizing<String>,
        error: String,
    },
    /// ADR-077: their secret, opened; gone when this closes.
    ShowOnce(zeroize::Zeroizing<String>),
    /// ADR-082: SSH keys from a verified contact (`from`) or Notes (empty).
    SshKey {
        from: String,
        keys: Vec<termchat_engine::ssh::SshKey>,
        at: usize,
        plan: Result<termchat_engine::ssh::Change, String>,
    },
    NewPoll {
        group: [u8; 16],
        question: String,
        options: Vec<String>,
        multi: bool,
        error: String,
    },
    PollVoters {
        group: [u8; 16],
        author: Option<[u8; 32]>,
        id: u64,
    },
    NewEvent {
        group: [u8; 16],
        title: String,
        start: String,
        minutes: String,
        place: String,
        target: Option<(Option<[u8; 32]>, u64)>,
        error: String,
    },
    /// Cmd+K: go to the chat or group whose name holds the query; `focus`
    /// until the field has taken the keyboard once.
    Jump {
        query: String,
        focus: bool,
    },
    /// ADR-071: search all visible history; `hits` are the snapshot of
    /// `snapshot`, discarded with the dialog.
    SearchAll {
        query: String,
        focus: bool,
        snapshot: String,
        hits: Vec<Hit>,
        error: String,
    },
    /// Cmd+/: the keyboard shortcuts.
    Keys,
    Add {
        invite: String,
        incognito: bool,
        error: String,
    },
    Invite {
        text: String,
        kind: Share,
    },
    /// The nickname for a new incognito identity.
    Incognito {
        nickname: String,
        error: String,
    },
    Verify,
    Rename(String),
    /// The local icon of the open chat or group, in place of its letter.
    Icon,
    Delete,
    /// Delete our message of the open chat for both sides (ADR-025)?
    /// By key: rows move while the dialog is open.
    DeleteMessage(data::MsgKey),
    /// ADR-042, amendment 5: a moderator removes this group message.
    ModerateMessage(data::MsgKey),
    /// ADR-042, amendment 5: mute this member, or lift their timeout.
    MuteMember([u8; 32]),
    MentionLabels([u8; 32], String),
    /// ADR-078: the group's live join code, with copy and revoke.
    GroupCode,
    /// ADR-078: a pasted group code awaiting the nickname and consent.
    JoinGroup {
        code: String,
        nickname: String,
        error: String,
    },
    /// ADR-078: the user's own words about a group member, before sending.
    ReportMember {
        who: [u8; 32],
        text: String,
        error: String,
    },
    Forward {
        key: data::MsgKey,
        confirm_ai: Option<usize>,
    },
    AiFile {
        preview: AiFilePreview,
        contact: usize,
        instruction: String,
        uses_composer: bool,
    },
    AiConfig {
        index: Option<usize>,
        base_url: String,
        model: String,
        key: Zeroizing<String>,
        error: String,
    },
    AiKey {
        index: usize,
        key: Zeroizing<String>,
        error: String,
    },
    DeleteAi(usize),
    /// The open chat or group as a plain text file, after a warning.
    Export,
    /// The exact text that would be disclosed to the relay operator.
    Report(String),
    /// Settings, on tab `SETTINGS_TABS[n]`.
    Settings(u8),
    ForwardPack {
        hash: [u8; 64],
    },
    Backup {
        path: String,
        password: Zeroizing<String>,
        again: Zeroizing<String>,
        duress: Zeroizing<String>,
        duress_again: Zeroizing<String>,
        error: String,
    },
    /// A document to send from a path (ADR-017).
    SendFile {
        path: String,
        error: String,
    },
    /// Received document `id` of the open chat: by id, as rows move when
    /// older messages expire (audit 2026-11-25, finding 3).
    SaveFile {
        id: u32,
        folder: String,
        error: String,
    },
    Password(Passwords),
    Duress(Passwords),
    /// Bridge lines to paste; they replace the current ones (ADR-015).
    Bridges {
        text: Zeroizing<String>,
        error: String,
    },
    Wipe {
        typed: String,
        error: String,
    },
    /// The wipe is waiting for the relay (ADR-009).
    Leaving,
    /// The relay cannot be told; the reason.
    WipeAnyway(String),
    News,
    /// ADR-027: a new group's name.
    NewGroup {
        name: String,
        error: String,
    },
    /// The open group's members.
    Members,
    /// ADR-074: the open group's channels; `name` is a new channel's name,
    /// `editing` a channel being renamed.
    Channels {
        name: String,
        admins_only: bool,
        editing: Option<([u8; 16], String, bool)>,
    },
    /// ADR-074: remove this channel for everyone?
    DeleteChannel([u8; 16]),
    /// ADR-074 I16: a channel's slow mode in seconds and its speakers.
    ChannelRules {
        channel: [u8; 16],
        slow: u16,
        speakers: Vec<termchat_core::proto::Ed25519Key>,
    },
    /// ADR-067: our own nickname and icon in the open group.
    GroupProfile {
        nickname: String,
        icon: Option<u8>,
        error: String,
    },
    /// ADR-068: our own status; `end` indexes the choices of `status_ends`.
    SetStatus {
        text: String,
        dnd: bool,
        end: usize,
        error: String,
    },
    /// ADR-065: the open group's local moderation log.
    ModLog,
    /// ADR-069: the open group's emoji pack; what the last action said.
    GroupPack(String),
    /// Contacts the admin can invite to the open group; why the last failed.
    InviteToGroup(String),
    /// Remove this member from the open group?
    RemoveMember([u8; 32]),
    /// ADR-042: a change of admins in the open group, to confirm.
    Admin(AdminChange, [u8; 32]),
    /// Leave the open group?
    LeaveGroup,
    /// Clear the open chat's or group's history on this device?
    ClearHistory,
    /// Delete the picked messages on this device?
    DeletePicked,
    /// What waits in the open chat or group: reminders and sends later.
    Reminders,
    /// ADR-045: introduce the open contact to another.
    Introduce,
    /// ADR-028: this device's link code, for the main device.
    LinkCode(String),
    /// Our devices.
    Devices,
    /// A new device's link code being pasted.
    AddDevice {
        code: String,
        error: String,
    },
    /// The fingerprint to compare on both screens, for own device `i`.
    Link(usize),
    /// Remove this device?
    RemoveDevice([u8; 32]),
    /// A device's new label, seen only by our own devices.
    RenameDevice {
        key: [u8; 32],
        label: String,
        error: String,
    },
}

/// The current password, a new one and its repeat.
#[derive(Default)]
pub struct Passwords {
    current: Zeroizing<String>,
    new: Zeroizing<String>,
    again: Zeroizing<String>,
    error: String,
}

impl Dialog {
    /// ADR-082: key `at` with what adding it would do to its file now.
    pub(crate) fn ssh_key(
        from: String,
        keys: Vec<termchat_engine::ssh::SshKey>,
        at: usize,
    ) -> Self {
        let plan = keys.get(at).map_or_else(|| Err("no key".into()), ssh_plan);
        Dialog::SshKey {
            from,
            keys,
            at,
            plan,
        }
    }

    /// The form for a new AI contact, empty.
    pub(crate) fn new_ai() -> Self {
        Dialog::AiConfig {
            index: None,
            base_url: String::new(),
            model: String::new(),
            key: Zeroizing::default(),
            error: String::new(),
        }
    }

    /// ADR-071: an empty all-chat search.
    pub(crate) fn search_all() -> Self {
        Self::SearchAll {
            query: String::new(),
            focus: true,
            snapshot: String::new(),
            hits: Vec::new(),
            error: String::new(),
        }
    }

    /// ADR-068: the form filled with what is set now.
    pub fn set_status(engine: &termchat_engine::Engine) -> Self {
        let now = engine.my_status();
        let ends = status_ends(engine);
        let end = now
            .and_then(|w| w.until)
            .map(|until| {
                let t = termchat_engine::engine::now();
                ends.iter()
                    .position(|(_, d)| d.is_some_and(|d| t + d == until))
                    .unwrap_or(0)
            })
            .unwrap_or(0);
        Self::SetStatus {
            text: now.and_then(|w| w.text.clone()).unwrap_or_default(),
            dnd: now.is_some_and(|w| w.dnd),
            end,
            error: String::new(),
        }
    }

    pub fn add() -> Self {
        Self::Add {
            invite: String::new(),
            incognito: false,
            error: String::new(),
        }
    }

    pub fn save_file(id: u32) -> Self {
        Self::SaveFile {
            id,
            folder: "~/Downloads".into(),
            error: String::new(),
        }
    }

    pub fn channels() -> Self {
        Self::Channels {
            admins_only: false,
            name: String::new(),
            editing: None,
        }
    }

    pub fn backup() -> Self {
        Self::Backup {
            path: String::new(),
            password: Zeroizing::default(),
            again: Zeroizing::default(),
            duress: Zeroizing::default(),
            duress_again: Zeroizing::default(),
            error: String::new(),
        }
    }
}

impl Chat {
    /// Shows the open dialog, if any. Esc or a click outside closes it.
    pub fn dialogs(&mut self, ctx: &egui::Context, p: &Pal, s: &mut Settings) {
        let Some(mut d) = self.dialog.take() else {
            return;
        };
        let mut keep = true;
        let r = egui::Modal::new(egui::Id::unique("dialog")).show(ctx, |ui| {
            ui.set_width(480.0);
            keep = self.body(ui, p, s, &mut d);
        });
        // A body may have opened the next dialog in place of this one.
        if keep && !r.should_close() && self.dialog.is_none() {
            self.dialog = Some(d);
        } else if let Dialog::AiFile { preview, .. } = d {
            self.engine.cancel_ai_file(preview.token);
        }
    }

    /// One dialog's content. False: close it.
    fn body(&mut self, ui: &mut egui::Ui, p: &Pal, s: &mut Settings, d: &mut Dialog) -> bool {
        let open = self.open.and_then(|k| self.engine.index(&k));
        match d {
            Dialog::ForwardPack { hash } => {
                ui.heading("Forward emoji pack");
                ui.label("It goes as an ordinary end-to-end encrypted document.");
                let mut target = None;
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        for i in 0..self.engine.data.people() {
                            let c = &self.engine.data.contacts[i];
                            if !c.ai && ui.button(self.engine.name(c)).raised().clicked() {
                                target = Some(Ok(i));
                            }
                        }
                        for (g, group) in self.engine.data.groups.iter().enumerate() {
                            if ui
                                .button(format!("# {}", termchat_engine::clean(group.name())))
                                .raised()
                                .clicked()
                            {
                                target = Some(Err(g));
                            }
                        }
                    });
                let Some(target) = target else {
                    return !close_button(ui);
                };
                let sent = match target {
                    Ok(i) => self.engine.forward_emoji_pack(hash, i),
                    Err(g) => self.engine.forward_emoji_pack_group(hash, g),
                };
                self.status = match sent {
                    Ok(()) => "emoji pack forwarded".into(),
                    Err(e) => e,
                };
                false
            }
            Dialog::NewPoll {
                group,
                question,
                options,
                multi,
                error,
            } => {
                let Some(g) = self.engine.group_index(group) else {
                    return false;
                };
                ui.heading("New poll");
                ui.label("Group members can see who voted.");
                ui.label("Question");
                ui.add(egui::TextEdit::singleline(question).desired_width(f32::INFINITY));
                egui::ScrollArea::vertical()
                    .max_height(240.0)
                    .show(ui, |ui| {
                        for (i, option) in options.iter_mut().enumerate() {
                            ui.label(format!("Option {}", i + 1));
                            ui.add(egui::TextEdit::singleline(option).desired_width(f32::INFINITY));
                        }
                    });
                if options.len() < termchat_core::proto::MAX_POLL_OPTIONS
                    && ui.button("Add option").raised().clicked()
                {
                    options.push(String::new());
                }
                ui.checkbox(multi, "Multiple answers");
                error_line(ui, p, error);
                let (go, stay) = buttons(ui, p, "Create poll");
                if go {
                    let options = options
                        .iter()
                        .map(|opt| opt.trim())
                        .filter(|opt| !opt.is_empty())
                        .map(str::to_owned)
                        .collect();
                    let made = self.write_channel(g).and_then(|channel| {
                        self.engine
                            .poll_in_channel(g, channel, question, options, *multi)
                    });
                    match made {
                        Ok(_) => return false,
                        Err(e) => *error = e,
                    }
                }
                stay
            }
            Dialog::NewEvent {
                group,
                title,
                start,
                minutes,
                place,
                target,
                error,
            } => {
                let Some(g) = self.engine.group_index(group) else {
                    return false;
                };
                ui.heading(if target.is_some() {
                    "Change time"
                } else {
                    "New event"
                });
                ui.label("Time is local on this device, or marked UTC.");
                if target.is_none() {
                    ui.label("Title");
                    ui.add(egui::TextEdit::singleline(title).desired_width(f32::INFINITY));
                }
                ui.label("Start (YYYY-MM-DD HH:MM)");
                ui.add(egui::TextEdit::singleline(start).desired_width(f32::INFINITY));
                ui.label("Duration in minutes, optional");
                ui.add(egui::TextEdit::singleline(minutes).desired_width(f32::INFINITY));
                if target.is_none() {
                    ui.label("Place, optional");
                    ui.add(egui::TextEdit::singleline(place).desired_width(f32::INFINITY));
                }
                error_line(ui, p, error);
                let label = if target.is_some() {
                    "Change time"
                } else {
                    "Create event"
                };
                let (go, stay) = buttons(ui, p, label);
                if go {
                    let parsed = termchat_engine::engine::event_time::parse_event_time(start);
                    let minutes = minutes.trim();
                    let duration = if minutes.is_empty() {
                        Some(None)
                    } else {
                        minutes
                            .parse::<u64>()
                            .ok()
                            .filter(|m| *m <= 43_200)
                            .map(|m| Some((m * 60) as u32))
                    };
                    let result = match (parsed, duration) {
                        (Err(e), _) => Err(e),
                        (_, None) => Err("duration is minutes, at most 30 days".into()),
                        (Ok(at), Some(duration)) => match *target {
                            Some((author, id)) => {
                                let Some(row) =
                                    self.engine.data.groups[g].messages.iter().position(|m| {
                                        m.id == Some(id) && m.author == author && m.event.is_some()
                                    })
                                else {
                                    return false;
                                };
                                self.engine.change_event(g, row, at, duration)
                            }
                            None => self.write_channel(g).and_then(|channel| {
                                self.engine
                                    .event_in_channel(
                                        g,
                                        channel,
                                        title,
                                        at,
                                        duration,
                                        (!place.trim().is_empty())
                                            .then(|| place.trim().to_string()),
                                    )
                                    .map(|_| ())
                            }),
                        },
                    };
                    match result {
                        Ok(()) => return false,
                        Err(e) => *error = e,
                    }
                }
                stay
            }
            Dialog::PollVoters { group, author, id } => {
                let poll = self.engine.group_index(group).and_then(|g| {
                    let row = self.engine.data.groups[g].messages.iter().position(|msg| {
                        msg.id == Some(*id) && msg.author == *author && msg.poll.is_some()
                    })?;
                    self.engine.group_poll(g, row)
                });
                ui.heading("Voters");
                if let Some(poll) = poll {
                    // Each option beside its voters, names in their chat colours.
                    egui::ScrollArea::vertical()
                        .max_height(360.0)
                        .show(ui, |ui| {
                            egui::Grid::new("poll voters")
                                .num_columns(2)
                                .spacing([24.0, 10.0])
                                .striped(true)
                                .show(ui, |ui| {
                                    for option in poll.options {
                                        let count = option.voters.len();
                                        ui.label(
                                            RichText::new(format!("{}  {count}", option.text))
                                                .strong()
                                                .color(p.accent),
                                        );
                                        ui.vertical(|ui| {
                                            if option.voters.is_empty() {
                                                ui.label(RichText::new("no votes").color(p.dim));
                                            }
                                            for (name, key) in
                                                option.voters.iter().zip(&option.keys)
                                            {
                                                let colour = p.slots
                                                    [termchat_engine::themes::name_slot(key)];
                                                ui.label(RichText::new(name).color(colour));
                                            }
                                        });
                                        ui.end_row();
                                    }
                                });
                        });
                } else {
                    ui.label("This poll is gone.");
                }
                !close_button(ui)
            }
            Dialog::Notice(text) => {
                ui.label(text.as_str());
                !actions(ui, |ui| ui.button("OK").raised().clicked())
            }
            Dialog::SendOnce { text, error } => {
                let Some(i) = open else {
                    return false;
                };
                ui.heading("Send once");
                ui.label("They can open it once. Up to 1024 bytes.");
                let field = ui.add(
                    egui::TextEdit::singleline(&mut **text)
                        .password(true)
                        .desired_width(f32::INFINITY),
                );
                if !field.has_focus() && text.is_empty() {
                    field.request_focus();
                }
                ui.label(
                    RichText::new("Your chat keeps only \"Secret sent\" once the relay has it.")
                        .color(p.dim),
                );
                error_line(ui, p, error);
                let (go, stay) = buttons(ui, p, "Send");
                if go {
                    match self.engine.send_once(i, text) {
                        Ok(()) => return false,
                        Err(e) => *error = e,
                    }
                }
                stay
            }
            Dialog::SshKey {
                from,
                keys,
                at,
                plan,
            } => {
                use termchat_engine::ssh::{Change, File};
                let Some(k) = keys.get(*at) else {
                    return false;
                };
                let file = k.file().name();
                ui.heading("SSH key");
                ui.label(match from.as_str() {
                    "" => "From your Notes.".to_string(),
                    name => format!("From {name}, a verified contact."),
                });
                if keys.len() > 1 {
                    ui.label(
                        RichText::new(format!("Key {} of {}", *at + 1, keys.len())).color(p.dim),
                    );
                }
                ui.add(
                    egui::Label::new(RichText::new(k.line()).monospace())
                        .wrap()
                        .selectable(true),
                );
                ui.label(RichText::new(k.fingerprint()).monospace());
                let mut go = false;
                let stay = match plan {
                    Ok(Change::Append(_)) => {
                        ui.label(format!("Adds this line to ~/.ssh/{file}."));
                        if k.file() == File::AuthorizedKeys {
                            ui.label(
                                "This lets whoever holds the private key log in to this account.",
                            );
                        }
                        let (add, stay) = buttons(ui, p, "Add");
                        go = add;
                        stay
                    }
                    Ok(Change::Replace { old, .. }) => {
                        ui.label(RichText::new("The host key changed. If you did not expect this, someone may be in the middle.").color(p.danger));
                        for fp in old.iter() {
                            ui.label(RichText::new(format!("Old: {fp}")).monospace());
                        }
                        ui.label(format!("Replace puts the new line in ~/.ssh/{file} instead. Hashed lines stay: ssh-keygen -R HOST removes them."));
                        ui.add_space(10.0);
                        actions(ui, |ui| {
                            let cancel =
                                crate::synth::button(ui, p, "Cancel", egui::vec2(110.0, 32.0))
                                    .clicked();
                            go = ui
                                .add(egui::Button::new("Replace").min_size(egui::vec2(100.0, 32.0)))
                                .raised()
                                .clicked();
                            !cancel
                        })
                    }
                    Ok(Change::Already) => {
                        ui.label(format!("Already in ~/.ssh/{file}."));
                        !actions(ui, |ui| ui.button("Close").raised().clicked())
                    }
                    Err(e) => {
                        ui.label(e.as_str());
                        !actions(ui, |ui| ui.button("Close").raised().clicked())
                    }
                };
                if keys.len() > 1 && ui.button("Next key").raised().clicked() {
                    *at = (*at + 1) % keys.len();
                    *plan = keys.get(*at).map_or_else(|| Err("no key".into()), ssh_plan);
                    return true;
                }
                if go {
                    // Read again: write only what the dialog showed.
                    let shown = plan.as_ref().ok().map(std::mem::discriminant);
                    self.status = match ssh_plan(k) {
                        Ok(fresh) if Some(std::mem::discriminant(&fresh)) == shown => {
                            let dir = termchat_engine::ssh::ssh_dir().unwrap_or_default();
                            match termchat_engine::ssh::write(&dir, k.file(), &fresh) {
                                Ok(()) => format!("added to ~/.ssh/{file}"),
                                Err(e) => e,
                            }
                        }
                        Ok(_) => format!("~/.ssh/{file} changed meanwhile: open the key again"),
                        Err(e) => e,
                    };
                    return false;
                }
                stay
            }
            Dialog::ShowOnce(text) => {
                ui.heading("Secret");
                // From the contact: shown as plain text, selectable.
                let shown = zeroize::Zeroizing::new(clean_text(text));
                ui.add(
                    egui::Label::new(RichText::new(shown.as_str()).monospace()).selectable(true),
                );
                ui.label(RichText::new("It cannot be opened again.").color(p.dim));
                !actions(ui, |ui| ui.button("Close").raised().clicked())
            }
            Dialog::Jump { query, focus } => {
                ui.heading("Go to a chat");
                let field = ui.add(
                    egui::TextEdit::singleline(query)
                        .hint_text("Part of a name")
                        .desired_width(f32::INFINITY),
                );
                // Once: asked every frame, egui drops what is typed.
                if std::mem::take(focus) {
                    field.request_focus();
                }
                let q = query.trim().to_lowercase();
                let hit = |name: &str| q.is_empty() || name.to_lowercase().contains(&q);
                let mut found: Vec<(String, Result<[u8; 32], usize>)> = Vec::new();
                for c in self.engine.data.contacts.iter().filter(|c| !c.own) {
                    let name = self.engine.name(c);
                    if hit(&name) {
                        found.push((name, Ok(c.key)));
                    }
                }
                for (g, group) in self.engine.data.groups.iter().enumerate() {
                    let name = termchat_engine::clean(group.name());
                    if hit(&name) {
                        found.push((format!("# {name}"), Err(g)));
                    }
                }
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                let mut pick = enter.then(|| found.first().map(|(_, t)| *t)).flatten();
                if found.is_empty() {
                    ui.label(RichText::new("nothing matches").color(p.dim));
                }
                for (name, target) in found.iter().take(12) {
                    if ui
                        .button(RichText::new(name).monospace())
                        .raised()
                        .raised()
                        .clicked()
                    {
                        pick = Some(*target);
                    }
                }
                match pick {
                    Some(Ok(key)) => {
                        self.select(key);
                        false
                    }
                    Some(Err(g)) => {
                        self.select_group(g);
                        false
                    }
                    None => !ui.input(|i| i.key_pressed(egui::Key::Escape)),
                }
            }
            Dialog::SearchAll {
                query,
                focus,
                snapshot,
                hits,
                error,
            } => {
                ui.heading("Search all chats");
                let field = ui.add(
                    egui::TextEdit::singleline(query)
                        .hint_text("Messages and document names")
                        .desired_width(f32::INFINITY),
                );
                // Once: asked every frame, egui drops what is typed.
                if std::mem::take(focus) {
                    field.request_focus();
                }
                if snapshot != query {
                    *hits = self.engine.search_all(query, SEARCH_ALL_LIMIT);
                    *snapshot = query.clone();
                    error.clear();
                }
                error_line(ui, p, error);
                if hits.len() == SEARCH_ALL_LIMIT {
                    ui.label(
                        RichText::new(format!(
                            "Only the first {SEARCH_ALL_LIMIT} newest hits are shown"
                        ))
                        .color(p.dim),
                    );
                } else if hits.is_empty() && !query.trim().is_empty() {
                    ui.label(RichText::new("nothing matches").color(p.dim));
                }
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                let mut pick = if enter { hits.first().cloned() } else { None };
                egui::ScrollArea::vertical()
                    .max_height(360.0)
                    .show(ui, |ui| {
                        for hit in hits.iter() {
                            let head = match &hit.author {
                                Some(author) => format!(
                                    "{} · {} · {}",
                                    hit.chat_name,
                                    author,
                                    termchat_engine::engine::utc_minute(hit.at)
                                ),
                                None => format!(
                                    "{} · {}",
                                    hit.chat_name,
                                    termchat_engine::engine::utc_minute(hit.at)
                                ),
                            };
                            let text = format!("{head}\n{}", hit.snippet);
                            if ui
                                .button(RichText::new(text).monospace())
                                .raised()
                                .raised()
                                .clicked()
                            {
                                pick = Some(hit.clone());
                            }
                        }
                    });
                if let Some(hit) = pick {
                    if self.open_search_hit(&hit) {
                        return false;
                    }
                    *error = GONE.into();
                }
                true
            }
            Dialog::Keys => {
                ui.heading("Keyboard shortcuts");
                let cmd = if cfg!(target_os = "macos") {
                    "Cmd"
                } else {
                    "Ctrl"
                };
                egui::Grid::new("keys")
                    .num_columns(2)
                    .spacing([16.0, 6.0])
                    .show(ui, |ui| {
                        for (keys, what) in [
                            (format!("{cmd}+K"), "go to a chat by name"),
                            (
                                format!("{cmd}+F"),
                                "search the open chat; with none open, search all chats",
                            ),
                            ("Enter".into(), "send"),
                            ("Shift+Enter".into(), "new line"),
                            ("Esc".into(), "cancel an answer, an edit or a search"),
                            ("Double-click".into(), "answer a message"),
                            ("Right-click".into(), "react, forward, edit, delete"),
                            ("F1".into(), "this list"),
                        ] {
                            ui.label(RichText::new(keys).monospace());
                            ui.label(what);
                            ui.end_row();
                        }
                    });
                !close_button(ui)
            }
            Dialog::Add {
                invite,
                incognito,
                error,
            } => {
                ui.heading("Add a contact");
                ui.label("Paste the invite they sent you.");
                ui.add(
                    egui::TextEdit::multiline(invite)
                        .desired_rows(3)
                        .desired_width(f32::INFINITY)
                        .font(egui::TextStyle::Monospace),
                );
                ui.checkbox(incognito, "Answer from a new incognito identity")
                    .on_hover_text("They will not see your main identity (ADR-014)");
                error_line(ui, p, error);
                let (go, stay) = buttons(ui, p, "Add");
                if go {
                    // ADR-078: a group code is not a contact invite; it joins a group.
                    if invite.trim().starts_with("termchat-group:") {
                        match termchat_core::proto::GroupCode::decode(invite) {
                            Ok(_) => {
                                self.dialog = Some(Dialog::JoinGroup {
                                    code: invite.trim().to_string(),
                                    nickname: String::new(),
                                    error: String::new(),
                                });
                                return false;
                            }
                            Err(_) => {
                                *error = "that group code does not parse".into();
                            }
                        }
                    } else {
                        match self.engine.add(invite.trim(), *incognito) {
                            Ok(i) => {
                                let key = self.engine.data.contacts[i].key;
                                self.select(key);
                                return false;
                            }
                            Err(e) => *error = e,
                        }
                    }
                }
                stay
            }
            Dialog::Invite { text, kind } => {
                let (title, about) = match kind {
                    Share::Once => ("Your invite", "Works once: send it to one friend."),
                    Share::Public => (
                        "Your public invite",
                        "Reusable: anyone with it can ask to add you.",
                    ),
                    Share::Incognito => (
                        "Your incognito invite",
                        "Works once, from a new identity used only with them.",
                    ),
                };
                ui.set_width(640.0);
                ui.heading(title);
                hint(ui, p, about);
                ui.add_space(12.0);
                ui.horizontal_top(|ui| {
                    crate::synth::qr(ui, text, 200.0);
                    ui.add_space(16.0);
                    ui.vertical(|ui| {
                        let width = ui.available_width();
                        egui::Frame::new()
                            .fill(p.bg)
                            .stroke(egui::Stroke::new(1.0, p.mauve.gamma_multiply(0.6)))
                            .corner_radius(p.round(4))
                            .inner_margin(12)
                            .show(ui, |ui| {
                                ui.set_width(width - 26.0);
                                let code = RichText::new(text.as_str())
                                    .monospace()
                                    .size(11.5)
                                    .color(p.accent);
                                ui.add(egui::Label::new(code).wrap());
                            });
                        ui.add_space(10.0);
                        if crate::synth::button(ui, p, "Copy invite", egui::vec2(width, 36.0))
                            .clicked()
                        {
                            ui.ctx().copy_text(text.clone());
                            self.status = "invite copied".into();
                        }
                        if *kind != Share::Incognito {
                            ui.add_space(10.0);
                            ui.label(
                                RichText::new("YOUR FINGERPRINT")
                                    .small()
                                    .strong()
                                    .color(p.dim),
                            );
                            ui.label(
                                RichText::new(fingerprint(&self.engine.me()))
                                    .monospace()
                                    .color(p.text),
                            );
                        }
                    });
                });
                hint(
                    ui,
                    p,
                    "Scan the code with termchat.app on a phone, or send the text.",
                );
                let mut keep = true;
                let mut next = None;
                match kind {
                    Share::Once => {
                        section(ui, p, "Other invites");
                        ui.columns(3, |cols| {
                            if wide(&mut cols[0], p, "Public invite") {
                                next = Some((self.engine.public_invite(false), Share::Public));
                            }
                            if wide(&mut cols[1], p, "Incognito invite") {
                                self.dialog = Some(Dialog::Incognito {
                                    nickname: String::new(),
                                    error: String::new(),
                                });
                            }
                            if wide(&mut cols[2], p, "Revoke unused invites") {
                                let n = self.engine.revoke_invites();
                                self.status = format!("{n} unused one-time invite(s) revoked");
                                keep = false;
                            }
                        });
                    }
                    Share::Public => {
                        section(ui, p, "Public invite");
                        if wide(ui, p, "Renew: the old public invite stops working") {
                            next = Some((self.engine.public_invite(true), Share::Public));
                            self.status = "new public invite: the old one no longer works".into();
                        }
                    }
                    Share::Incognito => {}
                }
                match next {
                    Some((Ok(t), k)) => {
                        *text = t;
                        *kind = k;
                    }
                    Some((Err(e), _)) => self.status = e,
                    None => {}
                }
                ui.add_space(14.0);
                keep &= !close_button(ui);
                keep
            }
            Dialog::Incognito { nickname, error } => {
                ui.heading("Incognito invite");
                ui.label("A new identity, used only with the person who takes this invite.");
                ui.label("Nickname they will see:");
                ui.text_edit_singleline(nickname);
                error_line(ui, p, error);
                let (go, stay) = buttons(ui, p, "Create");
                if go {
                    // The invite opens once its queue exists (ADR-023).
                    match self.engine.incognito_invite(nickname.trim()) {
                        Ok(()) => {
                            self.status = crate::chat::MAKING_IDENTITY.into();
                            return false;
                        }
                        Err(e) => *error = e,
                    }
                }
                stay
            }
            Dialog::Verify => {
                let Some(i) = open else { return false };
                let c = &self.engine.data.contacts[i];
                let name = self.engine.name(c);
                let number = safety_number(&self.engine.me_for(c), &c.key);
                let groups: Vec<&str> = number.split(' ').collect();
                ui.heading("Safety number");
                ui.label(format!("Compare with {name} in person or by phone."));
                ui.label("Same numbers on both screens = nobody is in the middle.");
                ui.add_space(6.0);
                for row in groups.chunks(4) {
                    ui.label(RichText::new(row.join(" ")).monospace().strong().size(16.0));
                }
                // ADR-037: their phone can scan this instead of reading the digits.
                if let Some(code) = self.engine.safety_code(i) {
                    ui.add_space(6.0);
                    ui.label("Or let their phone scan this code.");
                    crate::synth::qr(ui, &code, 180.0);
                }
                ui.add_space(6.0);
                let verified = c.verified;
                match verified {
                    true => ui.label(RichText::new("VERIFIED").color(p.accent)),
                    false => ui.label(RichText::new("not verified").color(p.warn)),
                };
                let flip = match verified {
                    true => "Mark as not verified",
                    false => "They match: mark verified",
                };
                let mut keep = true;
                actions(ui, |ui| {
                    keep = !close_clicked(ui);
                    if ui.button(flip).raised().clicked() {
                        self.engine.edit(i, |c| c.verified = !c.verified);
                    }
                });
                keep
            }
            Dialog::Rename(name) => {
                let Some(i) = open else { return false };
                ui.heading("Rename");
                ui.label("Only on this device; empty uses the name they chose.");
                ui.text_edit_singleline(name);
                let (go, stay) = buttons(ui, p, "Save");
                if go {
                    let name = name.trim();
                    let name = (!name.is_empty()).then(|| name.chars().take(64).collect());
                    self.engine.edit(i, |c| c.petname = name);
                    return false;
                }
                stay
            }
            Dialog::Icon => {
                let group = self.open_group();
                let now = match (group, open) {
                    (Some(g), _) => self.engine.data.groups[g].icon.clone(),
                    (None, Some(i)) => self.engine.data.contacts[i].icon.clone(),
                    (None, None) => return false,
                };
                ui.heading("Icon");
                ui.label("Only on this device: they never see it.");
                ui.add_space(8.0);
                let mut chosen = None;
                ui.horizontal_wrapped(|ui| {
                    if ui.selectable_label(now.is_none(), "Letter").clicked() {
                        chosen = Some(None);
                    }
                    for icon in termchat_engine::contact_icons::ALL {
                        if icon_tile(ui, p, icon, now.as_deref() == Some(icon.name())).clicked() {
                            chosen = Some(Some(icon.name().to_string()));
                        }
                    }
                });
                if let Some(icon) = chosen {
                    match (group, open) {
                        (Some(g), _) => {
                            self.engine.data.groups[g].icon = icon;
                            self.engine.persist();
                        }
                        (None, Some(i)) => self.engine.edit(i, |c| c.icon = icon),
                        (None, None) => {}
                    }
                    return false;
                }
                ui.add_space(8.0);
                !close_button(ui)
            }
            Dialog::Export => {
                let export = match self.open_group() {
                    Some(g) => self.engine.export_group(g),
                    None => open.and_then(|i| self.engine.export_chat(i)),
                };
                let Some((name, text)) = export else {
                    return false;
                };
                ui.heading("Export this chat");
                ui.label(
                    "The chat as a plain text file, with times in UTC. The file is not encrypted: \
                     anyone who can read it reads the chat, disappearing messages included. \
                     Delete it when you are done.",
                );
                let (go, stay) = buttons(ui, p, "Choose where");
                if !go {
                    return stay;
                }
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    self.status =
                        match termchat_engine::data::save_new(&dir, &name, text.as_bytes()) {
                            Ok(path) => format!(
                                "Exported to {}: not encrypted, delete it when done",
                                path.display()
                            ),
                            Err(e) => format!("cannot save: {e}"),
                        };
                }
                false
            }
            Dialog::AiFile {
                preview,
                contact,
                instruction,
                uses_composer,
            } => {
                ui.heading("Send file to AI");
                ui.label(format!("File: {}", preview.name));
                ui.label(format!(
                    "Type: {}",
                    if preview.image { "image" } else { "text" }
                ));
                ui.label(format!("Source size: {}", data::size_text(preview.size)));
                if let (Some(mime), Some(size)) = (&preview.output_mime, preview.output_size) {
                    ui.label(format!("Sent as: {mime}, {}", data::size_text(size as u32)));
                }
                let settings = self.engine.ai_settings_at(*contact);
                let base_url = settings.as_ref().map(|s| s.base_url.as_str()).unwrap_or("");
                let host = termchat_engine::Engine::validate_ai_endpoint(base_url)
                    .map(|e| e.host)
                    .unwrap_or_else(|_| base_url.into());
                let contact_name = self
                    .engine
                    .data
                    .contacts
                    .get(*contact)
                    .map(|c| self.engine.name(c))
                    .unwrap_or_default();
                ui.label(format!("To: {contact_name} at {host}"));
                ui.label(
                    RichText::new(
                        "The file goes to that provider in plaintext; no end-to-end encryption protects it there.",
                    )
                    .color(p.warn),
                );
                ui.label("No byte leaves this device before you confirm.");
                let token = preview.token;
                let (go, stay) = buttons(ui, p, "Send");
                if go {
                    match self.engine.send_ai_file(*contact, token, instruction) {
                        Ok(()) => {
                            if *uses_composer {
                                self.clear_composer();
                            }
                            self.status = "file sent to the AI provider".into();
                            return false;
                        }
                        Err(e) => {
                            self.status = e;
                            return false;
                        }
                    }
                }
                stay
            }
            Dialog::Forward { key, confirm_ai } => {
                let from = match self.open_group() {
                    Some(g) => &self.engine.data.groups[g].messages,
                    None => match open {
                        Some(i) => &self.engine.data.contacts[i].messages,
                        None => return false,
                    },
                };
                let found = key.row(from).and_then(|n| from.get(n));
                let Some(what) = found.and_then(|x| x.forwardable()) else {
                    return false;
                };
                let file = matches!(what, data::Forward::File(..));
                ui.heading("Forward to");
                ui.label("It goes as a new message of yours, with no mark of where it came from.");
                let mut to: Option<Result<usize, usize>> = None;
                let mut ai_file = None;
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        for i in 0..self.engine.data.people() {
                            let c = &self.engine.data.contacts[i];
                            let mut label = self.engine.name(c);
                            if c.ai {
                                label.push_str(" — sent to the model provider");
                            }
                            if ui.button(label).raised().clicked() {
                                if c.ai && file {
                                    match what {
                                        data::Forward::File(ref name, ref bytes) => {
                                            match self.engine.prepare_ai_file(
                                                i,
                                                name,
                                                bytes.clone(),
                                            ) {
                                                Ok(preview) => {
                                                    ai_file = Some(Dialog::AiFile {
                                                        preview,
                                                        contact: i,
                                                        instruction: String::new(),
                                                        uses_composer: false,
                                                    });
                                                }
                                                Err(e) => self.status = e,
                                            }
                                        }
                                        _ => self.status = GONE.into(),
                                    }
                                } else if c.ai {
                                    *confirm_ai = Some(i);
                                } else {
                                    to = Some(Ok(i));
                                }
                            }
                        }
                        for (g, group) in self.engine.data.groups.iter().enumerate() {
                            let label = format!("# {}", termchat_engine::clean(group.name()));
                            if ui.button(label).raised().clicked() {
                                to = Some(Err(g));
                            }
                        }
                    });
                if let Some(next) = ai_file {
                    self.dialog = Some(next);
                    return false;
                }
                if let Some(ai_index) = *confirm_ai {
                    let where_to = self
                        .engine
                        .ai_settings_at(ai_index)
                        .map(|s| s.base_url)
                        .unwrap_or_default();
                    let (first, second) = ai_notice(&where_to);
                    ui.add_space(8.0);
                    ui.label(RichText::new(first).color(p.warn));
                    ui.label(RichText::new(second).color(p.warn));
                    ui.label(
                        RichText::new(
                            "A disappearing local copy is still plain text at the provider.",
                        )
                        .color(p.warn),
                    );
                    actions(ui, |ui| {
                        if crate::synth::button(ui, p, "Forward", egui::vec2(110.0, 32.0)).clicked()
                        {
                            to = Some(Ok(ai_index));
                        }
                        if ui.button("Back").raised().clicked() {
                            *confirm_ai = None;
                        }
                    });
                }
                ui.add_space(10.0);
                let stay = !actions(ui, |ui| ui.button("Cancel").raised().clicked());
                let sent = match to {
                    None => return stay,
                    Some(Ok(i)) => self.engine.forward(i, what),
                    Some(Err(g)) => self.engine.forward_group(g, what),
                };
                self.status = match sent {
                    Ok(()) => "forwarded".into(),
                    Err(e) => e,
                };
                false
            }
            Dialog::AiConfig {
                index,
                base_url,
                model,
                key,
                error,
            } => {
                ui.heading(match index.is_some() {
                    true => "Edit AI contact",
                    false => "AI contact",
                });
                ui.label(
                    "AI is not a person. Everything sent there goes to the provider at the base URL, without termchat end-to-end encryption.",
                );
                hint(
                    ui,
                    p,
                    "HTTPS is required except on this device's localhost. Use a key with the smallest spending limit the provider offers.",
                );
                if index.is_some() {
                    hint(
                        ui,
                        p,
                        "A new model or path keeps the key and memory. A new host or port is another provider: saving removes the stored key and clears memory. The provider may keep what was already sent.",
                    );
                }
                // A preset fills only the base URL of a new contact (ADR-059).
                if index.is_none() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Fill in:");
                        for (label, preset) in [
                            ("Ollama", termchat_engine::ai::Preset::Ollama),
                            ("OpenRouter", termchat_engine::ai::Preset::OpenRouter),
                            ("Gemini", termchat_engine::ai::Preset::Gemini),
                        ] {
                            if ui.button(label).raised().clicked() {
                                *base_url = preset.base_url().into();
                            }
                        }
                    });
                }
                egui::Grid::new("ai-config").num_columns(2).show(ui, |ui| {
                    ui.label("Base URL");
                    ui.text_edit_singleline(base_url);
                    ui.end_row();
                    ui.label("Model");
                    ui.text_edit_singleline(model);
                    ui.end_row();
                    if index.is_none() {
                        ui.label("API key (optional)");
                        ui.add(egui::TextEdit::singleline(&mut **key).password(true));
                        ui.end_row();
                    }
                });
                error_line(ui, p, error);
                let (go, stay) = buttons(ui, p, "Save");
                if go {
                    let saved = match *index {
                        Some(i) => self.engine.edit_ai(i, base_url, model).map(|_| i),
                        None => self.engine.add_ai(base_url, model),
                    };
                    match saved {
                        Ok(i) => {
                            let mut failed = None;
                            if index.is_none()
                                && !key.trim().is_empty()
                                && let Err(e) =
                                    self.engine.replace_ai_key_at(i, (**key).to_string())
                            {
                                failed = Some(e);
                            }
                            if let Some(e) = failed {
                                *error = e;
                            } else {
                                self.select(self.engine.data.contacts[i].key);
                                self.status =
                                    "AI contact saved; it is not end-to-end encrypted".into();
                                return false;
                            }
                        }
                        Err(e) => *error = e,
                    }
                }
                stay
            }
            Dialog::AiKey { index, key, error } => {
                ui.heading("AI API key");
                ui.label(
                    "The key is stored only inside the encrypted state on this device. It is never shown whole again, never backed up and never synced.",
                );
                ui.add(egui::TextEdit::singleline(&mut **key).password(true));
                error_line(ui, p, error);
                let (go, stay) = buttons(ui, p, "Replace");
                if go {
                    match self.engine.replace_ai_key_at(*index, (**key).to_string()) {
                        Ok(()) => {
                            self.status = "API key replaced".into();
                            return false;
                        }
                        Err(e) => *error = e,
                    }
                }
                stay
            }
            Dialog::DeleteAi(index) => {
                ui.heading("Delete AI contact");
                ui.label(
                    "Deletes the pseudo-contact, its local history, settings and the stored key from this device.",
                );
                hint(
                    ui,
                    p,
                    "The provider may keep what was already sent according to its own policy.",
                );
                let (go, stay) = buttons(ui, p, "Delete");
                if go {
                    match self.engine.delete_ai_at(*index) {
                        Ok(()) => {
                            self.open = None;
                            self.status = "AI contact deleted".into();
                            return false;
                        }
                        Err(e) => self.status = e,
                    }
                }
                stay
            }
            Dialog::ModerateMessage(m) => {
                let Some(g) = self.open_group() else {
                    return false;
                };
                ui.heading("Delete the message");
                ui.label("Delete it for everyone in the group? Apps that accept the removal wipe it and show who removed it; a copy or screenshot someone made stays.");
                let (go, stay) = buttons(ui, p, "Delete for everyone");
                if go {
                    let n = m.row(&self.engine.data.groups[g].messages);
                    let done = n.ok_or_else(|| GONE.to_string());
                    if let Err(e) = done.and_then(|n| self.engine.mod_delete_message(g, n)) {
                        self.status = e;
                    }
                    return false;
                }
                stay
            }
            Dialog::MentionLabels(who, input) => {
                let Some(g) = self.open_group() else {
                    return false;
                };
                ui.heading("Mention labels");
                ui.label(
                    self.engine.data.groups[g]
                        .display_name_of(who)
                        .unwrap_or_default(),
                );
                ui.label("Separate labels with commas. Leave empty to clear.");
                ui.text_edit_singleline(input);
                if ui.button("Save").raised().clicked() {
                    match self.engine.set_member_labels(g, who, input) {
                        Ok(()) => return false,
                        Err(e) => self.status = e,
                    }
                }
                !ui.button("Cancel").raised().clicked()
            }
            Dialog::MuteMember(who) => {
                let Some(g) = self.open_group() else {
                    return false;
                };
                let name = self.engine.data.groups[g]
                    .display_name_of(who)
                    .unwrap_or_default();
                ui.set_width(560.0);
                ui.heading("Mute a member");
                ui.add_space(6.0);
                ui.label(format!(
                    "Mute {name} for a bounded time? Their app stops offering the input, and apps hide what they write during the timeout. A modified client can still write: this is a cooperative timeout, not a ban."
                ));
                let active = self.engine.data.groups[g]
                    .mute_of(who)
                    .and_then(|write| write.until)
                    .filter(|end| *end > termchat_engine::engine::now());
                if let Some(end) = active {
                    ui.add_space(6.0);
                    ui.label(format!(
                        "Muted until {} UTC now.",
                        termchat_engine::engine::utc_minute(end)
                    ));
                }
                ui.add_space(10.0);
                let mut choice = None;
                let mut unmute = false;
                let close = actions(ui, |ui| {
                    let close = close_clicked(ui);
                    for (label, seconds) in [
                        ("1 hour", termchat_core::proto::MUTE_HOUR),
                        ("1 day", termchat_core::proto::MUTE_DAY),
                        ("7 days", termchat_core::proto::MUTE_WEEK),
                    ] {
                        if ui.button(label).raised().clicked() {
                            choice = Some(seconds);
                        }
                    }
                    if active.is_some() && ui.button("Unmute").raised().clicked() {
                        unmute = true;
                    }
                    close
                });
                let done = match (choice, unmute) {
                    (Some(seconds), _) => Some(self.engine.mute_member(g, who, seconds)),
                    (None, true) => Some(self.engine.unmute_member(g, who)),
                    _ => None,
                };
                if let Some(done) = done {
                    if let Err(e) = done {
                        self.status = e;
                    }
                    return false;
                }
                !close
            }
            Dialog::DeleteMessage(m) if self.open_group().is_some() => {
                let Some(g) = self.open_group() else {
                    return false;
                };
                ui.heading("Delete the message");
                ui.label("Delete it for everyone in the group? Their apps remove it; a copy or screenshot someone made stays.");
                let (go, stay) = buttons(ui, p, "Delete");
                if go {
                    let n = m.row(&self.engine.data.groups[g].messages);
                    let done = n.ok_or_else(|| GONE.to_string());
                    if let Err(e) = done.and_then(|n| self.engine.delete_group_message(g, n)) {
                        self.status = e;
                    }
                    return false;
                }
                stay
            }
            Dialog::NewGroup { name, error } => {
                ui.set_width(560.0);
                ui.heading("New group");
                ui.add_space(8.0);
                ui.label("A small private group, by invitation only, up to 32 people.");
                ui.label("You are its admin: only you add and remove members.");
                ui.add_space(14.0);
                ui.label(RichText::new("NAME").small().strong().color(p.dim));
                ui.add_space(4.0);
                let field = ui.add(
                    egui::TextEdit::singleline(name)
                        .hint_text("Weekend trip")
                        .desired_width(f32::INFINITY)
                        .margin(egui::Margin::symmetric(10, 8))
                        .font(egui::TextStyle::Body),
                );
                if !field.has_focus() && name.is_empty() {
                    field.request_focus();
                }
                ui.add_space(4.0);
                hint(
                    ui,
                    p,
                    "Seen only by its members. Nobody can find the group.",
                );
                error_line(ui, p, error);
                ui.add_space(6.0);
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let (go, stay) = buttons(ui, p, "Create");
                if go || enter {
                    match self.engine.create_group(name.trim()) {
                        Ok(g) => {
                            self.select_group(g);
                            return false;
                        }
                        Err(e) => *error = e,
                    }
                }
                stay
            }
            Dialog::SetStatus {
                text,
                dnd,
                end,
                error,
            } => {
                ui.set_width(560.0);
                ui.heading("Set status");
                ui.add_space(6.0);
                ui.label(
                    "Shown to your contacts inside the encryption; it is not sent to incognito contacts or groups. It reaches each contact with the next message or within about ten minutes.",
                );
                ui.add_space(8.0);
                ui.checkbox(dnd, "Do not disturb: no sound or notification for anything");
                ui.add_space(4.0);
                let ends = status_ends(&self.engine);
                ui.horizontal(|ui| {
                    ui.label("End");
                    let shown = ends.get(*end).map_or("No end", |(l, _)| l.as_str());
                    egui::ComboBox::from_id_salt("status-end")
                        .selected_text(shown)
                        .show_ui(ui, |ui| {
                            for (n, (label, _)) in ends.iter().enumerate() {
                                ui.selectable_value(end, n, label);
                            }
                        });
                });
                ui.add_space(4.0);
                ui.label("Text");
                ui.add(
                    egui::TextEdit::singleline(text)
                        .char_limit(termchat_core::proto::MAX_STATUS_CHARS)
                        .font(egui::TextStyle::Monospace),
                );
                if !error.is_empty() {
                    ui.add_space(4.0);
                    ui.label(RichText::new(error.as_str()).color(p.danger));
                }
                ui.add_space(8.0);
                let (save, keep) = buttons(ui, p, "Save");
                if save {
                    let until = ends
                        .get(*end)
                        .and_then(|(_, d)| d.map(|d| termchat_engine::engine::now() + d));
                    let line = text.trim();
                    let line = (!line.is_empty()).then_some(line);
                    match self.engine.set_my_status(*dnd, line, until) {
                        Ok(()) => return false,
                        Err(e) => *error = e,
                    }
                }
                if ui.button("Clear the status").raised().clicked() {
                    match self.engine.clear_my_status() {
                        Ok(()) => return false,
                        Err(e) => *error = e,
                    }
                }
                keep
            }
            Dialog::GroupProfile {
                nickname,
                icon,
                error,
            } => {
                let Some(g) = self.open_group() else {
                    return false;
                };
                ui.set_width(560.0);
                ui.heading("Your group profile");
                ui.add_space(6.0);
                ui.label(
                    "Your name and icon in this group only, for everyone in it. An empty nickname is your roster nickname; the letter is no icon.",
                );
                ui.add_space(8.0);
                ui.label("Nickname");
                ui.add(
                    egui::TextEdit::singleline(nickname)
                        .char_limit(64)
                        .font(egui::TextStyle::Monospace),
                );
                ui.add_space(8.0);
                ui.label("Icon");
                let mut picked = None;
                ui.horizontal_wrapped(|ui| {
                    if ui.selectable_label(icon.is_none(), "Letter").clicked() {
                        picked = Some(None);
                    }
                    for (n, drawing) in termchat_engine::contact_icons::ALL.iter().enumerate() {
                        if icon_tile(ui, p, *drawing, *icon == Some(n as u8)).clicked() {
                            picked = Some(Some(n as u8));
                        }
                    }
                });
                if let Some(choice) = picked {
                    *icon = choice;
                }
                if !error.is_empty() {
                    ui.add_space(4.0);
                    ui.label(RichText::new(error.as_str()).color(p.danger));
                }
                ui.add_space(8.0);
                let (save, stay) = buttons(ui, p, "Save");
                if save {
                    let name = nickname.trim();
                    let nickname =
                        (!name.is_empty()).then(|| name.chars().take(64).collect::<String>());
                    match self.engine.set_group_profile(g, nickname, *icon) {
                        Ok(()) => return false,
                        Err(e) => *error = e,
                    }
                }
                stay
            }
            Dialog::GroupCode => {
                let Some(g) = self.open_group() else {
                    return false;
                };
                ui.heading("Group join code");
                ui.label(
                    "One join per code. Whoever pastes it enters without a contact; you do not confirm. \
                     It dies in a day, on a move and when you leave or lose the main admin role.",
                );
                ui.add_space(8.0);
                match self.engine.group_join_code(g) {
                    Some((code, until)) => {
                        let left = until.saturating_sub(termchat_engine::engine::now()) / 3600;
                        let width = ui.available_width();
                        egui::Frame::new()
                            .fill(p.bg)
                            .stroke(egui::Stroke::new(1.0, p.mauve.gamma_multiply(0.6)))
                            .corner_radius(p.round(4))
                            .inner_margin(12)
                            .show(ui, |ui| {
                                ui.set_width(width - 26.0);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&code).monospace().size(11.5).color(p.accent),
                                    )
                                    .wrap(),
                                );
                            });
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(format!("dies in about {left} h"))
                                .small()
                                .color(p.dim),
                        );
                        ui.add_space(8.0);
                        let mut revoked = false;
                        let closed = actions(ui, |ui| {
                            if ui.button("Copy").raised().clicked() {
                                ui.ctx().copy_text(code.clone());
                                self.status = "group code copied".into();
                            }
                            if ui.button("Revoke").raised().clicked() {
                                self.engine.revoke_group_code(g);
                                self.status = "group code revoked".into();
                                revoked = true;
                            }
                            close_clicked(ui)
                        });
                        !revoked && !closed
                    }
                    None => {
                        ui.label("No live code.");
                        !close_button(ui)
                    }
                }
            }
            Dialog::JoinGroup {
                code,
                nickname,
                error,
            } => {
                ui.heading("Join with a code");
                ui.label(
                    "You do not know the group's name yet; it shows once you are in. \
                     Members will see your keys and the nickname below. Joining is consent.",
                );
                if let Ok(parsed) = termchat_core::proto::GroupCode::decode(code) {
                    ui.add_space(6.0);
                    ui.label(RichText::new("ISSUER'S FINGERPRINT").small().color(p.dim));
                    ui.label(
                        RichText::new(fingerprint(&parsed.identity.ed25519))
                            .monospace()
                            .color(p.text),
                    );
                }
                ui.add_space(8.0);
                ui.label("Your nickname in the group:");
                ui.text_edit_singleline(nickname);
                error_line(ui, p, error);
                let (go, stay) = buttons(ui, p, "Join group");
                if go {
                    if nickname.trim().is_empty() {
                        *error = "the group needs a nickname for you".into();
                    } else {
                        match self.engine.join_group_with_code(code, nickname.trim()) {
                            Ok(()) => {
                                self.status =
                                    "asking to join; the group appears when the answer arrives"
                                        .into();
                                return false;
                            }
                            Err(e) => *error = e,
                        }
                    }
                }
                stay
            }
            Dialog::ReportMember { who, text, error } => {
                let Some(g) = self.open_group() else {
                    return false;
                };
                let name = self.engine.data.groups[g]
                    .display_name_of(who)
                    .unwrap_or_else(|| "this member".into());
                ui.heading("Report to the relay operator");
                ui.label(
                    RichText::new(format!(
                        "In your own words: what did {name} do? The text goes to the operator of \
                         the relay hosting this group, who reads it. Nothing else is attached: no \
                         history, no keys, no names. They get blocked in your groups either way."
                    ))
                    .color(p.warn),
                );
                ui.add(
                    egui::TextEdit::multiline(text)
                        .desired_rows(4)
                        .desired_width(f32::INFINITY),
                );
                error_line(ui, p, error);
                let (go, stay) = buttons(ui, p, "Report and block");
                if go {
                    if text.trim().is_empty() {
                        *error = "type what happened first".into();
                    } else {
                        self.engine.report_in_group(g, *who, std::mem::take(text));
                        self.status = "reported to the relay; blocked in your groups".into();
                        return false;
                    }
                }
                stay
            }
            Dialog::Members => {
                let Some(g) = self.open_group() else {
                    return false;
                };
                let group = &self.engine.data.groups[g];
                let me = self.engine.me();
                let admins = group.admin_keys();
                let moderators = group.moderator_keys();
                let main = admins.first() == Some(&me) && group.is_admin();
                ui.set_width(560.0);
                ui.heading(format!(
                    "{} · members",
                    termchat_engine::clean(group.name())
                ));
                ui.add_space(6.0);
                ui.label("The admins added them. Compare safety numbers in person to be sure.");
                ui.add_space(12.0);
                let mut remove = None;
                let mut change = None;
                let mut mute = None;
                let mut labels = None;
                let mut block = None;
                let mut report = None;
                let mut code = false;
                for m in group.members() {
                    row(ui, p, |ui| {
                        // ADR-067: in a group the member's own profile icon is
                        // authoritative; `None` really is the letter, never a
                        // local contact icon.
                        let icon = group
                            .icon_of(&m.ed25519)
                            .and_then(termchat_engine::contact_icons::ContactIcon::at)
                            .map(|i| i.name());
                        let base = group.base_name_of(&m.ed25519).unwrap_or_default();
                        avatar_letter(ui, p, &base, icon);
                        ui.vertical(|ui| {
                            let mut name = group
                                .display_name_of(&m.ed25519)
                                .unwrap_or_else(|| "someone".into());
                            if m.ed25519 == me {
                                name.push_str(" (you)");
                            }
                            ui.label(RichText::new(name).monospace());
                            let fp = fingerprint(&m.ed25519);
                            let mut under = fp[..fp.len().min(11)].to_string();
                            match admins.iter().position(|k| *k == m.ed25519) {
                                Some(0) => under.push_str(" · MAIN ADMIN"),
                                Some(_) => under.push_str(" · ADMIN"),
                                None if moderators.contains(&m.ed25519) => {
                                    under.push_str(" · MODERATOR")
                                }
                                None => {}
                            }
                            if group
                                .mute_of(&m.ed25519)
                                .and_then(|write| write.until)
                                .is_some_and(|end| end > termchat_engine::engine::now())
                            {
                                under.push_str(" · MUTED");
                            }
                            if self.engine.blocked_in_group(&m.ed25519) {
                                under.push_str(" · BLOCKED");
                            }
                            ui.label(RichText::new(under).monospace().small().color(p.dim));
                            let names = group.labels_of(&m.ed25519).collect::<Vec<_>>();
                            if !names.is_empty() {
                                ui.label(format!("@{}", names.join(" @")));
                            }
                            if self.engine.can_edit_labels(g)
                                && ui.button("Mention labels").raised().clicked()
                            {
                                labels = Some(Dialog::MentionLabels(m.ed25519, names.join(", ")));
                            }
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            // Right to left: the last one stands first.
                            let helper = admins.iter().skip(1).any(|k| *k == m.ed25519);
                            if main && m.ed25519 != me {
                                if ui.button("Remove").raised().clicked() {
                                    remove = Some(m.ed25519);
                                }
                                if ui.button("Hand over").raised().clicked() {
                                    change = Some((AdminChange::HandOver(false), m.ed25519));
                                }
                                let (label, what) = if helper {
                                    ("Remove admin", AdminChange::Unmake)
                                } else {
                                    ("Make admin", AdminChange::Make)
                                };
                                if ui.button(label).raised().clicked() {
                                    change = Some((what, m.ed25519));
                                }
                                if !admins.contains(&m.ed25519) {
                                    let (label, what) = if moderators.contains(&m.ed25519) {
                                        ("Remove moderator", AdminChange::RemoveModerator)
                                    } else {
                                        ("Make moderator", AdminChange::MakeModerator)
                                    };
                                    if ui.button(label).raised().clicked() {
                                        change = Some((what, m.ed25519));
                                    }
                                }
                            }
                            if m.ed25519 != me
                                && self.engine.can_mute_member(g, &m.ed25519)
                                && ui.button("Mute").raised().clicked()
                            {
                                mute = Some(m.ed25519);
                            }
                            if m.ed25519 != me {
                                let blocked = self.engine.blocked_in_group(&m.ed25519);
                                let label = if blocked { "Unblock" } else { "Block" };
                                if ui.button(label).raised().clicked() {
                                    block = Some(m.ed25519);
                                }
                                if ui.button("Report").raised().clicked() {
                                    report = Some(m.ed25519);
                                }
                            }
                            if helper
                                && m.ed25519 == me
                                && ui.button("Step down").raised().clicked()
                            {
                                change = Some((AdminChange::StepDown, me));
                            }
                        });
                    });
                }
                ui.add_space(12.0);
                let mut invite = false;
                let close = actions(ui, |ui| {
                    let close = close_clicked(ui);
                    if group.is_admin() {
                        invite = crate::synth::button(
                            ui,
                            p,
                            "Invite a contact",
                            egui::vec2(170.0, 32.0),
                        )
                        .clicked();
                    }
                    if main && ui.button("Group code").raised().clicked() {
                        code = true;
                    }
                    close
                });
                if let Some(k) = remove {
                    self.dialog = Some(Dialog::RemoveMember(k));
                    return false;
                }
                if let Some((what, k)) = change {
                    self.dialog = Some(Dialog::Admin(what, k));
                    return false;
                }
                if labels.is_some() {
                    self.dialog = labels;
                    return false;
                }
                if let Some(k) = mute {
                    self.dialog = Some(Dialog::MuteMember(k));
                    return false;
                }
                if invite {
                    self.dialog = Some(Dialog::InviteToGroup(String::new()));
                    return false;
                }
                if let Some(k) = block {
                    let lifted = self.engine.blocked_in_group(&k);
                    self.engine.block_in_group(k, !lifted);
                }
                if let Some(who) = report {
                    self.dialog = Some(Dialog::ReportMember {
                        who,
                        text: String::new(),
                        error: String::new(),
                    });
                    return false;
                }
                if code {
                    let mut failed = None;
                    if self.engine.group_join_code(g).is_none()
                        && let Err(e) = self.engine.issue_group_code(g)
                    {
                        failed = Some(e);
                    }
                    match failed {
                        Some(e) => self.status = e,
                        None => {
                            self.dialog = Some(Dialog::GroupCode);
                            return false;
                        }
                    }
                }
                !close
            }
            Dialog::GroupPack(note) => {
                let Some(g) = self.open_group() else {
                    return false;
                };
                ui.set_width(560.0);
                ui.heading("Group emoji pack");
                ui.add_space(6.0);
                ui.label(
                    "Everyone in this group sees its sprites in this group. Nothing is added to your own packs unless you press Add to my packs.",
                );
                ui.add_space(8.0);
                let attached = self.engine.group_pack(g);
                match &attached {
                    Some(info) => {
                        ui.label(RichText::new(termchat_engine::clean(&info.name)).strong());
                        ui.label(format!(
                            "{} · version {} · {} sprites · {}",
                            termchat_engine::clean(&info.author),
                            info.version,
                            info.sprites,
                            info.short_hash
                        ));
                    }
                    None if self.engine.group_pack_not_kept(g) => {
                        ui.label(
                            "A pack was attached but is not shown here: too many group packs.",
                        );
                    }
                    None => {
                        ui.label("No pack is attached.");
                    }
                }
                let main = self.engine.group_pack_menu(g);
                let mut add = false;
                let mut remove = false;
                let mut attach = None;
                if attached.is_none() && main && self.engine.group_pack_not_kept(g) {
                    remove = ui.button("Remove").raised().clicked();
                }
                if attached.is_some() {
                    ui.add_space(8.0);
                    add = ui.button("Add to my packs").raised().clicked();
                    if main {
                        remove = ui.button("Remove").raised().clicked();
                    }
                }
                if main {
                    ui.add_space(10.0);
                    ui.label("Attach one of your packs");
                    for info in self.engine.emoji_packs().into_iter().filter(|i| i.valid) {
                        row(ui, p, |ui| {
                            ui.label(format!(
                                "{} v{} · {} sprites · {}",
                                termchat_engine::clean(&info.name),
                                info.version,
                                info.sprites,
                                info.short_hash
                            ));
                            if ui.button("Attach").raised().clicked() {
                                attach = Some(info.hash);
                            }
                        });
                    }
                }
                if let (true, Some(seen)) = (add, attached.as_ref().map(|a| a.hash)) {
                    *note = match self.engine.add_group_pack_to_mine(g, &seen) {
                        Ok((info, true)) => format!("Added {} to your packs.", info.name),
                        Ok((info, false)) => format!("{} is already in your packs.", info.name),
                        Err(e) => e,
                    };
                }
                if remove {
                    *note = match self.engine.detach_group_pack(g) {
                        Ok(()) => "Removed.".into(),
                        Err(e) => e,
                    };
                }
                if let Some(hash) = attach {
                    *note = match self.engine.attach_group_pack(g, &hash) {
                        Ok((0, _)) => "Attached.".into(),
                        Ok((n, _)) => {
                            format!("Attached. {n} members' apps are older and will see text.")
                        }
                        Err(e) => e,
                    };
                }
                if !note.is_empty() {
                    ui.add_space(6.0);
                    ui.label(note.as_str());
                }
                ui.add_space(12.0);
                !close_button(ui)
            }
            Dialog::ModLog => {
                let Some(g) = self.open_group() else {
                    return false;
                };
                ui.set_width(640.0);
                ui.heading("Moderation log");
                ui.add_space(6.0);
                ui.label("Times are when this device learned the action, shown in UTC.");
                ui.add_space(8.0);
                let rows = self.engine.group_modlog(g);
                if rows.is_empty() {
                    ui.label(
                        "No moderation actions are known yet. The log starts when this device joins the group and starts anew after Clear history or a rejoin.",
                    );
                } else {
                    egui::ScrollArea::vertical()
                        .max_height(430.0)
                        .show(ui, |ui| {
                            for row in rows {
                                let mut text = format!(
                                    "{} · {} · {}",
                                    termchat_engine::engine::utc_minute(row.at),
                                    row.actor,
                                    row.action
                                );
                                if let Some(subject) = row.subject {
                                    text.push_str(" · ");
                                    text.push_str(&subject);
                                }
                                let text = RichText::new(text).monospace();
                                ui.label(match row.uncertain {
                                    true => text.color(p.warn),
                                    false => text,
                                });
                                ui.add_space(4.0);
                            }
                        });
                }
                ui.add_space(12.0);
                !close_button(ui)
            }
            Dialog::InviteToGroup(error) => {
                let Some(g) = self.open_group() else {
                    return false;
                };
                ui.set_width(560.0);
                ui.heading("Invite to the group");
                ui.add_space(6.0);
                ui.label("Your own contacts only. They join from their chat with you.");
                ui.add_space(12.0);
                let rows = self.engine.invitable(g);
                if rows.is_empty() {
                    ui.label(RichText::new("No contact to invite.").color(p.dim));
                }
                let group = &self.engine.data.groups[g];
                let mut pick = None;
                for i in rows {
                    let c = &self.engine.data.contacts[i];
                    let invited = group.asking.contains(&c.key)
                        || group.invited.iter().any(|(k, _)| *k == c.key);
                    let name = self.engine.name(c);
                    row(ui, p, |ui| {
                        avatar_letter(ui, p, &name, c.icon.as_deref());
                        ui.label(RichText::new(&name).monospace());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if invited {
                                // Right to left: the mark sits before the word.
                                ui.label(RichText::new("Invited").color(p.accent));
                                crate::sprites::icon(ui, Icon::Check, 1.0, p.accent);
                                return;
                            }
                            let b = egui::Button::new("Invite").min_size(egui::vec2(100.0, 28.0));
                            if ui.add(b).raised().clicked() {
                                pick = Some(i);
                            }
                        });
                    });
                }
                if let Some(i) = pick {
                    *error = self.engine.invite_to_group(g, i).err().unwrap_or_default();
                }
                error_line(ui, p, error);
                ui.add_space(12.0);
                !close_button(ui)
            }
            Dialog::RemoveMember(who) => {
                let Some(g) = self.open_group() else {
                    return false;
                };
                let name = self.engine.data.groups[g]
                    .display_name_of(who)
                    .unwrap_or_default();
                ui.set_width(560.0);
                ui.heading("Remove from the group");
                ui.add_space(6.0);
                ui.label(format!("Remove {name} from the group?"));
                ui.label("The group moves to a new queue: they read nothing from now on.");
                let (go, stay) = buttons(ui, p, "Remove");
                if go {
                    if let Err(e) = self.engine.remove_from_group(g, who) {
                        self.status = e;
                    }
                    return false;
                }
                stay
            }
            Dialog::Admin(what, who) => {
                let Some(g) = self.open_group() else {
                    return false;
                };
                let name = self.engine.data.groups[g]
                    .display_name_of(who)
                    .unwrap_or_default();
                ui.set_width(560.0);
                let (title, text, go) = match what {
                    AdminChange::Make => (
                        "Make an admin",
                        format!(
                            "Make {name} an admin? They can invite their own contacts to the group. Only you remove people, set the timer and make admins. Choose someone you trust: an admin can also cut a member off at the relay."
                        ),
                        "Make admin",
                    ),
                    AdminChange::Unmake => (
                        "Remove an admin",
                        format!(
                            "Take the admin role from {name}? They stay a member. The group moves to a new queue, so the key they held opens nothing."
                        ),
                        "Remove admin",
                    ),
                    AdminChange::StepDown => (
                        "Step down",
                        "Stop being an admin? You stay a member; the main admin moves the group."
                            .to_string(),
                        "Step down",
                    ),
                    AdminChange::HandOver(_) => (
                        "Hand the group over",
                        format!(
                            "Make {name} the main admin? You can no longer remove people, set the timer or make admins. They move the group to a new queue."
                        ),
                        "Hand over",
                    ),
                    AdminChange::MakeModerator => (
                        "Make a moderator",
                        format!(
                            "Make {name} a moderator? They can remove ordinary members' messages and mute ordinary members. They cannot invite, remove members, pin, or act on admins and other moderators."
                        ),
                        "Make moderator",
                    ),
                    AdminChange::RemoveModerator => (
                        "Remove a moderator",
                        format!(
                            "Take the moderator role from {name}? They stay a member. Making them an admin or removing them from the group ends the role too."
                        ),
                        "Remove moderator",
                    ),
                };
                ui.heading(title);
                ui.add_space(6.0);
                ui.label(text);
                if let AdminChange::HandOver(leave) = what {
                    ui.add_space(6.0);
                    ui.checkbox(leave, "Leave the group too");
                }
                let (yes, stay) = buttons(ui, p, go);
                if yes {
                    let done = match *what {
                        AdminChange::Make => self.engine.make_admin(g, who),
                        AdminChange::Unmake => self.engine.remove_admin(g, who),
                        AdminChange::StepDown => self.engine.step_down(g),
                        AdminChange::HandOver(leave) => self.engine.hand_over_group(g, who, leave),
                        AdminChange::MakeModerator => self.engine.make_moderator(g, who),
                        AdminChange::RemoveModerator => self.engine.remove_moderator(g, who),
                    };
                    if let Err(e) = done {
                        self.status = e;
                    }
                    return false;
                }
                stay
            }
            Dialog::LinkCode(code) => {
                ui.set_width(640.0);
                ui.heading("Link to my main device");
                hint(
                    ui,
                    p,
                    "On your main device: Settings, Devices, Add a device. Scan or paste this code, then compare the fingerprint both screens show.",
                );
                ui.add_space(12.0);
                ui.horizontal_top(|ui| {
                    crate::synth::qr(ui, code, 200.0);
                    ui.add_space(16.0);
                    ui.vertical(|ui| {
                        let width = ui.available_width();
                        let text = RichText::new(code.as_str())
                            .monospace()
                            .size(11.5)
                            .color(p.accent);
                        ui.add(egui::Label::new(text).wrap());
                        ui.add_space(10.0);
                        if crate::synth::button(ui, p, "Copy code", egui::vec2(width, 36.0))
                            .clicked()
                        {
                            ui.ctx().copy_text(code.clone());
                            self.status = "link code copied".into();
                        }
                    });
                });
                ui.add_space(12.0);
                !close_button(ui)
            }
            Dialog::Devices => {
                ui.set_width(560.0);
                ui.heading("Devices");
                ui.add_space(6.0);
                ui.label("Up to four, this one included. Contacts write to each of them.");
                let main = self.engine.is_primary();
                if !main {
                    ui.label("Your main device adds, renames and removes them.");
                }
                ui.add_space(12.0);
                let me = self.engine.me();
                let mut remove = None;
                let mut rename = None;
                for (n, (k, label)) in self.engine.device_rows().into_iter().enumerate() {
                    let old = label.clone();
                    row(ui, p, |ui| {
                        ui.vertical(|ui| {
                            let mut name = match label.is_empty() {
                                true => "device".to_string(),
                                false => label,
                            };
                            if k == me {
                                name.push_str(" (this one)");
                            }
                            ui.label(RichText::new(name).monospace());
                            let fp = fingerprint(&k);
                            let mut under = fp[..fp.len().min(11)].to_string();
                            if n == 0 {
                                under.push_str(" · MAIN");
                            }
                            ui.label(RichText::new(under).monospace().small().color(p.dim));
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if main && k != me && ui.button("Remove").raised().clicked() {
                                remove = Some(k);
                            }
                            if main && ui.button("Rename").raised().clicked() {
                                rename = Some((k, old));
                            }
                        });
                    });
                }
                ui.add_space(12.0);
                let mut add = false;
                let close = actions(ui, |ui| {
                    let close = close_clicked(ui);
                    add = main
                        && crate::synth::button(ui, p, "Add a device", egui::vec2(170.0, 32.0))
                            .clicked();
                    close
                });
                if let Some(k) = remove {
                    self.dialog = Some(Dialog::RemoveDevice(k));
                    return false;
                }
                if let Some((key, label)) = rename {
                    self.dialog = Some(Dialog::RenameDevice {
                        key,
                        label,
                        error: String::new(),
                    });
                    return false;
                }
                if add {
                    self.dialog = Some(Dialog::AddDevice {
                        code: String::new(),
                        error: String::new(),
                    });
                    return false;
                }
                !close
            }
            Dialog::AddDevice { code, error } => {
                ui.heading("Add a device");
                ui.label(
                    "On the new device: Settings, Link to my main device. Paste its code here.",
                );
                ui.add(
                    egui::TextEdit::multiline(code)
                        .desired_rows(3)
                        .desired_width(f32::INFINITY)
                        .font(egui::TextStyle::Monospace),
                );
                error_line(ui, p, error);
                let (go, stay) = buttons(ui, p, "Add");
                if go {
                    match self.engine.add_device(code.trim()) {
                        Ok(i) => {
                            self.dialog = Some(Dialog::Link(i));
                            return false;
                        }
                        Err(e) => *error = e,
                    }
                }
                stay
            }
            Dialog::Link(i) if self.engine.link_waiting(*i) => {
                ui.set_width(560.0);
                ui.heading("Link a device");
                ui.add_space(6.0);
                ui.label("Reaching the new device… Its screen shows the fingerprint in a moment (through Tor this takes up to half a minute). Then compare.");
                ui.add_space(10.0);
                ui.spinner();
                if actions(ui, |ui| ui.button("Cancel").raised().clicked()) {
                    self.engine.delete(*i);
                    self.status = "linking cancelled".into();
                    return false;
                }
                true
            }
            Dialog::Link(i) => {
                ui.set_width(560.0);
                ui.heading("Link a device");
                ui.add_space(6.0);
                ui.label("Both screens show this fingerprint. Go on only if they are the same: someone who copied the link code would show another one.");
                ui.add_space(10.0);
                ui.label(
                    RichText::new(self.engine.link_fingerprint())
                        .monospace()
                        .size(18.0)
                        .color(p.accent),
                );
                let (go, stay) = buttons(ui, p, "The same");
                if go {
                    self.engine.confirm_link(*i);
                    self.status = LINK_CONFIRMED.into();
                    return false;
                }
                if !stay {
                    self.engine.delete(*i);
                    self.status = "linking cancelled".into();
                }
                stay
            }
            Dialog::RenameDevice { key, label, error } => {
                ui.set_width(480.0);
                ui.heading("Rename a device");
                ui.label("A label like \"phone\" or \"laptop\", seen only on your own devices.");
                ui.add(egui::TextEdit::singleline(label).desired_width(f32::INFINITY));
                error_line(ui, p, error);
                let (go, stay) = buttons(ui, p, "Save");
                if go {
                    match self.engine.set_device_label(key, label) {
                        Ok(()) => {
                            self.dialog = Some(Dialog::Devices);
                            return false;
                        }
                        Err(e) => *error = e,
                    }
                }
                stay
            }
            Dialog::RemoveDevice(key) => {
                ui.set_width(560.0);
                ui.heading("Remove a device");
                ui.add_space(6.0);
                ui.label("It keeps what it has, and reads and sends nothing more.");
                let (go, stay) = buttons(ui, p, "Remove");
                if go {
                    self.status = match self.engine.remove_device(key) {
                        Ok(()) => "device removed".into(),
                        Err(e) => e,
                    };
                    return false;
                }
                stay
            }
            Dialog::Introduce => {
                let Some(i) = open else { return false };
                let name = self.engine.name(&self.engine.data.contacts[i]);
                ui.set_width(560.0);
                ui.heading(format!("Introduce {name}"));
                ui.add_space(6.0);
                ui.label(format!(
                    "Pick who they should meet. That person is asked first and sees \
                     {name}'s nickname and fingerprint; {name} hears of it only if they agree."
                ));
                ui.add_space(6.0);
                let mut picked = None;
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        for (k, c) in self.engine.data.contacts.iter().enumerate() {
                            if k == i
                                || c.own
                                || c.blocked
                                || c.left
                                || self.engine.is_request(&c.key)
                            {
                                continue;
                            }
                            if ui.button(self.engine.name(c)).raised().clicked() {
                                picked = Some(k);
                            }
                        }
                    });
                if let Some(k) = picked {
                    match self.engine.introduce_contacts(i, k) {
                        Ok(()) => return false,
                        Err(e) => self.status = e,
                    }
                }
                !actions(ui, |ui| ui.button("Cancel").raised().clicked())
            }
            Dialog::Reminders => {
                let Some(at) = self.open_at() else {
                    return false;
                };
                ui.set_width(560.0);
                ui.heading("Reminders");
                ui.add_space(6.0);
                let rows: Vec<(String, bool, bool)> = {
                    let (list, msgs) = self.later_of(at);
                    list.iter()
                        .map(|l| {
                            let text = clean_text(later_text(l, msgs));
                            let first = text.lines().next().unwrap_or_default();
                            let line = format!("{}: {first}", later_label(l));
                            (line, l.rung, find_reminded(msgs, l).is_some())
                        })
                        .collect()
                };
                if rows.is_empty() {
                    return false;
                }
                let mut drop = None;
                let mut show = None;
                egui::ScrollArea::vertical()
                    .max_height(360.0)
                    .show(ui, |ui| {
                        for (n, (line, rung, found)) in rows.iter().enumerate() {
                            ui.horizontal(|ui| {
                                let label = if *rung { "Done" } else { "Cancel" };
                                if ui.button(label).raised().clicked() {
                                    drop = Some(n);
                                }
                                if *found && ui.button("Show").raised().clicked() {
                                    show = Some(n);
                                }
                                ui.add(
                                    egui::Label::new(RichText::new(line).monospace().color(p.dim))
                                        .truncate(),
                                );
                            });
                        }
                    });
                if let Some(n) = drop {
                    self.drop_later(at, n);
                }
                if let Some(n) = show {
                    self.show_later(at, n);
                    return false;
                }
                ui.add_space(10.0);
                !close_button(ui)
            }
            Dialog::ClearHistory => {
                ui.set_width(560.0);
                ui.heading("Clear the history");
                ui.add_space(6.0);
                let notes = open.is_some_and(|i| self.engine.data.contacts[i].notes);
                ui.label(match notes {
                    true => "Delete every note here on this device? Your other devices keep theirs. This cannot be undone.",
                    false => "Delete every message here on this device? The others, and your other devices, keep theirs. What is still on its way stays. This cannot be undone.",
                });
                let (go, stay) = buttons(ui, p, "Clear");
                if go {
                    let done = match (self.open_group(), open) {
                        (Some(g), _) => self.engine.clear_group_history(g),
                        (None, Some(i)) => self.engine.clear_chat(i),
                        (None, None) => Ok(()),
                    };
                    if let Err(e) = done {
                        self.status = e;
                    }
                    return false;
                }
                stay
            }
            Dialog::DeletePicked => {
                ui.set_width(560.0);
                ui.heading("Delete the selected");
                ui.add_space(6.0);
                ui.label("Delete the selected messages here on this device? The others, and your other devices, keep theirs. What is still on its way stays. This cannot be undone.");
                let (go, stay) = buttons(ui, p, "Delete");
                if go {
                    if let Err(e) = self.delete_picked() {
                        self.status = e;
                    }
                    return false;
                }
                stay
            }
            Dialog::Channels {
                name,
                editing,
                admins_only,
            } => {
                let Some(g) = self.open_group() else {
                    return false;
                };
                ui.set_width(560.0);
                ui.heading("Channels");
                let admin = self.engine.can_edit_channels(g);
                let rows = self.engine.channel_rows(g);
                let customs = rows.iter().filter(|(_, c)| !c.former).count() - 1;
                let mut open_feed = None;
                let mut result: Option<Result<(), String>> = None;
                let mut next = None;
                for (n, (feed, c)) in rows.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let mut label = match feed {
                            GroupFeed::Former => c.name.clone(),
                            _ => format!("#{}", termchat_engine::clean(&c.name)),
                        };
                        if c.unread > 0 {
                            label.push_str(&format!("  {}", c.unread));
                        }
                        let text = RichText::new(label);
                        let text = if *feed == self.feed {
                            text.strong()
                        } else {
                            text
                        };
                        if ui.selectable_label(*feed == self.feed, text).clicked() {
                            open_feed = Some(*feed);
                        }
                        if c.admins_only {
                            ui.label(RichText::new("only admins post").color(p.dim));
                        }
                        let GroupFeed::Channel(id) = *feed else {
                            return;
                        };
                        let mute = termchat_engine::engine::mute_label(c.mute_until);
                        if ui.button(format!("Mute: {mute}")).raised().clicked() {
                            result = Some(self.engine.cycle_channel_mute(g, id).map(|_| ()));
                        }
                        if !admin {
                            return;
                        }
                        if ui.button("Rules").raised().clicked() {
                            let rules = self.engine.data.groups[g].shown_rules(&id);
                            next = Some(Dialog::ChannelRules {
                                channel: id,
                                slow: rules.map_or(0, |r| r.slow),
                                speakers: rules.map(|r| r.speakers.clone()).unwrap_or_default(),
                            });
                        }
                        if n == 0 {
                            return;
                        }
                        if ui.button("Rename").raised().clicked() {
                            *editing = Some((id, c.name.clone(), c.admins_only));
                        }
                        if n > 1 && ui.button("Up").raised().clicked() {
                            result = Some(self.engine.move_group_channel(g, id, n - 2));
                        }
                        if n < customs && ui.button("Down").raised().clicked() {
                            result = Some(self.engine.move_group_channel(g, id, n));
                        }
                        if ui
                            .button(RichText::new("Delete").color(p.danger))
                            .raised()
                            .raised()
                            .clicked()
                        {
                            next = Some(Dialog::DeleteChannel(id));
                        }
                    });
                }
                if admin && let Some((id, new, restricted)) = editing {
                    ui.checkbox(restricted, "Only admins can post");
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.label("New name");
                        ui.text_edit_singleline(new);
                        if ui.button("Save").raised().clicked() {
                            result = Some(self.engine.update_channel(
                                g,
                                *id,
                                new.trim(),
                                Some(*restricted),
                            ));
                        }
                    });
                }
                if admin {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(name)
                                .hint_text("new channel, e.g. dev")
                                .desired_width(220.0),
                        );
                        // Beside the name: it is for the new channel, not the ones above.
                        ui.checkbox(admins_only, "Only admins can post");
                        if ui.button("Create channel").raised().clicked() {
                            result = Some(
                                self.engine
                                    .create_channel(g, name.trim(), *admins_only)
                                    .map(|_| ()),
                            );
                        }
                    });
                }
                match result {
                    Some(Ok(())) => {
                        name.clear();
                        *admins_only = false;
                        *editing = None;
                    }
                    Some(Err(e)) => self.status = e,
                    None => {}
                }
                // The list stays open: the switch shows behind it.
                if let Some(feed) = open_feed {
                    self.switch_feed(feed);
                }
                if let Some(d) = next {
                    self.dialog = Some(d);
                    return false;
                }
                ui.add_space(6.0);
                !ui.button("Close").raised().clicked()
            }
            Dialog::ChannelRules {
                channel,
                slow,
                speakers,
            } => {
                let Some(g) = self.open_group() else {
                    return false;
                };
                ui.set_width(460.0);
                ui.heading("Channel rules");
                let label = |s: u16| match s {
                    0 => "Off".to_string(),
                    s => termchat_engine::engine::slow_label(s),
                };
                ui.horizontal(|ui| {
                    ui.label("Slow mode");
                    egui::ComboBox::from_id_salt("slow-mode")
                        .selected_text(label(*slow))
                        .show_ui(ui, |ui| {
                            for s in termchat_core::proto::SLOW_MODE_SECS {
                                ui.selectable_value(slow, s, label(s));
                            }
                        });
                });
                ui.label(
                    RichText::new(
                        "Members wait this long between posts. Admins and moderators do not.",
                    )
                    .color(p.dim),
                );
                let choices = self.engine.speaker_choices(g, *channel);
                if !choices.is_empty() {
                    ui.add_space(8.0);
                    ui.label("Speakers post here like admins.");
                    let group = &self.engine.data.groups[g];
                    for k in &choices {
                        let name = group.display_name_of(k).unwrap_or_else(|| "someone".into());
                        let mut on = speakers.contains(k);
                        if ui
                            .checkbox(&mut on, termchat_engine::clean(&name))
                            .changed()
                        {
                            match on {
                                true => speakers.push(*k),
                                false => speakers.retain(|s| s != k),
                            }
                        }
                    }
                    let (older, unknown) = self.engine.rules_older_members(g);
                    if older + unknown > 0 {
                        ui.label(RichText::new(format!(
                            "Apps older than 0.80 do not show speakers' posts: {older} members run one, {unknown} unknown."
                        )).color(p.warn));
                    }
                }
                let (go, stay) = buttons(ui, p, "Save");
                if go {
                    // Speakers who left or became admins drop out here.
                    speakers.retain(|s| choices.contains(s));
                    match self
                        .engine
                        .set_channel_rules(g, *channel, *slow, speakers.clone())
                    {
                        Ok(()) => {
                            self.dialog = Some(Dialog::channels());
                            return false;
                        }
                        Err(e) => self.status = e,
                    }
                }
                if !stay {
                    self.dialog = Some(Dialog::channels());
                }
                stay
            }
            Dialog::DeleteChannel(id) => {
                let Some(g) = self.open_group() else {
                    return false;
                };
                ui.set_width(460.0);
                ui.heading("Delete the channel");
                ui.label("It goes for everyone. Its messages stay readable under Former channels on each device.");
                let (go, stay) = buttons(ui, p, "Delete");
                if go {
                    if let Err(e) = self.engine.remove_group_channel(g, *id) {
                        self.status = e;
                    }
                    return false;
                }
                stay
            }
            Dialog::LeaveGroup => {
                let Some(g) = self.open_group() else {
                    return false;
                };
                ui.set_width(560.0);
                ui.heading("Leave the group");
                ui.add_space(6.0);
                ui.label(self.engine.data.groups[g].leave_note(self.engine.me()));
                let (go, stay) = buttons(ui, p, "Leave");
                if go {
                    if let Err(e) = self.engine.leave_group(g) {
                        self.status = e;
                    }
                    return false;
                }
                stay
            }
            Dialog::DeleteMessage(m) => {
                let Some(i) = open else { return false };
                match self.engine.data.contacts[i].notes {
                    true => {
                        ui.heading("Delete the note");
                        ui.label("It goes from your other devices too.");
                    }
                    false => {
                        ui.heading("Delete the message");
                        ui.label("Delete it for both of you? Their app removes it; a copy or screenshot they made stays.");
                    }
                }
                let (go, stay) = buttons(ui, p, "Delete");
                if go {
                    let n = m.row(&self.engine.data.contacts[i].messages);
                    let done = n.ok_or_else(|| GONE.to_string());
                    if let Err(e) = done.and_then(|n| self.engine.delete_message(i, n)) {
                        self.status = e;
                    }
                    return false;
                }
                stay
            }
            Dialog::Delete => {
                let Some(i) = open else { return false };
                let c = &self.engine.data.contacts[i];
                let name = self.engine.name(c);
                let (title, what, verb) = match (c.ai, self.engine.is_request(&c.key)) {
                    (true, _) => (
                        "Delete the AI contact",
                        "Delete the AI contact, its local history, settings and stored key? This cannot be undone.".to_string(),
                        "Delete",
                    ),
                    (false, true) => (
                        "Reject the request",
                        format!("Reject {name}? They cannot simply ask again."),
                        "Reject",
                    ),
                    (false, false) => (
                        "Delete the contact",
                        format!("Delete {name} and the whole chat? This cannot be undone."),
                        "Delete",
                    ),
                };
                ui.heading(title);
                ui.label(what);
                let (go, stay) = buttons(ui, p, verb);
                if go {
                    self.engine.delete(i);
                    self.open = None;
                    return false;
                }
                stay
            }
            Dialog::Report(text) => {
                let Some(i) = open else { return false };
                ui.heading("Report to the relay operator");
                ui.label(
                    RichText::new(
                        "The relay operator will READ the text below. The relay does not know who \
                         wrote it, so it cannot ban anyone. The contact gets blocked.",
                    )
                    .color(p.warn),
                );
                egui::ScrollArea::vertical()
                    .max_height(220.0)
                    .show(ui, |ui| {
                        ui.label(RichText::new(clean_text(text)).monospace().color(p.dim));
                    });
                let (go, stay) = buttons(ui, p, "Report and block");
                if go {
                    self.engine.report(i, std::mem::take(text));
                    return false;
                }
                stay
            }
            Dialog::Settings(tab) => {
                ui.set_width(600.0);
                ui.heading("Settings");
                ui.add_space(8.0);
                // Tabs: the page grew too long to scroll (owner, 2026-11-28).
                // Rule 18: no AI tab until the setting is on or one exists.
                let ai = self.engine.ai_shown();
                ui.horizontal(|ui| {
                    for (i, name) in (0u8..).zip(SETTINGS_TABS) {
                        if i == 4 && !ai {
                            continue;
                        }
                        let name = match i == 3 && self.engine.needs_backup() {
                            true => format!("{name} ●"),
                            false => name.to_string(),
                        };
                        if ui.selectable_label(*tab == i, name).clicked() {
                            *tab = i;
                        }
                    }
                });
                ui.separator();
                let mut next = None;
                // One height for every tab, so Close stays in the bottom right corner.
                // The tallest, AI, is ~390 px with its list at the 300 px cap.
                let height = 400.0;
                let top = ui.cursor().top();
                match *tab {
                    0 => {
                        egui::Grid::new("settings-look")
                            .num_columns(2)
                            .spacing([24.0, 10.0])
                            .show(ui, |ui| {
                                ui.label("Look");
                                egui::ComboBox::from_id_salt("look")
                                    .width(220.0)
                                    .selected_text(s.desktop_look.as_str())
                                    .show_ui(ui, |ui| {
                                        for name in themes::LOOKS {
                                            ui.selectable_value(
                                                &mut s.desktop_look,
                                                name.into(),
                                                name,
                                            );
                                        }
                                    });
                                ui.end_row();
                                ui.label("Theme");
                                // The 2000s look brings its own colours.
                                ui.add_enabled_ui(s.desktop_look != themes::LOOKS[2], |ui| {
                                    egui::ComboBox::from_id_salt("theme")
                                        .width(220.0)
                                        .selected_text(s.desktop_theme.as_str())
                                        .show_ui(ui, |ui| {
                                            for (name, _) in themes::THEMES {
                                                ui.selectable_value(
                                                    &mut s.desktop_theme,
                                                    (*name).into(),
                                                    *name,
                                                );
                                            }
                                        });
                                })
                                .response
                                .on_disabled_hover_text("The 2000s look has its own colours.");
                                ui.end_row();
                                ui.label("");
                                ui.checkbox(&mut s.show_formatting, "Show formatting");
                                ui.end_row();
                                ui.label("");
                                ui.checkbox(&mut s.ai_contacts, "AI contacts")
                                    .on_hover_text("AI contacts are not end-to-end encrypted.");
                                ui.end_row();
                                ui.label("");
                                ui.checkbox(
                                    &mut s.keep_in_tray,
                                    "Keep running in the tray when the window is closed",
                                );
                                ui.end_row();
                            });
                    }
                    1 => {
                        egui::Grid::new("settings-notify")
                            .num_columns(2)
                            .spacing([24.0, 10.0])
                            .show(ui, |ui| {
                                ui.label("New messages");
                                ui.checkbox(&mut s.sound, "Play a sound");
                                ui.end_row();
                                ui.label("Sound file");
                                let name = s
                                    .sound_file
                                    .as_deref()
                                    .and_then(|p| p.file_name())
                                    .map(|n| termchat_engine::clean(&n.to_string_lossy()))
                                    .unwrap_or_else(|| "system default".into());
                                ui.label(&name);
                                ui.end_row();
                                ui.label("");
                                ui.horizontal(|ui| {
                                    if ui.button("Choose sound").raised().clicked()
                                        && let Some(path) = rfd::FileDialog::new()
                                            .add_filter(
                                                "sound",
                                                termchat_engine::notify::sound_extensions(),
                                            )
                                            .pick_file()
                                    {
                                        match termchat_engine::notify::validate_sound_file(&path) {
                                            Ok(()) => s.sound_file = Some(path),
                                            Err(e) => {
                                                self.status = format!("sound not changed: {e}")
                                            }
                                        }
                                    }
                                    if ui.button("Default sound").raised().clicked() {
                                        s.sound_file = None;
                                    }
                                    if ui.button("Play").raised().clicked() {
                                        let bad = s.sound_file.as_deref().and_then(|p| {
                                            termchat_engine::notify::validate_sound_file(p).err()
                                        });
                                        if let Some(e) = bad {
                                            self.status = format!("sound not played: {e}");
                                        } else if !termchat_engine::notify::sound_custom(
                                            s.sound_file.as_deref(),
                                        ) {
                                            self.status = "no sound player found".into();
                                        }
                                    }
                                });
                                ui.end_row();
                                ui.label("");
                                ui.checkbox(
                                    &mut s.notify,
                                    "Show a system notification: \"New message\", no name or text",
                                );
                                ui.end_row();
                                // ADR-041.
                                ui.label("Receipts");
                                ui.checkbox(
                                    &mut s.receipts,
                                    "Tell contacts their messages arrived",
                                )
                                .on_hover_text("The relay can link your queues by the timing.");
                                ui.end_row();
                                ui.label("");
                                ui.checkbox(
                                    &mut s.read_receipts,
                                    "Read receipts: send yours and see theirs (off: neither)",
                                );
                                ui.end_row();
                                ui.label("Status");
                                ui.checkbox(
                                    &mut s.status,
                                    "Show yours to the contacts and see theirs",
                                );
                                ui.end_row();
                            });
                    }
                    2 => {
                        let mut shared = self.engine.data.shared_link;
                        if ui
                            .checkbox(&mut shared, "One connection for all contacts")
                            .changed()
                        {
                            self.status = match self.engine.set_shared_link(shared) {
                                Ok(done) | Err(done) => done,
                            };
                        }
                        hint(
                            ui,
                            p,
                            "Uses less battery and network, but the relay then sees which queues are yours. \
                             Off: a connection per contact (ADR-023).",
                        );
                        let mut hurry = self.engine.data.hurry_open;
                        if ui
                            .checkbox(&mut hurry, "Connect the open chat at once")
                            .changed()
                        {
                            self.engine.set_hurry_open(hurry);
                        }
                        hint(
                            ui,
                            p,
                            "With Tor, chats connect over 30 seconds after unlock so the relay cannot tie \
                             them together. On: the chat you open skips that wait, and the relay may see \
                             which chat you opened (ADR-038).",
                        );
                        section(ui, p, "Devices");
                        let e = &self.engine;
                        let linkable =
                            e.is_primary() && e.data.devices.is_none() && e.data.people() == 0;
                        ui.columns(2, |cols| {
                            if (e.is_primary() || e.data.devices.is_some())
                                && wide(&mut cols[0], p, "Devices")
                            {
                                next = Some(Dialog::Devices);
                            }
                            if linkable && wide(&mut cols[1], p, "Link to my main device") {
                                next = Some(Dialog::LinkCode(String::new()));
                            }
                        });
                        if !e.is_primary() {
                            hint(
                                ui,
                                p,
                                "This device is linked to your main one, which adds and removes devices and creates groups.",
                            );
                        }
                    }
                    3 => {
                        egui::Grid::new("settings-lock")
                            .num_columns(2)
                            .spacing([24.0, 10.0])
                            .show(ui, |ui| {
                                ui.label("Lock after");
                                egui::ComboBox::from_id_salt("lock")
                                    .width(220.0)
                                    .selected_text(format!(
                                        "{} min idle",
                                        s.lock_minutes.clamp(1, 30)
                                    ))
                                    .show_ui(ui, |ui| {
                                        for m in LOCK_CHOICES {
                                            ui.selectable_value(
                                                &mut s.lock_minutes,
                                                m,
                                                format!("{m} min idle"),
                                            );
                                        }
                                    });
                                ui.end_row();
                            });
                        hint(
                            ui,
                            p,
                            "A longer time gives whoever finds this computer unlocked more time to read.",
                        );
                        ui.add_space(8.0);
                        let tor = match self.engine.data.tor {
                            true => "Turn Tor off",
                            false => "Turn Tor on",
                        };
                        ui.columns(2, |cols| {
                            if wide(&mut cols[0], p, "Back up your identity") {
                                next = Some(Dialog::backup());
                            }
                            if wide(&mut cols[1], p, "Change password") {
                                next = Some(Dialog::Password(Passwords::default()));
                            }
                            if wide(&mut cols[0], p, "Set a duress password") {
                                next = Some(Dialog::Duress(Passwords::default()));
                            }
                            if wide(&mut cols[1], p, tor) {
                                next = Some(Dialog::Notice(self.engine.toggle_tor()));
                            }
                            if wide(&mut cols[0], p, "Tor bridges") {
                                next = Some(Dialog::Bridges {
                                    text: Zeroizing::default(),
                                    error: String::new(),
                                });
                            }
                            if wide(&mut cols[1], p, "What's new in this version") {
                                next = Some(Dialog::News);
                            }
                        });
                        section(ui, p, "Danger zone");
                        let wipe =
                            egui::Button::new(RichText::new("Wipe everything").color(p.danger))
                                .stroke(egui::Stroke::new(1.0, p.danger))
                                .fill(p.surface)
                                .corner_radius(p.round(4));
                        if ui.add_sized([ui.available_width(), 36.0], wipe).clicked() {
                            next = Some(Dialog::Wipe {
                                typed: String::new(),
                                error: String::new(),
                            });
                        }
                        hint(
                            ui,
                            p,
                            "Erases keys, contacts and history from this device. No undo.",
                        );
                    }

                    5 => {
                        ui.label("Emoji sprites are text grids coloured by the active theme. Installing a pack is always explicit.");
                        if ui.button("Add pack").raised().clicked()
                            && let Some(path) = rfd::FileDialog::new()
                                .add_filter("emoji pack", &["txt"])
                                .pick_file()
                        {
                            self.status = match termchat_engine::emoji::read_pack_file(&path) {
                                Ok(bytes) => match self.engine.install_emoji_pack(&bytes) {
                                    Ok((info, added)) => match added {
                                        true => format!("emoji pack {} installed", info.name),
                                        false => {
                                            format!("emoji pack {} is already installed", info.name)
                                        }
                                    },
                                    Err(e) => e,
                                },
                                Err(e) => format!("cannot read pack: {e}"),
                            };
                        }
                        section(ui, p, "Installed packs");
                        let packs = self.engine.emoji_packs();
                        if packs.is_empty() {
                            ui.label("No custom emoji packs installed.");
                        }
                        egui::ScrollArea::vertical()
                            .max_height(285.0)
                            .show(ui, |ui| {
                                for pack in packs {
                                    ui.add_space(8.0);
                                    ui.group(|ui| {
                                        ui.label(RichText::new(&pack.name).strong());
                                        ui.label(format!(
                                            "{} · version {} · {} sprites · {}",
                                            pack.author,
                                            pack.version,
                                            pack.sprites,
                                            pack.short_hash
                                        ));
                                        if !pack.valid {
                                            ui.label(
                                                RichText::new(
                                                    "Invalid: not drawn, forwarded or saved",
                                                )
                                                .color(p.warn),
                                            );
                                        }
                                        ui.horizontal_wrapped(|ui| {
                                            if ui
                                                .add_enabled(
                                                    pack.valid,
                                                    egui::Button::new("Forward"),
                                                )
                                                .raised()
                                                .clicked()
                                            {
                                                next =
                                                    Some(Dialog::ForwardPack { hash: pack.hash });
                                            }
                                            if ui
                                                .add_enabled(pack.valid, egui::Button::new("Save"))
                                                .raised()
                                                .clicked()
                                                && let Some(dir) =
                                                    rfd::FileDialog::new().pick_folder()
                                            {
                                                {
                                                    self.status = match self
                                                        .engine
                                                        .emoji_pack_file(&pack.hash)
                                                    {
                                                        Ok((name, bytes)) => match data::save_new(
                                                            &dir, &name, &bytes,
                                                        ) {
                                                            Ok(path) => format!(
                                                                "emoji pack saved to {}",
                                                                path.display()
                                                            ),
                                                            Err(e) => {
                                                                format!("cannot save pack: {e}")
                                                            }
                                                        },
                                                        Err(e) => e,
                                                    };
                                                }
                                            }
                                            if ui.button("Delete").raised().clicked() {
                                                self.status =
                                                    match self.engine.delete_emoji_pack(&pack.hash)
                                                    {
                                                        Ok(()) => "emoji pack deleted".into(),
                                                        Err(e) => e,
                                                    };
                                            }
                                        });
                                    });
                                }
                            });
                    }
                    _ => {
                        let contacts = self
                            .engine
                            .ai_contacts()
                            .into_iter()
                            .map(|(index, settings)| {
                                let name = self.engine.name(&self.engine.data.contacts[index]);
                                (index, name, settings)
                            })
                            .collect::<Vec<_>>();
                        ui.label(
                            RichText::new(
                                "AI is not a person. Everything sent there goes to the provider, without termchat end-to-end encryption.",
                            )
                            .color(p.warn),
                        );
                        hint(
                            ui,
                            p,
                            "Each AI contact has its own address, model and key. HTTPS is required except on localhost.",
                        );
                        if ui.button("Add AI contact").raised().clicked() {
                            next = Some(Dialog::new_ai());
                        }
                        section(ui, p, "AI contacts");
                        egui::Frame::new()
                            .stroke(egui::Stroke::new(1.0, p.line))
                            .corner_radius(p.round(6))
                            .inner_margin(8)
                            .show(ui, |ui| {
                                egui::ScrollArea::vertical()
                                    // A fixed height: more AI contacts scroll, the window stays put.
                                    .max_height(300.0)
                                    .auto_shrink([false, true])
                                    .show(ui, |ui| {
                                if contacts.is_empty() {
                                    ui.label("No AI contacts yet.");
                                }
                                for (index, name, settings) in contacts {
                                    ui.push_id(index, |ui| {
                                        ui.add_space(8.0);
                                        section(ui, p, &name);
                                        let (_, second) = ai_notice(&settings.base_url);
                                        ui.label(RichText::new(second).color(p.warn));
                                        ui.label(format!("Model: {}", settings.model));
                                        ui.label(match settings.key_stored {
                                            true => "API key: stored",
                                            false => "API key: not stored",
                                        });
                                        let mut enabled = settings.enabled;
                                        if ui.checkbox(&mut enabled, "AI contact enabled").changed()
                                            && let Err(e) = self.engine.set_ai_enabled_at(index, enabled)
                                        {
                                            self.status = e;
                                        }
                                        if self.engine.ai_in_flight_at(index) {
                                            ui.label(RichText::new("request running").color(p.warn));
                                        }
                                        ui.horizontal_wrapped(|ui| {
                                            if ui.button("Edit").raised().clicked() {
                                                next = Some(Dialog::AiConfig {
                                                    index: Some(index),
                                                    base_url: settings.base_url.clone(),
                                                    model: settings.model.clone(),
                                                    key: Zeroizing::default(),
                                                    error: String::new(),
                                                });
                                            }
                                            if ui.button("Replace API key").raised().clicked() {
                                                next = Some(Dialog::AiKey {
                                                    index,
                                                    key: Zeroizing::default(),
                                                    error: String::new(),
                                                });
                                            }
                                            if ui
                                                .add_enabled(
                                                    settings.key_stored,
                                                    egui::Button::new("Remove API key"),
                                                ).raised()
                                                .clicked()
                                                && let Err(e) = self.engine.remove_ai_key_at(index)
                                            {
                                                self.status = e;
                                            }
                                            if ui.button("Clear memory").raised().clicked() {
                                                self.status = match self.engine.clear_ai_memory_at(index) {
                                                    Ok(()) => "AI memory cleared; the provider may keep what was already sent".into(),
                                                    Err(e) => e,
                                                };
                                            }
                                            if ui.button(RichText::new("Delete AI contact").color(p.danger)).raised().clicked() {
                                                next = Some(Dialog::DeleteAi(index));
                                            }
                                        });
                                    });
                                }
                                });
                            });
                        hint(
                            ui,
                            p,
                            "The key is never shown whole again, never backed up and never synced to linked devices.",
                        );
                    }
                }
                ui.add_space((height - (ui.cursor().top() - top)).max(0.0));
                ui.add_space(14.0);
                let close = close_button(ui);
                // The link code is made when asked for, not on every frame.
                if let Some(Dialog::LinkCode(_)) = next {
                    next = Some(match self.engine.link_code() {
                        Ok(code) => Dialog::LinkCode(code),
                        Err(e) => Dialog::Notice(e),
                    });
                }
                if next.is_some() {
                    self.dialog = next;
                }
                !close
            }
            Dialog::SendFile { path, error } => {
                // A chat, or a group (ADR-027 amendment).
                let group = self.open_group();
                if open.is_none() && group.is_none() {
                    return false;
                }
                ui.heading("Send a file");
                ui.label(
                    "In a chat or group: up to 25 MiB, end-to-end encrypted like a message. \
                     Up to 1 MiB it goes at once; a larger one is offered. Groups: up to \
                     1 MiB. For an AI contact only supported text and images are prepared, \
                     then shown for confirmation before anything is sent.",
                );
                ui.horizontal(|ui| {
                    // The system's own Open dialog; the field stays for the keyboard.
                    if ui.button("Choose").raised().clicked()
                        && let Some(file) = rfd::FileDialog::new().pick_file()
                    {
                        *path = file.display().to_string();
                    }
                    ui.add(
                        egui::TextEdit::singleline(path)
                            .hint_text("~/Documents/contract.pdf, or drop a file on the window")
                            .desired_width(f32::INFINITY),
                    );
                });
                error_line(ui, p, error);
                let (go, stay) = buttons(ui, p, "Send");
                if go {
                    let instruction = self.composer_text();
                    let mut ai_file = None;
                    let sent =
                        data::read_document(&data::expand(path)).and_then(|(name, bytes)| {
                            match (group, open) {
                                (Some(g), _) => {
                                    let channel = self.write_channel(g)?;
                                    self.engine
                                        .send_group_file_in_channel(g, channel, &name, bytes)
                                }
                                (None, Some(i)) if self.engine.data.contacts[i].ai => {
                                    match self.engine.prepare_ai_file(i, &name, bytes) {
                                        Ok(preview) => {
                                            ai_file = Some(Dialog::AiFile {
                                                preview,
                                                contact: i,
                                                instruction: instruction.clone(),
                                                uses_composer: true,
                                            });
                                            Ok(())
                                        }
                                        Err(e) => Err(e),
                                    }
                                }
                                (None, Some(i)) => self.engine.send_file(i, &name, bytes),
                                (None, None) => Err("nothing open".into()),
                            }
                        });
                    if ai_file.is_some() {
                        self.dialog = ai_file;
                        return false;
                    }
                    match sent {
                        Ok(()) => return false,
                        Err(e) => *error = e,
                    }
                }
                stay
            }
            Dialog::SaveFile { id, folder, error } => {
                let group = self.open_group();
                let m = match (group, open) {
                    (Some(g), _) => self.engine.group_file_row(g, *id),
                    (None, Some(i)) => self.engine.file_row(i, *id),
                    (None, None) => None,
                };
                let Some(m) = m else {
                    return false;
                };
                // By name only: a document from the spool is opened on Save,
                // not every frame (ADR-043). A group's are never spooled, so
                // `held` there means its bytes are in the record.
                let data = &self.engine.data;
                let msgs = match (group, open) {
                    (Some(g), _) => data.groups.get(g).map(|g| &g.messages),
                    (None, Some(i)) => data.contacts.get(i).map(|c| &c.messages),
                    (None, None) => None,
                };
                let name = msgs
                    .and_then(|msgs| msgs.get(m))
                    .filter(|x| !x.mine)
                    .and_then(|x| x.file.as_ref())
                    .filter(|f| f.complete() && f.held())
                    .map(|f| f.name.clone());
                let Some(name) = name else {
                    return false;
                };
                ui.heading("Save a file");
                ui.label(RichText::new(clean_text(&name)).monospace());
                ui.label(
                    RichText::new(
                        "Files from contacts can be harmful: termchat.app never opens them, \
                         check before you do. An existing file is never overwritten.",
                    )
                    .color(p.warn),
                );
                ui.horizontal(|ui| {
                    ui.label("Into folder");
                    ui.text_edit_singleline(folder);
                    if ui.button("Choose").raised().clicked()
                        && let Some(dir) = rfd::FileDialog::new()
                            .set_directory(data::expand(folder))
                            .pick_folder()
                    {
                        *folder = dir.display().to_string();
                    }
                });
                error_line(ui, p, error);
                let mut keep = true;
                actions(ui, |ui| {
                    if ui.button("Save").raised().clicked() {
                        let dir = data::expand(folder);
                        let saved = match (group, open) {
                            (Some(g), _) => self.engine.save_group_file(g, m, &dir),
                            (None, Some(i)) => self.engine.save_file(i, m, &dir),
                            (None, None) => Err("nothing open".into()),
                        };
                        match saved {
                            Ok(path) => {
                                self.status = format!("saved to {}", path.display());
                                keep = false;
                            }
                            Err(e) => *error = e,
                        }
                    }
                    if ui.button("Discard").raised().clicked() {
                        match (group, open) {
                            (Some(g), _) => self.engine.discard_group_file(g, m),
                            (None, Some(i)) => self.engine.discard_file(i, m),
                            (None, None) => {}
                        }
                        keep = false;
                    }
                    keep &= !ui.button("Later").raised().clicked();
                });
                keep
            }
            Dialog::Password(pw) => {
                ui.heading("Change password");
                ui.label(
                    "The data stays as it is; only the key slot changes. If you set a \
                     duress password, keep the new one far from it: a typo that hits the \
                     duress password erases everything.",
                );
                let (go, stay) = password_fields(ui, p, pw, "New password");
                if !go {
                    return stay;
                }
                if let Some(new) = pw.matching() {
                    match self.engine.change_password(&pw.current, &new) {
                        Ok(()) => {
                            self.dialog = Some(Dialog::Notice("Password changed.".into()));
                            return false;
                        }
                        Err(e) => pw.error = e,
                    }
                }
                true
            }
            Dialog::Duress(pw) => {
                ui.heading("Duress password");
                ui.label(
                    RichText::new(
                        "Entering the duress password at unlock silently erases everything \
                         and shows the first-run screen. It does NOT help if someone copied \
                         the disk first. The code is public, so they may know the feature. \
                         Destroying data after seizure can be a crime where you live.",
                    )
                    .color(p.warn),
                );
                let (go, stay) = password_fields(ui, p, pw, "Duress password (empty: off)");
                if !go {
                    return stay;
                }
                if let Some(new) = pw.matching() {
                    let duress = (!new.is_empty()).then_some(new.as_str());
                    match self.engine.set_duress(&pw.current, duress) {
                        Ok(done) => {
                            self.dialog = Some(Dialog::Notice(done));
                            return false;
                        }
                        Err(e) => pw.error = e,
                    }
                }
                true
            }
            Dialog::Bridges { text, error } => {
                ui.heading("Tor bridges");
                ui.label(
                    "For networks that block Tor. Get bridges at bridges.torproject.org or \
                     from @GetBridgesBot in Telegram, and paste them, one per line.",
                );
                ui.label(RichText::new("In use now:").color(p.dim));
                let now = self.engine.bridges();
                if now.is_empty() {
                    ui.label(RichText::new("  none: Tor connects directly").color(p.dim));
                }
                for b in now {
                    ui.label(
                        RichText::new(format!("  {}", clean_text(&b)))
                            .monospace()
                            .color(p.dim),
                    );
                }
                ui.add(
                    egui::TextEdit::multiline(&mut **text)
                        .hint_text("obfs4 192.0.2.1:443 …")
                        .desired_rows(4)
                        .desired_width(f32::INFINITY)
                        .font(egui::TextStyle::Monospace),
                );
                error_line(ui, p, error);
                let mut keep = true;
                let mut lines = None;
                actions(ui, |ui| {
                    if ui.button("Use these").raised().clicked() {
                        lines = Some(text.as_str().to_owned());
                    }
                    if ui.button("No bridges").raised().clicked() {
                        lines = Some(String::new());
                    }
                    keep = !ui.button("Cancel").raised().clicked();
                });
                if let Some(lines) = lines {
                    match self.engine.set_bridges(&lines) {
                        Ok(done) => {
                            self.dialog = Some(Dialog::Notice(done));
                            return false;
                        }
                        Err(e) => *error = e,
                    }
                }
                keep
            }
            Dialog::Wipe { typed, error } => {
                ui.heading("Wipe everything");
                ui.label(
                    "Erases keys, contacts and history from this device. No undo.\n\
                     WIPE deletes the account: contacts are told you left and the relay \
                     deletes your queues.\nMOVED (restored on another device): erases only \
                     this device and tells nobody.",
                );
                ui.horizontal(|ui| {
                    ui.label("Type WIPE or MOVED");
                    ui.text_edit_singleline(typed);
                });
                error_line(ui, p, error);
                let (go, stay) = buttons(ui, p, "Wipe");
                if go {
                    match typed.trim() {
                        "WIPE" => {
                            if self.engine.leave(false) {
                                self.dialog = Some(Dialog::Leaving);
                            }
                            return false;
                        }
                        "MOVED" => {
                            self.engine.leave(true);
                            return false;
                        }
                        _ => *error = "type WIPE or MOVED in capitals".into(),
                    }
                }
                stay
            }
            Dialog::Leaving => {
                ui.heading("Wipe everything");
                ui.label("Telling your contacts and the relay…");
                ui.spinner();
                true
            }
            Dialog::WipeAnyway(why) => {
                ui.heading("Wipe everything");
                ui.label(format!("{why}\nWipe without telling your contacts?"));
                let (go, stay) = buttons(ui, p, "Wipe anyway");
                if go {
                    self.engine.finish_wipe("");
                    return false;
                }
                stay
            }
            Dialog::News => {
                self.engine.news_seen();
                ui.heading("What's new");
                if let Some(v) = &self.engine.update {
                    ui.label(
                        RichText::new(format!(
                            "termchat.app {v} is out. Update the way you installed it: the \
                             installer, Homebrew, or the release page on GitHub."
                        ))
                        .color(p.accent),
                    );
                }
                egui::ScrollArea::vertical()
                    .max_height(360.0)
                    .show(ui, |ui| {
                        markdown(ui, p, news());
                    });
                !close_button(ui)
            }
            Dialog::Backup {
                path,
                password,
                again,
                duress,
                duress_again,
                error,
            } => {
                ui.heading("Back up your identity");
                ui.label(
                    "Your keys and contacts, without messages, in one file with its own \
                     password. Without a backup, a lost device means a lost identity. \
                     The duress password is optional: typing it on restore erases this \
                     copy instead of opening it.",
                );
                egui::Grid::new("backup").num_columns(2).show(ui, |ui| {
                    ui.label("Save to");
                    ui.add(
                        egui::TextEdit::singleline(path).hint_text("/Volumes/USB/termchat-backup"),
                    );
                    ui.end_row();
                    ui.label("Backup password");
                    ui.add(egui::TextEdit::singleline(&mut **password).password(true));
                    ui.end_row();
                    ui.label("Again");
                    ui.add(egui::TextEdit::singleline(&mut **again).password(true));
                    ui.end_row();
                    ui.label("Duress password (optional)");
                    ui.add(egui::TextEdit::singleline(&mut **duress).password(true));
                    ui.end_row();
                    ui.label("Repeat duress password");
                    ui.add(egui::TextEdit::singleline(&mut **duress_again).password(true));
                    ui.end_row();
                });
                error_line(ui, p, error);
                let (go, stay) = buttons(ui, p, "Write backup");
                if !go {
                    return stay;
                }
                if path.trim().is_empty() {
                    *error = "where should it go? A USB stick, for example".into();
                } else if **password != **again || **duress != **duress_again {
                    *error = "passwords do not match".into();
                } else {
                    let to = data::expand(path);
                    let duress = match duress.is_empty() {
                        true => None,
                        false => Some(duress.as_str()),
                    };
                    match self.engine.backup(&to, password, duress) {
                        Ok(()) => {
                            let warning = match duress {
                                Some(_) => "\nThe backup's duress password erases it on restore.",
                                None => "",
                            };
                            self.dialog = Some(Dialog::Notice(format!(
                                "Backup written to {}.\nMove it off this device: a wipe erases \
                                 it only while it stays at this path.{warning}",
                                to.display()
                            )));
                            return false;
                        }
                        Err(e) => *error = e,
                    }
                }
                true
            }
        }
    }
}

impl Passwords {
    /// The new password, once both fields agree.
    fn matching(&mut self) -> Option<Zeroizing<String>> {
        match self.new == self.again {
            true => Some(self.new.clone()),
            false => {
                self.error = "passwords do not match".into();
                None
            }
        }
    }
}

/// Current, new, repeat, the error and the buttons: (Save clicked, keep open).
fn password_fields(ui: &mut egui::Ui, p: &Pal, pw: &mut Passwords, new: &str) -> (bool, bool) {
    egui::Grid::new("passwords").num_columns(2).show(ui, |ui| {
        ui.label("Current password");
        ui.add(egui::TextEdit::singleline(&mut *pw.current).password(true));
        ui.end_row();
        ui.label(new);
        ui.add(egui::TextEdit::singleline(&mut *pw.new).password(true));
        ui.end_row();
        ui.label("Again");
        ui.add(egui::TextEdit::singleline(&mut *pw.again).password(true));
        ui.end_row();
    });
    error_line(ui, p, &pw.error);
    buttons(ui, p, "Save")
}

/// The tabs of the settings, in order.
const SETTINGS_TABS: [&str; 6] = [
    "Appearance",
    "Notifications",
    "Contacts and devices",
    "Security",
    "AI",
    "Emoji",
];

/// A section title in small capitals, like the Android app, and a rule.
fn section(ui: &mut egui::Ui, p: &Pal, title: &str) {
    ui.add_space(16.0);
    ui.label(
        RichText::new(title.to_uppercase())
            .small()
            .strong()
            .color(p.dim),
    );
    ui.separator();
}

/// A dialog's action row, on the right where the eye goes. Right to left:
/// the first button added is the rightmost, so the main action goes first.
fn actions<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add)
            .inner
    })
    .inner
}

fn close_clicked(ui: &mut egui::Ui) -> bool {
    ui.add(egui::Button::new("Close").min_size(egui::vec2(110.0, 32.0)))
        .raised()
        .raised()
        .clicked()
}

/// Close alone, in the bottom right corner of a dialog.
fn close_button(ui: &mut egui::Ui) -> bool {
    actions(ui, close_clicked)
}

fn hint(ui: &mut egui::Ui, p: &Pal, text: &str) {
    ui.label(RichText::new(text).small().color(p.dim));
}

/// A full-width button. True when clicked.
fn wide(ui: &mut egui::Ui, p: &Pal, text: &str) -> bool {
    let button = egui::Button::new(RichText::new(text).size(14.0))
        .fill(p.theirs)
        .stroke(egui::Stroke::new(1.0, p.line))
        .corner_radius(p.round(4));
    ui.add_sized([ui.available_width(), 36.0], button)
        .raised()
        .clicked()
}

/// ADR-068: the ends the form offers: the shared list, plus the current end
/// when it is none of them.
fn status_ends(engine: &termchat_engine::Engine) -> Vec<(String, Option<u64>)> {
    let mut ends: Vec<(String, Option<u64>)> = termchat_engine::engine::STATUS_DURATIONS
        .iter()
        .map(|(label, seconds)| ((*label).into(), *seconds))
        .collect();
    if let Some(until) = engine.my_status().and_then(|w| w.until) {
        let now = termchat_engine::engine::now();
        let standard = ends
            .iter()
            .any(|(_, d)| d.is_some_and(|d| now + d == until));
        if !standard {
            let left = termchat_engine::engine::span(until.saturating_sub(now));
            ends.push((format!("ends in {left}"), Some(until.saturating_sub(now))));
        }
    }
    ends
}

/// The main button and Cancel. Returns (main clicked, keep open).
fn buttons(ui: &mut egui::Ui, p: &Pal, main: &str) -> (bool, bool) {
    ui.add_space(10.0);
    actions(ui, |ui| {
        let width = 24.0 + 8.0 * main.chars().count() as f32;
        let go = crate::synth::button(ui, p, main, egui::vec2(width.max(110.0), 32.0)).clicked();
        let cancel = ui
            .add(egui::Button::new("Cancel").min_size(egui::vec2(100.0, 32.0)))
            .raised()
            .clicked();
        (go, !cancel)
    })
}

/// ADR-042: what an admin change does, for its confirmation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AdminChange {
    Make,
    Unmake,
    StepDown,
    /// Hand the group over; `true`: and leave it.
    HandOver(bool),
    MakeModerator,
    RemoveModerator,
}

/// One row of a list in a dialog: a framed line.
fn row(ui: &mut egui::Ui, p: &Pal, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(p.bg)
        .corner_radius(p.round(4))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(add);
        });
    ui.add_space(4.0);
}

/// One icon to pick: framed when chosen or under the pointer.
fn icon_tile(
    ui: &mut egui::Ui,
    p: &Pal,
    icon: termchat_engine::contact_icons::ContactIcon,
    chosen: bool,
) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(egui::vec2(40.0, 40.0), egui::Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, icon.name()));
    let hot = r.hovered() || r.has_focus();
    ui.painter().rect_filled(rect, 4, p.surface);
    if chosen || hot {
        let colour = if chosen { p.accent } else { p.text };
        ui.painter().rect_stroke(
            rect,
            4,
            egui::Stroke::new(1.0, colour),
            egui::StrokeKind::Inside,
        );
    }
    let glyph = egui::Rect::from_center_size(rect.center(), egui::vec2(18.0, 18.0));
    crate::sprites::contact_icon(ui.painter(), glyph, icon, p.text);
    r.on_hover_text(icon.name())
}

/// A square with a name's first letter, as in the contact list, or its icon.
fn avatar_letter(ui: &mut egui::Ui, p: &Pal, name: &str, icon: Option<&str>) {
    if let Some(icon) = icon.and_then(termchat_engine::contact_icons::ContactIcon::from_name) {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(28.0, 28.0), egui::Sense::hover());
        ui.painter().rect_filled(rect, 4, p.surface);
        let glyph = egui::Rect::from_center_size(rect.center(), egui::vec2(13.0, 13.0));
        crate::sprites::contact_icon(ui.painter(), glyph, icon, p.text);
        ui.add_space(4.0);
        return;
    }
    let letter: String = name
        .chars()
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .collect();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(28.0, 28.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 4, p.surface);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        letter,
        egui::FontId::proportional(13.0),
        p.text,
    );
    ui.add_space(4.0);
}

pub(crate) fn ai_notice(base_url: &str) -> (String, String) {
    let first = "AI, not a person. No end-to-end encryption to the AI.".to_string();
    let local = termchat_engine::Engine::validate_ai_endpoint(base_url)
        .map(|e| e.loopback)
        .unwrap_or(false);
    let second = if local {
        format!(
            "What you send here goes to the model server on this device at {base_url}. Check that the address really is local."
        )
    } else {
        let provider = match base_url {
            x if x == termchat_engine::ai::Preset::OpenRouter.base_url() => "OpenRouter",
            x if x == termchat_engine::ai::Preset::Gemini.base_url() => "Gemini",
            x if x == termchat_engine::ai::Preset::Ollama.base_url() => "Ollama",
            _ => "the chosen provider",
        };
        format!("What you send here goes to {provider} at {base_url}.")
    };
    (first, second)
}

fn error_line(ui: &mut egui::Ui, p: &Pal, error: &str) {
    if !error.is_empty() {
        ui.label(RichText::new(error).color(p.danger));
    }
}

/// Just enough Markdown for the changelog (as in the terminal client):
/// headings, bullets, **bold**, `code`, [links](as their text).
// No tables or code blocks; add them when the changelog uses them.
fn markdown(ui: &mut egui::Ui, p: &Pal, src: &str) {
    for para in src.split("\n\n") {
        let mut para = para.trim().to_string();
        if let Some(h) = para.strip_prefix("### ").or(para.strip_prefix("## ")) {
            ui.add_space(6.0);
            ui.label(RichText::new(h).heading().color(p.accent));
            continue;
        }
        while let Some(mid) = para.find("](") {
            let (Some(open), Some(close)) = (para[..mid].rfind('['), para[mid..].find(')')) else {
                break;
            };
            let label = para[open + 1..mid].to_string();
            para.replace_range(open..mid + close + 1, &label);
        }
        // A paragraph is a list when its first line is a bullet; wrapped
        // lines join their item.
        let mut items: Vec<String> = Vec::new();
        for line in para.lines() {
            match line.strip_prefix("- ") {
                Some(item) => items.push(format!("• {item}")),
                None => match items.last_mut() {
                    Some(last) => {
                        last.push(' ');
                        last.push_str(line.trim());
                    }
                    None => items.push(line.trim().to_string()),
                },
            }
        }
        for item in items {
            let mut job = egui::text::LayoutJob::default();
            let font = egui::FontId::proportional(14.0);
            for (i, code) in item.split('`').enumerate() {
                for (j, part) in code.split("**").enumerate() {
                    let color = if i % 2 == 1 {
                        p.accent
                    } else if j % 2 == 1 {
                        ui.visuals().strong_text_color()
                    } else {
                        ui.visuals().text_color()
                    };
                    let font = if i % 2 == 1 {
                        egui::FontId::monospace(13.0)
                    } else {
                        font.clone()
                    };
                    job.append(part, 0.0, egui::TextFormat::simple(font, color));
                }
            }
            ui.label(job);
            ui.add_space(3.0);
        }
    }
}

/// ADR-082: what adding `key` would do to its file now.
fn ssh_plan(key: &termchat_engine::ssh::SshKey) -> Result<termchat_engine::ssh::Change, String> {
    let dir = termchat_engine::ssh::ssh_dir().ok_or("no home folder to find ~/.ssh in")?;
    termchat_engine::ssh::read(&dir, key.file()).map(|now| termchat_engine::ssh::change(&now, key))
}
