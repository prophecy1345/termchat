//! Drawing. Every string that came from another person goes through `clean`.
//!
//! Look after herdr: the main area keeps the terminal's background, the theme
//! paints bars and windows, and whatever is under a window is dimmed.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Margin, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, Clear, List, ListItem, ListState, Padding, Paragraph, Scrollbar,
    ScrollbarOrientation, ScrollbarState, Wrap,
};
use termchat_core::proto::Invite;
use termchat_core::{fingerprint, safety_number};

use crate::app::{
    AI_TAB, AdminChange, App, Compose, Doc, Main, NEW_EVENT_KEY, NEW_POLL_KEY, PollTarget, Popup,
    ROW_KEY, SEARCH_ALL_LIMIT, Screen, Share, TAB_KEY, TABS, TOAST_KEY, Toast, Unlock, VimMode,
    VimTarget,
};
use crate::data::{Contact, Status, reaction_buckets};
use crate::engine;
use crate::form::Form;
use crate::input::Input;
use crate::settings::Settings;
use crate::theme::Palette;

/// The chat needs at least this much room next to the contact list, or the
/// list is hidden; Up/Down still switch chats.
const CHAT_MIN: u16 = 36;
/// Rows the message box grows to before it scrolls.
const INPUT_ROWS: usize = 5;

const HELP: &str = "\
Enter        send message
Up / Down    choose chat or channel, Enter opens a channel
Left / Right fold / expand channels (empty input or browsing the list)
Esc          return from the list without opening a channel
Ctrl+A       add contact (paste their invite)
Ctrl+O       show your invite
Ctrl+F       safety number: verify the contact (q shows it as a QR code)
Ctrl+Y       accept contact request
Ctrl+D       delete contact
Ctrl+B       block / unblock contact
Ctrl+X       report contact to the relay operator (and block)
Ctrl+R       rename contact (only on this device)
/help        input commands, // sends a literal /
Tab          complete /command or group @nickname
Ctrl+T       disappearing messages: off/5m/1h/1d/1w
Ctrl+E       no history: keep this chat in memory only
Ctrl+V       mute: off/1h/1d/always (no sound; unread still counts)
Ctrl+J       insert an emoji (packs: Ctrl+P, s, emoji tab)
Ctrl+L       send a file (up to 25 MiB)
Ctrl+G       save the newest received file
Ctrl+S       search this chat (on this device only)
Shift+Up     pick a message (or Ctrl+N): Enter answer, e edit, d delete,
             c copy text, l copy a link address, f forward, 1-7 react,
             m remind me, p add an .emoji.txt pack, u ask for a pack,
             P pin / unpin, b save a code block, Space mark,
             x delete marked here;
             Esc back to typing
Ctrl+P       menu: backup, password, duress, Tor, theme, mouse, wipe,
             g new group
In a group   Ctrl+R members (l log; admin: a invite, x remove, m admin,
             o moderator; moderator/admin: t timeout), Ctrl+T timer
             (admin), Ctrl+V mute, Ctrl+D leave; join from the admin's
             chat: Ctrl+Y
P            to the pinned message (nothing picked); pin bar click too
Ctrl+K       lock now (also after the idle time in settings)
Ctrl+Q       quit
? / F1       this help

PgUp / PgDn  scroll the chat (or the mouse wheel)
Alt+← / →    word left / right   Home / End   start / end
Ctrl+W       delete word         Ctrl+U       delete to start
F2–F5        bold, italic, strikethrough, inline code
F6–F10       code block, link, quote, list, new line
Mouse        click a contact, right-click for its actions;
             drag the list edge to resize; Shift+drag selects text

  ● unread   ? request   ! not verified   × blocked   - left
  ↻ needs a new invite (from before anonymous queues)
  … sending   ✓ on relay   ✗ failed

Need help now? You are not alone.
  Helplines in every country: https://findahelpline.com
  Emergency: 112 (EU), 911 (US)   Suicide & Crisis Lifeline (US): 988
  Samaritans (UK, IE): 116 123
  Human trafficking hotline (US): 1-888-373-7888";

const VIM_HELP: &str = "\n\nVim keys (only while enabled)
i / a       type
Enter       type; in the contact list, open the row
Esc         Normal mode; again cancels an answer or edit
h / l       contacts / history
j / k       down / up; with a picked message, move the pick
gg / G      first / last
Ctrl+D/U    half a page down / up in history
/           search
:           command line (/mute 1d and the like)
?           this key list (in Normal)
P           pinned message; with a pick, pin / unpin";

pub use crate::clean;

pub fn name(m: &Main, c: &Contact) -> String {
    m.engine.name(c)
}

pub(crate) use crate::engine::{age, span};

fn ai_notice(base_url: &str) -> (String, String) {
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

/// Cuts `s` to `w` columns, with "…" if anything was cut.
fn fit(s: &str, w: usize) -> String {
    if w == 0 {
        return String::new();
    }
    if Span::raw(s).width() <= w {
        return s.to_string();
    }
    let mut out = String::new();
    let mut used = 1; // The ellipsis always takes one column.
    for grapheme in Span::raw(s).styled_graphemes(Style::new()) {
        used += Span::raw(grapheme.symbol).width();
        if used > w {
            break;
        }
        out.push_str(grapheme.symbol);
    }
    out + "…"
}

/// Text on an accent background; the `terminal` theme has no panel colour.
fn on_accent(t: &Palette) -> Color {
    match t.panel_bg {
        Color::Reset => Color::Black,
        c => c,
    }
}

pub fn render(f: &mut Frame, app: &App) {
    let t = crate::theme::by_name(&app.settings.theme);
    // The theme's own background under everything, as in the desktop app;
    // "terminal" keeps the terminal's (`Color::Reset`).
    f.render_widget(
        Block::new().style(Style::new().bg(t.panel_bg).fg(t.text)),
        f.area(),
    );
    let mut h = app.hits.borrow_mut();
    *h = Hits::default();
    match &app.screen {
        Screen::Setup(s) => form(f, t, &mut h, s),
        Screen::Unlock(u) => unlock(f, t, &mut h, u),
        Screen::Main(m) => {
            main(f, t, &mut h, m, &app.settings);
            toasts(f, t, &mut h, &app.toasts, m.popup.is_none());
        }
    }
}

/// New-message cards stacked in the bottom-right corner, newest lowest.
/// Clickable only when no window is open, so a click cannot switch the
/// contact under a window (delete, report) that acts on it.
fn toasts(f: &mut Frame, t: &Palette, h: &mut Hits, toasts: &[Toast], clickable: bool) {
    let area = f.area();
    let w = area.width.min(44);
    let mut y = area.bottom().saturating_sub(2);
    for (i, toast) in (0..TOAST_KEY).zip(toasts).rev() {
        if y < area.y + 3 {
            break;
        }
        y -= 3;
        let card = Rect::new(area.right().saturating_sub(w + 1), y, w, 3);
        f.render_widget(Clear, card);
        let line = Line::from(vec![
            Span::styled("● ", Style::new().fg(t.accent)),
            Span::styled(
                fit(&toast.text, usize::from(w).saturating_sub(6)),
                Style::new().fg(t.text).add_modifier(Modifier::BOLD),
            ),
        ]);
        f.render_widget(
            Paragraph::new(line).block(
                Block::bordered()
                    .border_style(Style::new().fg(t.overlay0))
                    .padding(Padding::horizontal(1))
                    .style(Style::new().bg(t.panel_bg)),
            ),
            card,
        );
        if clickable {
            h.keys.push((card, key(KeyCode::F(TOAST_KEY + i))));
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupRow {
    pub id: [u8; 16],
    pub tree: bool,
    pub feed: Option<engine::GroupFeed>,
}

/// Where things were drawn in the last frame, for mouse clicks.
#[derive(Debug, Clone, Default)]
pub struct Hits {
    /// Contact rows, and the index of the first one shown.
    pub list: Rect,
    pub list_offset: usize,
    pub groups: Vec<GroupRow>,
    pub focus: usize,
    /// The column between the list and the chat, for resizing.
    pub edge: Option<u16>,
    pub history: Rect,
    /// How far the history can scroll up.
    pub max_scroll: usize,
    /// The open window, if any: clicks outside close it.
    pub window: Option<Rect>,
    /// The text area of the keys or manual window, and how far it scrolls.
    pub pager: Rect,
    pub pager_max: usize,
    /// Buttons and menu rows: a click is the key they stand for.
    pub keys: Vec<(Rect, KeyEvent)>,
    pub polls: Vec<(Rect, PollTarget)>,
    pub threads: Vec<(Rect, usize)>,
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::from(code)
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width);
    let h = h.min(area.height);
    Rect::new(
        area.x + (area.width - w) / 2,
        area.y + (area.height - h) / 2,
        w,
        h,
    )
}

/// A button: label, whether it is the primary action, and its key.
type Button<'a> = (&'a str, bool, KeyEvent);

/// A centred window on the panel colour: body, then a row of buttons.
/// Returns the body area, for callers that make lines clickable.
#[allow(clippy::too_many_arguments)]
fn window(
    f: &mut Frame,
    t: &Palette,
    h: &mut Hits,
    title: &str,
    body: Vec<Line<'_>>,
    buttons: &[Button],
    w: u16,
    danger: bool,
) -> Rect {
    window_rows(f, t, h, title, body, &[("", buttons)], w, danger)
}

/// A window whose buttons stand in rows, each after its label; a row must fit
/// the width, or the clickable spots miss their buttons.
#[allow(clippy::too_many_arguments)]
fn window_rows(
    f: &mut Frame,
    t: &Palette,
    h: &mut Hits,
    title: &str,
    mut body: Vec<Line<'_>>,
    rows: &[(&str, &[Button])],
    w: u16,
    danger: bool,
) -> Rect {
    let edge = if danger { t.red } else { t.accent };
    let mut spots = Vec::new();
    let rows: Vec<_> = rows.iter().filter(|(_, b)| !b.is_empty()).collect();
    if !rows.is_empty() {
        body.push(Line::from(""));
    }
    let label_width = rows.iter().map(|(l, _)| l.len()).max().unwrap_or(0);
    for (r, (label, buttons)) in rows.iter().enumerate() {
        let mut row = Vec::new();
        let mut x = 0;
        if label_width > 0 {
            let head = format!("{label:label_width$}  ");
            x = u16::try_from(head.len()).unwrap_or(u16::MAX);
            row.push(Span::styled(head, Style::new().fg(t.subtext0)));
        }
        for (label, primary, k) in buttons.iter() {
            let style = match primary {
                true => Style::new()
                    .bg(edge)
                    .fg(on_accent(t))
                    .add_modifier(Modifier::BOLD),
                false => Style::new().bg(t.surface0).fg(t.text),
            };
            let label = Span::styled(format!(" {label} "), style);
            let width = u16::try_from(label.width()).unwrap_or(u16::MAX);
            spots.push((r, x, width, *k));
            x += width + 2;
            row.push(label);
            row.push(Span::raw("  "));
        }
        body.push(Line::from(row));
    }
    let w = w.min(f.area().width);
    let text = Paragraph::new(body).wrap(Wrap { trim: false });
    let lines = u16::try_from(text.line_count(w.saturating_sub(4))).unwrap_or(u16::MAX);
    let area = centered(f.area(), w, lines.saturating_add(2));
    f.render_widget(Clear, area);
    f.render_widget(
        text.style(Style::new().bg(t.panel_bg).fg(t.text)).block(
            Block::bordered()
                .border_style(Style::new().fg(edge))
                .title(Span::styled(
                    format!(" {title} "),
                    Style::new().fg(t.text).add_modifier(Modifier::BOLD),
                ))
                .padding(Padding::horizontal(1)),
        ),
        area,
    );
    h.window = Some(area);
    // The rows are the last lines of the body.
    let first = area.y + lines + 1 - u16::try_from(rows.len()).unwrap_or(0);
    for (r, x, width, k) in spots {
        let y = first + u16::try_from(r).unwrap_or(0);
        h.keys
            .push((Rect::new(area.x + 2 + x, y, width, 1).intersection(area), k));
    }
    area.inner(Margin::new(2, 1))
}

/// Body line `row` of a window, clickable as `k`.
fn click_row(h: &mut Hits, body: Rect, row: usize, k: KeyEvent) {
    let y = body
        .y
        .saturating_add(u16::try_from(row).unwrap_or(u16::MAX));
    let r = Rect::new(body.x, y, body.width, 1).intersection(body);
    h.keys.push((r, k));
}

/// An input field `w` columns wide, scrolled so the cursor (a char index)
/// stays visible; the cursor is a reversed cell.
fn field(t: &Palette, value: &str, cursor: Option<usize>, w: usize) -> Line<'static> {
    let chars: Vec<char> = value.chars().collect();
    let at = cursor.unwrap_or(0);
    let start = (at + 1).saturating_sub(w);
    let shown: String = chars.iter().skip(start).take(w).collect();
    let style = Style::new().bg(t.surface0).fg(t.text);
    let mut spans = Vec::new();
    match cursor {
        Some(at) => {
            let mut it = shown.chars();
            let before: String = it.by_ref().take(at - start).collect();
            let under = it.next().map_or(" ".into(), String::from);
            spans.push(Span::styled(before, style));
            spans.push(Span::styled(under, style.add_modifier(Modifier::REVERSED)));
            spans.push(Span::styled(it.collect::<String>(), style));
        }
        None => spans.push(Span::styled(shown, style)),
    }
    let pad = w.saturating_sub(Line::from(spans.clone()).width());
    spans.push(Span::styled(" ".repeat(pad), style));
    Line::from(spans)
}

/// A field showing bullets instead of the secret.
fn secret_field(t: &Palette, value: &str, cursor: Option<usize>, w: usize) -> Line<'static> {
    field(t, &"•".repeat(value.chars().count()), cursor, w)
}

/// Lines like "Ctrl+A   add contact": the key part in the accent colour.
fn keyed<'a>(t: &Palette, text: &'a str) -> Vec<Line<'a>> {
    text.lines()
        .map(|l| match l.split_once("  ") {
            Some((key, rest)) if !key.is_empty() && !key.starts_with(' ') => Line::from(vec![
                Span::styled(key, Style::new().fg(t.accent).add_modifier(Modifier::BOLD)),
                Span::raw(format!("  {rest}")),
            ]),
            _ => Line::from(l),
        })
        .collect()
}

/// `/help`: command in the accent, its arguments dimmed, then what it does.
fn command_rows(t: &Palette) -> Vec<Line<'static>> {
    let name = Style::new().fg(t.accent).add_modifier(Modifier::BOLD);
    let args = Style::new().fg(t.overlay1);
    let row = |n: &str, a: &str, about: &str| {
        Line::from(vec![
            Span::styled(format!("{n:<8} "), name),
            Span::styled(format!("{a:<17} "), args),
            Span::styled(about.to_owned(), Style::new().fg(t.text)),
        ])
    };
    let mut lines: Vec<_> = crate::app::commands::help_rows()
        .map(|(n, a, about)| row(n, a, about))
        .collect();
    lines.push(Line::from(""));
    lines.push(row("//", "text", "send text that starts with /"));
    lines.push(row("Tab", "", "complete a command or an @name"));
    lines
}

/// Menu rows "k  label", the highlighted one on the selection colour.
fn menu_rows(t: &Palette, items: &[(char, String)], at: usize, w: usize) -> Vec<Line<'static>> {
    items
        .iter()
        .enumerate()
        .map(|(i, (k, label))| {
            let row = match i == at {
                true => Style::new().bg(t.selection_bg),
                false => Style::new(),
            };
            let text = format!("  {label}");
            let pad = w.saturating_sub(1 + Span::raw(&text).width());
            Line::from(vec![
                Span::styled(k.to_string(), row.fg(t.accent).add_modifier(Modifier::BOLD)),
                Span::styled(format!("{text}{}", " ".repeat(pad)), row.fg(t.text)),
            ])
        })
        .collect()
}

/// Any form, centred, over whatever is below (setup screen or a settings popup).
fn form(f: &mut Frame, t: &Palette, h: &mut Hits, form: &Form) {
    const W: u16 = 76;
    let mut lines: Vec<Line> = form
        .kind
        .info()
        .lines()
        .map(|l| Line::styled(l, Style::new().fg(t.subtext0)))
        .collect();
    if let Some(block) = form.blocks.first() {
        if form.blocks.len() > 1 {
            lines.push(Line::from("↑/↓ choose block"));
        }
        lines.extend(
            wrap(&block.label, usize::from(W) - 4, 0)
                .0
                .into_iter()
                .map(Line::from),
        );
    }
    for (i, ((label, secret), value)) in form.kind.labels().iter().zip(&form.fields).enumerate() {
        let focused = i == form.field;
        let style = match focused {
            true => Style::new().fg(t.accent).add_modifier(Modifier::BOLD),
            false => Style::new().fg(t.subtext0),
        };
        let cursor = focused.then(|| value.cursor_chars());
        let w = usize::from(W) - 4;
        lines.push(Line::from(""));
        lines.push(Line::styled(*label, style));
        lines.push(match secret {
            true => secret_field(t, value, cursor, w),
            false => field(t, value, cursor, w),
        });
    }
    if let Some(phrase) = &form.generated {
        lines.push(Line::from(""));
        lines.push(Line::styled(
            format!("Generated: {}  (write it down)", phrase.as_str()),
            Style::new().fg(t.green),
        ));
    }
    if !form.error.is_empty() {
        lines.push(Line::from(""));
        lines.push(Line::styled(form.error.as_str(), Style::new().fg(t.red)));
    }
    let danger = form.kind == crate::form::Kind::Wipe;
    let leave = match form.kind {
        crate::form::Kind::Setup => ("^q quit", false, ctrl('q')),
        _ => ("esc cancel", false, key(KeyCode::Esc)),
    };
    let buttons = [
        ("↵ continue", true, key(KeyCode::Enter)),
        ("tab next field", false, key(KeyCode::Tab)),
        leave,
    ];
    window(
        f,
        t,
        h,
        form.kind.title().trim(),
        lines,
        &buttons,
        W,
        danger,
    );
}

fn unlock(f: &mut Frame, t: &Palette, h: &mut Hits, u: &Unlock) {
    let mut lines = vec![
        Line::styled(
            "Password",
            Style::new().fg(t.accent).add_modifier(Modifier::BOLD),
        ),
        secret_field(t, &u.input, Some(u.input.cursor_chars()), 46),
    ];
    if !u.error.is_empty() {
        lines.push(Line::from(""));
        lines.push(Line::styled(u.error.as_str(), Style::new().fg(t.red)));
    }
    let buttons = [
        ("↵ unlock", true, key(KeyCode::Enter)),
        ("^q quit", false, ctrl('q')),
    ];
    window(f, t, h, "termchat.app · locked", lines, &buttons, 50, false);
}

fn main(f: &mut Frame, t: &Palette, h: &mut Hits, m: &Main, settings: &Settings) {
    let area = f.area();
    let [body, bar] = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(area);
    let chat = match m.thread.is_none() && area.width >= settings.sidebar + CHAT_MIN {
        true => {
            let [list, chat] =
                Layout::horizontal([Constraint::Length(settings.sidebar), Constraint::Min(1)])
                    .areas(body);
            sidebar(f, t, h, m, list);
            chat
        }
        false => body,
    };
    chat_pane(f, t, h, m, chat, settings.show_formatting);
    status_bar(f, t, h, m, bar, settings);

    if let Some(popup) = &m.popup {
        f.buffer_mut()
            .set_style(area, Style::new().add_modifier(Modifier::DIM));
        popup_pane(f, t, h, m, popup, settings);
    }
}

pub(crate) fn sidebar(f: &mut Frame, t: &Palette, h: &mut Hits, m: &Main, area: Rect) {
    let edge = Block::new()
        .borders(Borders::RIGHT)
        .border_style(Style::new().fg(t.surface_dim));
    let inner = edge.inner(area);
    f.render_widget(edge, area);
    h.edge = Some(area.right().saturating_sub(1));
    let [head, list, foot] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .areas(inner);
    let muted = Style::new().fg(t.overlay0);
    f.render_widget(
        Paragraph::new(Line::styled(
            " contacts",
            muted.add_modifier(Modifier::BOLD),
        )),
        head,
    );

    let width = usize::from(list.width);
    let items: Vec<ListItem> = m
        .engine
        .data
        .contacts
        .iter()
        .take(m.engine.data.people())
        .enumerate()
        .map(|(i, c)| {
            let request = m.engine.is_request(&c.key);
            let (mark, colour) = match () {
                _ if c.blocked => ("×", t.red),
                _ if c.left => ("-", t.overlay0),
                _ if request => ("?", t.yellow),
                _ if m.engine.needs_invite(c) => ("↻", t.peach),
                _ if c.unread > 0 => ("●", t.accent),
                _ if c.ai => (" ", t.overlay0),
                _ if c.notes => ("✎", t.teal),
                _ if !c.verified => ("!", t.peach),
                _ if c.pinned => ("^", t.accent),
                _ => (" ", t.overlay0),
            };
            let badge = match c.unread {
                0 => String::new(),
                1..=99 => c.unread.to_string(),
                _ => "99+".into(),
            };
            // Muted: a dim ~ before the count; the terminal keeps text for icons.
            // ADR-068: z when they ask not to be disturbed.
            let quiet = match (
                crate::engine::muted(c.muted_until),
                m.engine.status_of(c).is_some_and(|w| w.dnd),
            ) {
                (true, true) => "~z".to_string(),
                (true, false) => "~".into(),
                (false, true) => "z".into(),
                (false, false) => String::new(),
            };
            let icon = ascii_icon(c.icon.as_deref());
            let label = fit(
                &name(m, c),
                width.saturating_sub(5 + icon.len() + quiet.len() + badge.len()),
            );
            let pad = width.saturating_sub(
                4 + icon.len() + Span::raw(&label).width() + quiet.len() + badge.len(),
            );
            let style = match (i == m.selected, c.archived) {
                (true, _) => Style::new().fg(t.text).add_modifier(Modifier::BOLD),
                (false, true) => Style::new().fg(t.overlay0),
                (false, false) => Style::new().fg(t.subtext0),
            };
            ListItem::new(Line::from(vec![
                Span::styled(format!(" {mark} "), Style::new().fg(colour)),
                Span::styled(icon, Style::new().fg(t.overlay1)),
                Span::styled(label, style),
                Span::raw(" ".repeat(pad)),
                Span::styled(quiet, Style::new().fg(t.overlay0)),
                Span::styled(
                    badge,
                    Style::new().fg(t.accent).add_modifier(Modifier::BOLD),
                ),
            ]))
        })
        .collect();
    // ADR-027: groups follow the contacts, marked #, with their size.
    let n = m.engine.data.people();
    let mut items = items;
    let mut open = m.to_row(m.selected);
    for (gi, g) in m.engine.data.groups.iter().enumerate() {
        let rows = m.engine.channel_rows(gi);
        let tree = rows.len() > 1;
        let folded = m.folded_groups.contains(&g.id);
        let header = GroupRow {
            id: g.id,
            tree,
            feed: None,
        };
        h.groups.push(header);
        if n + gi == m.selected {
            open = items.len();
        }
        let mark = if !tree {
            " # "
        } else if folded {
            " > "
        } else {
            " v "
        };
        let colour = match (g.left, g.unread > 0) {
            (true, _) => t.overlay0,
            (false, true) => t.accent,
            (false, false) => t.mauve,
        };
        let badge = match g.unread {
            0 => format!("{}", g.members().len()),
            u => format!("{}·{u}", g.members().len()),
        };
        let quiet = if crate::engine::muted(g.muted_until) {
            "~"
        } else {
            ""
        };
        let icon = ascii_icon(g.icon.as_deref());
        let label = fit(
            &clean(g.name()),
            width.saturating_sub(5 + icon.len() + quiet.len() + badge.len()),
        );
        let pad = width
            .saturating_sub(4 + icon.len() + Span::raw(&label).width() + quiet.len() + badge.len());
        let style = match n + gi == m.selected {
            true => Style::new().fg(t.text).add_modifier(Modifier::BOLD),
            false => Style::new().fg(t.subtext0),
        };
        items.push(ListItem::new(Line::from(vec![
            Span::styled(mark, Style::new().fg(colour)),
            Span::styled(icon, Style::new().fg(t.overlay1)),
            Span::styled(label, style),
            Span::raw(" ".repeat(pad)),
            Span::styled(quiet, Style::new().fg(t.overlay0)),
            Span::styled(badge, Style::new().fg(t.overlay1)),
        ])));
        if tree && !folded {
            for (feed, c) in rows {
                h.groups.push(GroupRow {
                    feed: Some(feed),
                    ..header
                });
                let active = n + gi == m.selected && m.feed == feed;
                if active {
                    open = items.len();
                }
                let name = if c.former {
                    "Earlier channels".into()
                } else {
                    format!("#{}", clean(&c.name))
                };
                let quiet = engine::muted(g.muted_until) || engine::muted(c.mute_until);
                let mut badge = if quiet { "~".to_owned() } else { String::new() };
                if c.unread > 0 {
                    badge.push_str(&c.unread.to_string());
                }
                let label = fit(&name, width.saturating_sub(6 + badge.len()));
                let pad = width.saturating_sub(5 + Span::raw(&label).width() + badge.len());
                let style = if active {
                    Style::new().fg(t.text).add_modifier(Modifier::BOLD)
                } else {
                    Style::new().fg(t.subtext0)
                };
                items.push(ListItem::new(Line::from(vec![
                    Span::styled(format!("    {label}"), style),
                    Span::raw(" ".repeat(pad)),
                    Span::styled(
                        badge,
                        if quiet {
                            muted
                        } else {
                            Style::new().fg(t.accent)
                        },
                    ),
                ])));
            }
        }
    }
    if items.is_empty() {
        f.render_widget(
            Paragraph::new(Line::styled(" no contacts yet", muted)),
            list,
        );
    } else {
        // ADR-046 amendment 1: Notes on top, apart from the people.
        if let Some(n) = m.engine.notes() {
            let notes = items.remove(n);
            items.insert(0, notes);
        }
        h.focus = m
            .tree_cursor
            .and_then(|cursor| h.groups.iter().position(|r| *r == cursor))
            .map_or(open, |i| n + i);
        if h.focus != open
            && let Some(item) = items.get_mut(open)
        {
            *item = item.clone().style(Style::new().bg(t.active_row_bg));
        }
        let mut state = ListState::default().with_selected(Some(h.focus));
        f.render_stateful_widget(
            List::new(items).highlight_style(Style::new().bg(if h.focus == open {
                t.active_row_bg
            } else {
                t.surface_dim
            })),
            list,
            &mut state,
        );
        h.list = list;
        h.list_offset = state.offset();
    }

    let add = Rect::new(foot.x, foot.y, 6, 1).intersection(foot);
    let menu = Rect::new(foot.right().saturating_sub(7), foot.y, 7, 1).intersection(foot);
    h.keys.push((add, ctrl('a')));
    h.keys.push((menu, ctrl('p')));
    f.render_widget(Paragraph::new(Line::styled(" + add", muted)), foot);
    f.render_widget(
        Paragraph::new(Line::styled("≡ menu ", muted)).alignment(Alignment::Right),
        foot,
    );
}

/// Columns a tab takes in the message box.
const TAB: usize = 4;

/// Breaks `s` into rows of at most `w` columns, by character, and finds the
/// row and column of the cursor (a char index).
fn wrap(s: &str, w: usize, cursor: usize) -> (Vec<String>, (usize, usize)) {
    let w = w.max(2);
    let mut rows = vec![String::new()];
    let mut col = 0;
    let mut at = None;
    for (i, c) in s.chars().enumerate() {
        if c == '\n' {
            if i == cursor {
                at = Some((rows.len() - 1, col));
            }
            rows.push(String::new());
            col = 0;
            continue;
        }
        let cw = if c == '\t' {
            TAB
        } else {
            Span::raw(c.to_string()).width()
        };
        if col + cw > w {
            rows.push(String::new());
            col = 0;
        }
        if i == cursor {
            at = Some((rows.len() - 1, col));
        }
        if let Some(r) = rows.last_mut() {
            match c {
                '\t' => r.push_str(&" ".repeat(TAB)),
                c => r.push(c),
            }
        }
        col += cw;
    }
    if at.is_none() && col >= w {
        rows.push(String::new());
        col = 0;
    }
    let at = at.unwrap_or((rows.len() - 1, col));
    (rows, at)
}

fn chat_pane(
    f: &mut Frame,
    t: &Palette,
    h: &mut Hits,
    m: &Main,
    area: Rect,
    show_formatting: bool,
) {
    let typed = wrap(
        &m.input,
        usize::from(area.width.saturating_sub(4)),
        m.input.cursor_chars(),
    );
    let shown = typed.0.len().min(INPUT_ROWS);
    let ai_head = m.current().is_some_and(|c| c.ai);
    // ADR-064: the pinned message gets a line of the head when it shows.
    let pin = m.pinned();
    let pin_head = pin.is_some();
    let rows = 1 + u16::from(ai_head) + u16::from(pin_head);
    let [head, history, input] = Layout::vertical([
        Constraint::Length(rows),
        Constraint::Min(1),
        Constraint::Length(u16::try_from(shown).unwrap_or(1) + 2),
    ])
    .areas(area);
    let bar = Style::new().bg(t.panel_bg).fg(t.text);
    let bold = Style::new().fg(t.text).add_modifier(Modifier::BOLD);

    let group = m.current_group();
    let chat = m.current();
    if chat.is_none() && group.is_none() {
        f.render_widget(
            Paragraph::new(Line::styled(" termchat.app", bold)).style(bar),
            head,
        );
        let key = Style::new().fg(t.accent).add_modifier(Modifier::BOLD);
        let lines = vec![
            Line::styled("No contacts yet.", bold),
            Line::from(""),
            Line::from(vec![
                Span::styled("Ctrl+O", key),
                Span::raw("  show your invite, send it to a friend"),
            ]),
            Line::from(vec![
                Span::styled("Ctrl+A", key),
                Span::raw("  add a friend from their invite"),
            ]),
        ];
        let [_, mid, _] = Layout::vertical([
            Constraint::Fill(1),
            Constraint::Length(4),
            Constraint::Fill(1),
        ])
        .areas(history);
        f.render_widget(Paragraph::new(lines).alignment(Alignment::Center), mid);
        return input_bar(f, t, m, input, typed);
    }

    let them = chat.map(|c| name(m, c)).unwrap_or_default();
    let mut title = Vec::new();
    let mut flag = |text: String, colour: Color| {
        title.push(Span::styled(format!("   {text}"), Style::new().fg(colour)));
    };
    // ADR-027: a group's title, its size, its timer, and whether we lead it.
    if let Some(g) = group {
        let n = g.members().len();
        flag(
            format!("{n} member{}", if n == 1 { "" } else { "s" }),
            t.overlay1,
        );
        if let Some(s) = g.timer() {
            flag(format!("⏱ {}", span(u64::from(s))), t.teal);
        }
        if crate::engine::muted(g.muted_until) {
            flag(
                format!("muted {}", crate::engine::mute_label(g.muted_until)),
                t.overlay0,
            );
        }
        if g.is_admin() {
            let main = g.main_admin() == Some(m.engine.me());
            flag(if main { "main admin" } else { "admin" }.into(), t.mauve);
        }
        if g.left {
            flag("you are no longer in this group".into(), t.overlay0);
        }
        // ADR-038: why its messages are not here yet.
        let at = m.engine.data.groups.iter().position(|x| x.id == g.id);
        if at.is_some_and(|at| m.engine.group_connecting(at)) {
            flag("connecting…".into(), t.yellow);
        }
        // ADR-074: with one channel the header stays as it was.
        if at.is_some_and(|gi| m.engine.channels_offered(gi)) {
            let rows = m.channel_rows();
            if let Some((_, c)) = rows.iter().find(|(f, _)| *f == m.feed) {
                let name = match m.feed {
                    termchat_engine::engine::GroupFeed::Former => clean(&c.name),
                    _ => format!("#{}", clean(&c.name)),
                };
                flag(name, t.teal);
            }
            let elsewhere: usize = rows
                .iter()
                .filter(|(f, _)| *f != m.feed)
                .map(|(_, c)| c.unread)
                .sum();
            if elsewhere > 0 {
                flag(format!("{elsewhere} unread in other channels"), t.peach);
            }
            flag("Ctrl+R c channels".into(), t.overlay0);
        }
        flag("Ctrl+R members".into(), t.overlay0);
    }
    if let Some(c) = chat {
        if let Some(p) = m.engine.profile_of(c) {
            flag(format!("incognito as {}", clean(&p.nickname)), t.mauve);
        }
        if m.engine.is_request(&c.key) {
            flag("request: Ctrl+Y accept, Ctrl+D reject".into(), t.peach);
        }
        // ADR-038: why its messages are not here yet.
        if m.engine.chat_connecting(&c.key) {
            flag("connecting…".into(), t.yellow);
        }
        if c.notes {
            let shown = match &m.note_filter {
                crate::engine::NoteFilter::All => String::new(),
                crate::engine::NoteFilter::Favorites => " · favorites".into(),
                crate::engine::NoteFilter::Links => " · links".into(),
                crate::engine::NoteFilter::Tag(t) => format!(" · #{}", clean(t)),
            };
            flag(format!("only on your devices{shown} (Ctrl+P, f)"), t.teal);
        } else if !c.verified {
            flag("! not verified (Ctrl+F)".into(), t.peach);
        }
        if let Some(s) = c.expires_in {
            flag(format!("⏱ {}", span(u64::from(s))), t.teal);
        }
        if c.no_history {
            flag("no history".into(), t.mauve);
        }
        if crate::engine::muted(c.muted_until) {
            flag(
                format!("muted {}", crate::engine::mute_label(c.muted_until)),
                t.overlay0,
            );
        }
        if let Some(w) = m.engine.status_of(c) {
            flag(termchat_engine::engine::status_label(w), t.teal);
        }
        let waiting = c.hidden.len() + c.held_back as usize;
        if waiting > 0 {
            flag(
                format!("{waiting} hidden until you accept (Ctrl+Y)"),
                t.yellow,
            );
        }
        if m.engine.data.group_invites.iter().any(|i| i.from == c.key) {
            flag("group invite: Ctrl+Y join".into(), t.yellow);
        }
    }
    let head_name = match group {
        Some(g) => format!(" # {}", clean(g.name())),
        None => format!(" {them}"),
    };
    title.insert(0, Span::styled(head_name, bold));
    f.render_widget(Paragraph::new(Line::from(title)).style(bar), head);
    if ai_head && head.height > 1 {
        // ADR-059: one line, all three facts: an AI, no end-to-end
        // encryption, where the text goes.
        let base = m
            .engine
            .ai_settings_at(m.selected)
            .map(|s| s.base_url)
            .unwrap_or_default();
        let host = termchat_engine::Engine::validate_ai_endpoint(&base)
            .map(|e| e.host)
            .unwrap_or(base);
        let text = format!(" AI · NOT END-TO-END ENCRYPTED · {host}");
        let line = Rect::new(head.x, head.y + 1, head.width, 1);
        f.render_widget(
            Paragraph::new(Line::styled(text, Style::new().fg(t.peach))).style(bar),
            line,
        );
    }
    if let (Some((_, text)), true) = (pin, pin_head) {
        let line = Rect::new(head.x, head.y + 1 + u16::from(ai_head), head.width, 1);
        let preview = fit(
            text.lines().next().unwrap_or_default(),
            usize::from(head.width).saturating_sub(14),
        );
        let row = Line::from(vec![
            Span::styled(" pinned: ", Style::new().fg(t.accent)),
            Span::styled(preview, Style::new().fg(t.text)),
            Span::styled("  P jumps", Style::new().fg(t.overlay0)),
        ]);
        f.render_widget(Paragraph::new(row).style(bar), line);
        if m.popup.is_none() {
            h.keys.push((line, key(KeyCode::Char('P'))));
        }
    }
    if !m.replies_only() && group.is_some_and(|g| !g.left) && head.width >= 34 {
        let poll = Rect::new(head.right() - 22, head.y, 10, 1);
        let event = Rect::new(head.right() - 11, head.y, 11, 1);
        f.render_widget(
            Paragraph::new(" New poll ").style(Style::new().bg(t.surface0).fg(t.accent)),
            poll,
        );
        f.render_widget(
            Paragraph::new(" New event ").style(Style::new().bg(t.surface0).fg(t.accent)),
            event,
        );
        if m.popup.is_none() {
            h.keys.push((poll, key(KeyCode::F(NEW_POLL_KEY))));
            h.keys.push((event, key(KeyCode::F(NEW_EVENT_KEY))));
        }
    }
    let msgs: &[crate::data::Msg] = match (chat, group) {
        (Some(c), _) => &c.messages,
        (None, Some(g)) => &g.messages,
        _ => &[],
    };
    // Gathered once: a long history would scan every reaction per message.
    let reactions = group.map(|g| g.reactions_by_message()).unwrap_or_default();
    let author = |msg: &crate::data::Msg| match (group, msg.author) {
        (Some(g), Some(who)) => g.display_name_of(&who).unwrap_or_else(|| "someone".into()),
        _ => them.clone(),
    };

    // Messages in groups, like most chat apps: name and age over a run of
    // messages from one side, so wrapped text stays flush left.
    let muted = Style::new().fg(t.overlay0);
    let pane = history.inner(Margin::new(1, 1));
    let width = usize::from(pane.width).max(1);
    let mut lines: Vec<Line> = Vec::new();
    let mut poll_links = Vec::new();
    let group_index = m.group_index();
    let mut prev: Option<&crate::data::Msg> = None;
    let mut picked_line = None;
    let in_notes = m.current().is_some_and(|c| c.notes);
    // W2: a group's thread answers live in the thread, not in the list.
    let visible: Vec<(usize, &crate::data::Msg)> = match (m.thread, m.threads.as_ref()) {
        (Some(key), _) => m
            .thread_rows(key)
            .into_iter()
            .filter_map(|n| msgs.get(n).map(|msg| (n, msg)))
            .collect(),
        (None, Some(index)) => msgs
            .iter()
            .enumerate()
            .filter(|(n, _)| !index.in_thread(*n) && m.in_feed(*n))
            .collect(),
        (None, None) => msgs
            .iter()
            .enumerate()
            .filter(|(n, _)| m.in_feed(*n))
            .collect(),
    };
    // Inside a thread a quote of its first message says nothing new.
    let thread_root = m
        .thread
        .and_then(|_| visible.first())
        .and_then(|(_, root)| root.id);
    let mut thread_links = Vec::new();
    for (n, msg) in visible {
        // ADR-046 amendment 1: only the notes the filter shows.
        if in_notes && !crate::engine::note_shown(msg, &m.note_filter) {
            continue;
        }
        let file = match &msg.file {
            Some(f) if !msg.mine && f.complete() && f.held() => {
                Some(clean(&format!("▤ {} · unsaved, Ctrl+G", f.label())))
            }
            Some(f) if !msg.mine && f.offered() => Some(clean(&format!("▤ {}, Ctrl+G", f.label()))),
            // A text mark for a document: the terminal draws no sprites.
            Some(f) => Some(clean(&format!("▤ {}", f.label()))),
            // ADR-077: how to open their secret, until it is opened.
            None if !msg.mine && matches!(msg.once, Some(crate::data::Once::Held(_))) => {
                Some("Secret · pick it, Enter to open once".into())
            }
            None => None,
        };
        if msg.status == Status::System {
            let text = file.unwrap_or_else(|| crate::engine::clean_text(&msg.text));
            lines.push(Line::styled(text, muted.add_modifier(Modifier::ITALIC)));
            prev = None;
            continue;
        }
        let same = prev.is_some_and(|p| {
            p.mine == msg.mine && p.author == msg.author && msg.at.saturating_sub(p.at) < 300
        });
        if !same {
            if !lines.is_empty() {
                lines.push(Line::from(""));
            }
            let (who, colour) = match msg.mine {
                true => ("you".to_string(), t.accent),
                false => {
                    let colour = msg.author.map_or(t.mauve, |k| name_colour(t, &k));
                    (author(msg), colour)
                }
            };
            lines.push(Line::from(vec![
                Span::styled(who, Style::new().fg(colour).add_modifier(Modifier::BOLD)),
                Span::styled(format!("  {}", age(msg.at)), muted),
            ]));
        }
        prev = Some(msg);
        // ADR-025: the picked message stands out, answers show what they answer.
        let marked = msg.id.is_some_and(|id| {
            m.marked.contains(&termchat_core::proto::Ref {
                id,
                theirs: !msg.mine,
            })
        });
        let row = match (m.picked == Some(n), marked) {
            (true, _) => {
                picked_line = Some(lines.len());
                let row = Style::new().bg(t.selection_bg);
                if marked {
                    row.add_modifier(Modifier::BOLD)
                } else {
                    row
                }
            }
            (false, true) => Style::new().add_modifier(Modifier::REVERSED),
            (false, false) => Style::new(),
        };
        if let Some(r) = msg.reply_to.filter(|r| Some(r.id) != thread_root) {
            // In a group the author bound on arrival names it (ADR-062).
            let quoted = msgs.iter().find(|q| {
                !q.deleted
                    && match group {
                        Some(_) => msg.quotes_in_group(q),
                        None => q.id == Some(r.id) && q.mine != r.theirs,
                    }
            });
            let quote = match quoted {
                Some(q) if show_formatting && q.file.is_none() && q.poll.is_none() => {
                    let (lines, _) =
                        message_lines(t, &q.text, width.saturating_sub(2).max(1), true);
                    lines.into_iter().next().unwrap_or_default().spans
                }
                Some(q) => vec![Span::raw(fit(
                    &clean(q.text.split('\n').next().unwrap_or_default()),
                    60,
                ))],
                None => vec![Span::styled("message no longer here", Modifier::ITALIC)],
            };
            let arrow = Span::styled("↳ ", Style::new().fg(t.accent));
            let mut line = Line::from(arrow).style(row.patch(muted));
            line.spans.extend(quote);
            lines.push(line);
        }
        if msg.deleted {
            let gone = muted.add_modifier(Modifier::ITALIC);
            let removed = msg.removed_by.map(|key| {
                let who = group
                    .and_then(|g| g.display_name_of(&key))
                    .unwrap_or_else(|| "someone".into());
                format!("Message removed by {who}")
            });
            lines.push(
                Line::styled(removed.unwrap_or_else(|| "message deleted".into()), gone).style(row),
            );
            if m.thread.is_none()
                && let Some(line) = thread_line(t, m.threads.as_ref(), n, width)
            {
                thread_links.push((lines.len(), n));
                lines.push(line);
            }
            continue;
        }
        let (mut body, code_last) = match file {
            Some(text) => (vec![Line::from(text)], false),
            None => message_lines(t, &msg.text, width, show_formatting && msg.poll.is_none()),
        };
        // Keep status marks off the clipped code row.
        let mut last = if code_last {
            Line::default()
        } else {
            body.pop().unwrap_or_default()
        };
        let row = row.fg(t.text);
        lines.extend(body.into_iter().map(|line| line.style(row)));
        let spans = &mut last.spans;
        if msg.edited {
            spans.push(Span::styled(" (edited)", muted));
        }
        match &msg.status {
            Status::Queued | Status::Sending(_) => spans.push(Span::styled(" …", muted)),
            // ADR-041: delivered, and read in the accent colour.
            Status::Sent if msg.read => spans.push(Span::styled(" ✓✓", Style::new().fg(t.accent))),
            Status::Sent if msg.delivered => spans.push(Span::styled(" ✓✓", muted)),
            Status::Sent => spans.push(Span::styled(" ✓", muted)),
            Status::Failed(why) => {
                spans.push(Span::styled(format!(" ✗ {why}"), Style::new().fg(t.red)))
            }
            _ => {}
        }
        // In a group: each reaction once, with how many chose it.
        if let Some(list) = msg.id.and_then(|id| reactions.get(&id)) {
            for (r, who) in reaction_buckets(list) {
                spans.extend([Span::raw("  "), reaction(t, r)]);
                if who.len() > 1 {
                    spans.push(Span::styled(who.len().to_string(), muted));
                }
            }
        }
        // ADR-046 amendment 1: in Notes our reaction is a star.
        if in_notes {
            if msg.my_reaction.is_some() {
                spans.extend([
                    Span::raw("  "),
                    Span::styled("starred", Style::new().fg(t.yellow)),
                ]);
            }
        } else {
            // Theirs, then ours; the same one twice shows once with a 2.
            match (msg.their_reaction, msg.my_reaction) {
                (Some(a), Some(b)) if a == b => {
                    spans.extend([Span::raw("  "), reaction(t, a), Span::styled("2", muted)]);
                }
                (a, b) => {
                    for r in [a, b].into_iter().flatten() {
                        spans.extend([Span::raw("  "), reaction(t, r)]);
                    }
                }
            }
        }
        if !code_last || !spans.is_empty() {
            lines.push(last.style(row));
        }
        if let (Some(g), Some(group), Some(id)) = (group_index, group, msg.id)
            && let Some(poll) = m.engine.group_poll(g, n)
        {
            for option in &poll.options {
                lines.push(
                    poll_option(t, option, poll.voters, "", &clean(&option.text), width).style(row),
                );
            }
            poll_links.push((
                lines.len(),
                PollTarget {
                    group: group.id,
                    author: msg.author,
                    id,
                },
            ));
            let link = if poll.closed {
                "Poll closed · View poll"
            } else {
                "Open poll"
            };
            lines.push(Line::styled(fit(link, width), Style::new().fg(t.accent)));
        }
        if let (Some(g), Some(group), Some(id)) = (group_index, group, msg.id)
            && let Some(event) = m.engine.group_event(g, n)
        {
            let time = engine::event_time::show_event_time(event.starts_at);
            let mut first = format!(
                "{time} · going {} · maybe {} · can't go {}",
                event.going.len(),
                event.maybe.len(),
                event.cant_go.len()
            );
            if event.cancelled {
                first.push_str(" · cancelled");
            } else if event.changed {
                first.push_str(" · time changed");
            }
            if event.reminder.is_some() {
                first.push_str(" · reminder set");
            }
            lines.push(Line::styled(fit(&first, width), Style::new().fg(t.accent)));
            for (label, answers) in [
                ("Going", &event.going),
                ("Maybe", &event.maybe),
                ("Can't go", &event.cant_go),
            ] {
                if !answers.is_empty() {
                    let names = answers
                        .iter()
                        .map(|answer| answer.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    lines.push(Line::from(fit(&format!("{label}: {names}"), width)));
                }
            }
            if let Some(place) = event.place {
                lines.push(Line::from(fit(&place, width)));
            }
            poll_links.push((
                lines.len(),
                PollTarget {
                    group: group.id,
                    author: msg.author,
                    id,
                },
            ));
            lines.push(Line::styled(
                fit("Open event", width),
                Style::new().fg(t.accent),
            ));
        }
        if m.thread.is_none()
            && let Some(line) = thread_line(t, m.threads.as_ref(), n, width)
        {
            thread_links.push((lines.len(), n));
            lines.push(line);
        }
    }

    // Bottom-anchored: `scroll` counts rows up from the newest one.
    let rows = |lines: &[Line<'static>]| {
        Paragraph::new(lines.to_vec())
            .wrap(Wrap { trim: false })
            .line_count(pane.width)
    };
    // A picked message is always in view.
    let picked_row = picked_line.map(|at| rows(&lines[..at]));
    thread_links.sort();
    let mut all_links = poll_links
        .iter()
        .map(|(row, target)| (*row, Some(*target), None))
        .collect::<Vec<_>>();
    all_links.extend(thread_links.iter().map(|(row, n)| (*row, None, Some(*n))));
    all_links.sort_by_key(|(row, _, _)| *row);
    let mut last = 0;
    let mut link_row = 0;
    let mut converted_threads = Vec::new();
    let mut poll_positions = Vec::new();
    for (at, poll, thread) in all_links {
        link_row += rows(&lines[last..at]);
        last = at;
        if let Some(target) = poll {
            poll_positions.push((link_row, target));
        }
        if let Some(n) = thread {
            converted_threads.push((link_row, n));
        }
    }
    let poll_links = poll_positions;
    let text = Paragraph::new(lines).wrap(Wrap { trim: false });
    let total = text.line_count(pane.width);
    let max = total.saturating_sub(usize::from(pane.height));
    let mut top = max - m.scroll.min(max);
    if let Some(row) = picked_row {
        let height = usize::from(pane.height).max(1);
        top = top.min(row).max((row + 2).saturating_sub(height)).min(max);
    }
    let scroll = max - top;
    f.render_widget(
        text.scroll((u16::try_from(top).unwrap_or(u16::MAX), 0)),
        pane,
    );
    h.history = pane;
    h.max_scroll = max;
    for (row, target) in poll_links {
        if let Some(y) = row.checked_sub(top).and_then(|n| u16::try_from(n).ok())
            && y < pane.height.saturating_sub(u16::from(m.picked.is_some()))
        {
            h.polls
                .push((Rect::new(pane.x, pane.y + y, pane.width, 1), target));
        }
    }
    for (row, target) in converted_threads {
        if let Some(y) = row.checked_sub(top).and_then(|n| u16::try_from(n).ok())
            && y < pane.height.saturating_sub(u16::from(m.picked.is_some()))
        {
            h.threads
                .push((Rect::new(pane.x, pane.y + y, pane.width, 1), target));
        }
    }
    if max > 0 {
        scrollbar(f, t, history.inner(Margin::new(0, 1)), max, top);
    }
    if let Some(at) = m.picked {
        // Only one's own messages can be edited or deleted; ADR-042,
        // amendment 5 adds a moderator's removal where the engine allows it.
        let mine = msgs.get(at).is_some_and(|p| p.mine);
        let can_remove = group_index.is_some_and(|g| m.engine.can_mod_delete(g, at));
        let hint = match mine {
            // ADR-077: a secret takes no action but opening and deleting here.
            false if msgs.get(at).is_some_and(|p| matches!(p.once, Some(crate::data::Once::Held(_)))) => {
                " ↵ open once · x delete here · esc ".to_string()
            }
            _ if msgs.get(at).is_some_and(|p| p.once.is_some()) => {
                " x delete here · esc ".to_string()
            }
            _ if msgs.get(at).is_some_and(|p| p.poll.is_some()) => {
                " v poll · ↵ answer · 1–7 react · d delete own · esc ".to_string()
            }
            _ if in_notes => {
                " c copy · l link · e edit · d delete · s star · f forward · m remind · space mark · x delete here · esc ".to_string()
            }
            true => {
                let edit = if group_index.is_none_or(|g| m.engine.group_edit_allowed(g, at)) {
                    " · e edit"
                } else {
                    ""
                };
                format!(" c copy · l link · ↵ answer{edit} · d delete · 1–7 react · m remind · space mark · x delete here · esc ")
            }
            false => {
                let remove = if can_remove {
                    " · d delete for everyone"
                } else {
                    ""
                };
                format!(
                    " c copy · l link · ↵ answer · 1–7 react{remove} · m remind · space mark · x delete here · esc "
                )
            }
        };
        let hint = if msgs.get(at).is_some_and(|msg| {
            msg.file.is_none()
                && !msg.deleted
                && !crate::markdown::save_blocks(&msg.text).is_empty()
        }) {
            format!(" b Save block ·{hint}")
        } else {
            hint
        };
        // ADR-082: only where K does something.
        let hint = if m.group_index().is_none()
            && m.engine.ssh_offer(m.selected, at) != crate::ssh::Offer::None
        {
            format!(" K SSH key ·{hint}")
        } else {
            hint
        };
        let hint = Span::styled(hint, Style::new().bg(t.panel_bg).fg(t.accent));
        let row = Rect::new(pane.x, pane.bottom().saturating_sub(1), pane.width, 1);
        f.render_widget(Paragraph::new(hint), row);
    } else if scroll > 0 {
        let hint = Span::styled(" ↓ PgDn ", Style::new().bg(t.panel_bg).fg(t.accent));
        let row = Rect::new(pane.x, pane.bottom().saturating_sub(1), pane.width, 1);
        f.render_widget(Paragraph::new(hint).alignment(Alignment::Right), row);
    }
    input_bar(f, t, m, input, typed);
}

fn poll_option(
    t: &Palette,
    option: &crate::data::PollOption,
    voters: usize,
    prefix: &str,
    label: &str,
    width: usize,
) -> Line<'static> {
    let count = option.voters.len();
    let suffix = format!(
        " {count}{}",
        if option.selected { " (selected)" } else { "" }
    );
    let length = 8.min(width.saturating_sub(prefix.len() + suffix.len() + 3));
    let filled = (count * length)
        .checked_div(voters)
        .unwrap_or(0)
        .min(length);
    let label = fit(
        label,
        width.saturating_sub(prefix.len() + suffix.len() + length + 1),
    );
    Line::from(vec![
        Span::raw(format!("{prefix}{label} ")),
        Span::styled(" ".repeat(filled), Style::new().bg(t.accent)),
        Span::styled(" ".repeat(length - filled), Style::new().bg(t.surface0)),
        Span::raw(suffix),
    ])
}

/// The history wraps prose and links. Fenced rows are clipped before the widget wraps them.
fn message_lines(
    t: &Palette,
    text: &str,
    width: usize,
    show_formatting: bool,
) -> (Vec<Line<'static>>, bool) {
    use crate::markdown::{Block, Span as MdSpan};

    let Some(blocks) = show_formatting
        .then(|| crate::markdown::parse(text))
        .flatten()
    else {
        return (
            crate::engine::clean_text(text)
                .split('\n')
                .map(|line| Line::from(line.to_owned()))
                .collect(),
            false,
        );
    };
    let mut lines = Vec::new();
    let code_last = matches!(blocks.last(), Some(Block::Code { .. }));
    let code = Style::new().bg(t.surface0);
    for block in blocks {
        let (marker, spans) = match block {
            Block::Line { spans } => (String::new(), spans),
            Block::Quote { spans } => ("│ ".into(), spans),
            Block::Bullet { spans } => ("• ".into(), spans),
            Block::Numbered { number, spans } => (format!("{number}. "), spans),
            Block::Code { text, lines: kinds } => {
                lines.extend(text.split('\n').enumerate().map(|(i, line)| {
                    use crate::markdown::DiffLine::*;
                    let style = match kinds.as_ref().and_then(|k| k.get(i)) {
                        Some(Added) => code.fg(t.green),
                        Some(Removed) => code.fg(t.red),
                        Some(Header) => code.fg(t.overlay1),
                        Some(Hunk) => code.fg(t.accent),
                        _ => code,
                    };
                    Line::from(Span::styled(fit(line, width), style))
                }));
                continue;
            }
        };
        let mut line = Line::default();
        if !marker.is_empty() {
            line.push_span(Span::styled(marker, Style::new().fg(t.overlay0)));
        }
        for span in spans {
            let span = match span {
                MdSpan::Plain { text } => Span::raw(text),
                MdSpan::Bold { text } => Span::styled(text, Modifier::BOLD),
                MdSpan::Italic { text } => Span::styled(text, Modifier::ITALIC),
                MdSpan::Strike { text } => Span::styled(text, Modifier::CROSSED_OUT),
                MdSpan::Code { text } => Span::styled(text, code),
                MdSpan::Emoji { reference, .. } => Span::raw(reference),
                MdSpan::Link { label, address } => {
                    line.push_span(Span::styled(label, Style::new().fg(t.accent)));
                    Span::styled(format!(" <{address}>"), Style::new().fg(t.overlay0))
                }
            };
            line.push_span(span);
        }
        lines.push(line);
    }
    (lines, code_last)
}

/// A reaction (ADR-025): one column wide, in the theme's colours.
fn reaction(t: &Palette, r: u8) -> Span<'static> {
    let (glyph, colour) = match r {
        0 => ("▲", t.teal),
        1 => ("♥", t.mauve),
        2 => ("☺", t.yellow),
        3 => ("◎", t.accent),
        4 => ("☹", t.overlay1),
        5 => ("✧", t.peach),
        _ => ("▼", t.red),
    };
    Span::styled(glyph, Style::new().fg(colour).add_modifier(Modifier::BOLD))
}

fn thread_line(
    t: &Palette,
    index: Option<&crate::engine::ThreadIndex>,
    row: usize,
    width: usize,
) -> Option<Line<'static>> {
    let summary = index?.summary(row)?;
    let text = format!(
        "{} repl{} · last {}",
        summary.count,
        if summary.count == 1 { "y" } else { "ies" },
        crate::engine::age(summary.last_at)
    );
    Some(Line::styled(fit(&text, width), Style::new().fg(t.accent)))
}

fn input_bar(
    f: &mut Frame,
    t: &Palette,
    m: &Main,
    area: Rect,
    (rows, (row, col)): (Vec<String>, (usize, usize)),
) {
    let style = Style::new().bg(t.surface0).fg(t.text);
    f.render_widget(Block::new().style(style), area);
    if let Some(end) = m
        .group_index()
        .and_then(|g| m.engine.group_own_muted_until(g))
    {
        let line = Line::from(vec![
            Span::styled(
                format!(
                    " muted until {} UTC",
                    termchat_engine::engine::utc_minute(end)
                ),
                Style::new().fg(t.peach),
            ),
            Span::styled("  · a moderator can lift it", Style::new().fg(t.overlay0)),
        ]);
        f.render_widget(Paragraph::new(line), area.inner(Margin::new(1, 1)));
        return;
    }
    if m.composer_blocked() {
        f.render_widget(
            Paragraph::new("Only admins can post. Reply in a thread."),
            area.inner(Margin::new(1, 1)),
        );
        return;
    }
    // What Enter will do, on the field's top edge (ADR-025).
    let banner = match m.compose {
        Compose::New => None,
        Compose::Reply(r) => m.current().map(|c| {
            let quoted = c
                .messages
                .iter()
                .find(|q| q.id == Some(r.id) && q.mine != r.theirs)
                .map(|q| {
                    crate::engine::clean_text(&q.text)
                        .lines()
                        .next()
                        .unwrap_or("")
                        .to_string()
                });
            format!("↳ answering: {}", quoted.unwrap_or_default())
        }),
        Compose::Thread(_) => Some("↳ replying in thread".into()),
        Compose::Edit(_) => Some("✎ editing your message".into()),
    };
    // ADR-074 I16: slow mode shows when no compose banner does.
    let slow = m.slow().map(|(slow, wait)| match wait {
        Some(s) => format!("Slow mode: next message in {s} s"),
        None => format!(
            "Slow mode: one message every {}",
            termchat_engine::engine::slow_label(slow)
        ),
    });
    let cancel = banner.is_some();
    if let Some(banner) = banner.or(slow) {
        let w = usize::from(area.width.saturating_sub(16));
        let mut line = vec![Span::styled(
            format!(" {}", fit(&banner, w)),
            Style::new().fg(t.accent),
        )];
        if cancel {
            line.push(Span::styled("   esc cancel", Style::new().fg(t.overlay0)));
        }
        let line = Line::from(line);
        f.render_widget(
            Paragraph::new(line),
            Rect::new(area.x, area.y, area.width, 1),
        );
    }
    let text = area.inner(Margin::new(1, 1));
    let prompt = Span::styled("› ", Style::new().fg(t.accent).add_modifier(Modifier::BOLD));
    f.render_widget(Paragraph::new(prompt), text);
    let text = Rect::new(
        text.x + 2,
        text.y,
        text.width.saturating_sub(2),
        text.height,
    );
    if m.input.is_empty() {
        let hint = match (m.current(), m.current_group()) {
            (_, Some(g)) if g.left => "you are no longer in this group",
            (Some(_), _) | (_, Some(_)) => "message",
            _ => "add a contact first (Ctrl+A)",
        };
        f.render_widget(
            Paragraph::new(Span::styled(hint, Style::new().fg(t.overlay0))),
            text,
        );
    }
    let first = (row + 1).saturating_sub(INPUT_ROWS);
    let lines: Vec<Line> = rows.into_iter().skip(first).map(Line::from).collect();
    f.render_widget(Paragraph::new(lines), text);
    if m.popup.is_none() {
        let x = text.x + u16::try_from(col).unwrap_or(0);
        let y = text.y + u16::try_from(row - first).unwrap_or(0);
        f.set_cursor_position((x.min(text.right()), y));
    }
}

fn status_bar(f: &mut Frame, t: &Palette, h: &mut Hits, m: &Main, area: Rect, settings: &Settings) {
    let vim = settings
        .vim_keys
        .then_some(match (m.vim.mode, m.vim.target) {
            (VimMode::Normal, _) if m.picked.is_some() => "NORMAL history",
            (VimMode::Normal, VimTarget::List) => "NORMAL list",
            (VimMode::Normal, VimTarget::History) => "NORMAL history",
            (VimMode::Insert, _) => "INSERT",
        });
    if let Some(hint) = m.command_hint() {
        let hint = match vim {
            Some(mode) => format!(" {mode}  {hint}"),
            None => format!(" {hint}"),
        };
        f.render_widget(
            Paragraph::new(fit(&hint, area.width.into()))
                .style(Style::new().fg(t.accent).bg(t.panel_bg)),
            area,
        );
        return;
    }
    let link = match (m.engine.connected, m.engine.data.tor) {
        (true, true) => (" ● online via Tor", t.green),
        (false, true) => (" ○ connecting via Tor…", t.yellow),
        (true, false) => (" ● online", t.green),
        (false, false) => (" ○ connecting…", t.yellow),
    };
    let mut left = Vec::new();
    if let Some(mode) = vim {
        left.push(Span::styled(
            format!(" {mode}"),
            Style::new().fg(t.accent).add_modifier(Modifier::BOLD),
        ));
    }
    left.extend([
        Span::styled(link.0, Style::new().fg(link.1)),
        Span::styled(
            format!("  {}", clean(&m.engine.data.nickname)),
            Style::new().fg(t.subtext0),
        ),
    ]);
    if let Some(w) = m.engine.my_status() {
        left.push(Span::styled(
            format!("  {}", termchat_engine::engine::status_label(w)),
            Style::new().fg(t.teal),
        ));
    }
    if m.engine.needs_backup() {
        left.push(Span::styled(
            "  ! no backup: Ctrl+P",
            Style::new().fg(t.peach),
        ));
    }
    if let Some(v) = &m.engine.update {
        left.push(Span::styled(
            format!("  termchat.app {v} is out: Ctrl+P, n"),
            Style::new().fg(t.teal),
        ));
    } else if m.news_unread() {
        left.push(Span::styled(
            "  new in this version: Ctrl+P, n",
            Style::new().fg(t.teal),
        ));
    }
    if !m.status.is_empty() {
        left.push(Span::styled(
            format!("  {}", m.status),
            Style::new().fg(t.yellow),
        ));
    }
    let key = Style::new().fg(t.accent).add_modifier(Modifier::BOLD);
    let word = Style::new().fg(t.overlay0);
    let hints = [
        ("^P", "menu", ctrl('p')),
        ("?", "keys", self::key(KeyCode::F(1))),
        ("^K", "lock", ctrl('k')),
        ("^Q", "quit", ctrl('q')),
    ];
    let mut right = Vec::new();
    for (k, w, _) in &hints {
        right.push(Span::styled(*k, key));
        right.push(Span::styled(format!(" {w}  "), word));
    }
    let (left, right) = (Line::from(left), Line::from(right));
    f.render_widget(Block::new().style(Style::new().bg(t.panel_bg)), area);
    // Keep feedback readable even when connection and backup notices fill the bar.
    if !m.status.is_empty() && left.width() > usize::from(area.width) {
        f.render_widget(
            Paragraph::new(fit(&m.status, area.width.into())).style(Style::new().fg(t.yellow)),
            area,
        );
        return;
    }
    if left.width() + right.width() <= usize::from(area.width) {
        let mut x = area.right() - u16::try_from(right.width()).unwrap_or(0);
        for (k, w, ev) in hints {
            let width = u16::try_from(k.len() + w.len() + 1).unwrap_or(0);
            h.keys.push((Rect::new(x, area.y, width, 1), ev));
            x += width + 2;
        }
        f.render_widget(Paragraph::new(right).alignment(Alignment::Right), area);
    }
    f.render_widget(Paragraph::new(left), area);
}

/// A thin scrollbar on the right edge of `area`.
fn scrollbar(f: &mut Frame, t: &Palette, area: Rect, max: usize, top: usize) {
    let mut state = ScrollbarState::new(max).position(top);
    let bar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
        .begin_symbol(None)
        .end_symbol(None)
        .track_symbol(Some("▕"))
        .track_style(Style::new().fg(t.surface1))
        .thumb_symbol("▐")
        .thumb_style(Style::new().fg(t.overlay1));
    f.render_stateful_widget(bar, area, &mut state);
}

/// The user guide (docs/guide/), the sections that concern this client,
/// without their front matter and the pointer to the other language.
fn manual() -> &'static str {
    static GUIDE: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        [
            include_str!("../../../docs/guide/first-run.md"),
            include_str!("../../../docs/guide/contacts.md"),
            include_str!("../../../docs/guide/messages.md"),
            include_str!("../../../docs/guide/devices.md"),
            include_str!("../../../docs/guide/terminal.md"),
            include_str!("../../../docs/guide/safety.md"),
            include_str!("../../../docs/guide/tor.md"),
            include_str!("../../../docs/guide/settings.md"),
            include_str!("../../../docs/guide/scripts.md"),
            include_str!("../../../docs/guide/trouble.md"),
        ]
        .map(|page| {
            let page = match page.strip_prefix("---\n") {
                Some(rest) => rest.split_once("\n---\n").map_or(rest, |(_, body)| body),
                None => page,
            };
            page.lines()
                .filter(|l| !l.starts_with("Русская версия:"))
                .collect::<Vec<_>>()
                .join("\n")
                .trim()
                .to_string()
        })
        .join("\n\n")
    });
    &GUIDE
}

/// CHANGELOG.md from its first version heading.
use crate::engine::news;

/// Just enough Markdown for the manual: headings, lists, tables, code, bold,
/// `code` and links (shown as their text). Only paragraphs containing `q`
/// are kept.
fn markdown(t: &Palette, src: &str, q: &str) -> Vec<Line<'static>> {
    let text = Style::new().fg(t.text);
    let src: Vec<&str> = src
        .split("\n\n")
        .filter(|block| block.to_lowercase().contains(q))
        .collect();
    let mut out = Vec::new();
    let mut code = false;
    for raw in src.join("\n\n").lines() {
        if raw.starts_with("```") {
            code = !code;
            continue;
        }
        if raw.starts_with("|---") {
            continue;
        }
        let line = if code {
            Line::from(vec![
                Span::styled("▏ ", Style::new().fg(t.overlay0)),
                Span::styled(raw.to_string(), Style::new().fg(t.accent)),
            ])
        } else if let Some(title) = raw.strip_prefix("# ") {
            // A section of the guide.
            Line::styled(
                title.to_uppercase(),
                Style::new().fg(t.accent).add_modifier(Modifier::BOLD),
            )
        } else if let Some(title) = raw.strip_prefix("### ").or(raw.strip_prefix("## ")) {
            Line::styled(
                title.to_string(),
                Style::new().fg(t.mauve).add_modifier(Modifier::BOLD),
            )
        } else if let Some(item) = raw.strip_prefix("- ") {
            let mut spans = vec![Span::styled(" • ", Style::new().fg(t.accent))];
            spans.extend(inline(t, item, text));
            Line::from(spans)
        } else if raw.starts_with('|') {
            let cells: Vec<&str> = raw.trim_matches('|').split('|').map(str::trim).collect();
            inline(t, &cells.join("  │  "), text).into()
        } else {
            inline(t, raw, text).into()
        };
        out.push(line);
    }
    out
}

/// `code` in the accent colour, **bold** bold, [text](link) as its text.
fn inline(t: &Palette, s: &str, base: Style) -> Vec<Span<'static>> {
    let mut s = s.to_string();
    while let Some(mid) = s.find("](") {
        let (Some(open), Some(close)) = (s[..mid].rfind('['), s[mid..].find(')')) else {
            break;
        };
        let label = s[open + 1..mid].to_string();
        s.replace_range(open..mid + close + 1, &label);
    }
    let mut spans = Vec::new();
    for (i, part) in s.split('`').enumerate() {
        if i % 2 == 1 {
            spans.push(Span::styled(part.to_string(), Style::new().fg(t.accent)));
            continue;
        }
        for (j, p) in part.split("**").enumerate().filter(|(_, p)| !p.is_empty()) {
            let style = match j % 2 {
                1 => base.add_modifier(Modifier::BOLD),
                _ => base,
            };
            spans.push(Span::styled(p.to_string(), style));
        }
    }
    spans
}

/// A tall window for long text: a search line, the text, a scrollbar.
fn pager(
    f: &mut Frame,
    t: &Palette,
    h: &mut Hits,
    title: &str,
    lines: Vec<Line<'static>>,
    filter: &Input,
    scroll: usize,
) {
    let area = centered(f.area(), 86, f.area().height.saturating_sub(2));
    f.render_widget(Clear, area);
    let block = Block::bordered()
        .border_style(Style::new().fg(t.accent))
        .title(Span::styled(
            format!(" {title} "),
            Style::new().fg(t.text).add_modifier(Modifier::BOLD),
        ))
        .padding(Padding::horizontal(1))
        .style(Style::new().bg(t.panel_bg).fg(t.text));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let [search, rule, body, foot] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .areas(inner);
    let accent = Style::new().fg(t.accent).add_modifier(Modifier::BOLD);
    let muted = Style::new().fg(t.overlay0);
    let query = match filter.is_empty() {
        true => Span::styled("type to search", muted),
        false => Span::raw(filter.to_string()),
    };
    f.render_widget(
        Paragraph::new(Line::from(vec![Span::styled("/ ", accent), query])),
        search,
    );
    let x = search.x + 2 + u16::try_from(filter.cursor_chars()).unwrap_or(0);
    f.set_cursor_position((x.min(search.right()), search.y));
    f.render_widget(
        Paragraph::new("─".repeat(usize::from(rule.width))).style(Style::new().fg(t.surface1)),
        rule,
    );

    let text = Rect::new(body.x, body.y, body.width.saturating_sub(2), body.height);
    let empty = lines.is_empty();
    let para = Paragraph::new(lines).wrap(Wrap { trim: false });
    let max = para
        .line_count(text.width)
        .saturating_sub(usize::from(text.height));
    let top = scroll.min(max);
    if empty {
        f.render_widget(Paragraph::new(Span::styled("no matches", muted)), text);
    }
    f.render_widget(
        para.scroll((u16::try_from(top).unwrap_or(u16::MAX), 0)),
        text,
    );
    if max > 0 {
        scrollbar(f, t, body, max, top);
    }
    let close = Span::styled(" esc close ", Style::new().bg(t.surface0).fg(t.text));
    f.render_widget(
        Paragraph::new(Line::from(vec![
            close,
            Span::styled("   ↑↓ PgUp PgDn wheel: scroll   type: search", muted),
        ])),
        foot,
    );
    h.keys.push((
        Rect::new(foot.x, foot.y, 11, 1).intersection(foot),
        key(KeyCode::Esc),
    ));
    h.window = Some(area);
    h.pager = text;
    h.pager_max = max;
}

/// ADR-065: a tall moderation-log window without a search line.
fn modlog_pane(
    f: &mut Frame,
    t: &Palette,
    h: &mut Hits,
    title: &str,
    lines: Vec<Line<'static>>,
    scroll: usize,
) {
    let area = centered(f.area(), 86, f.area().height.saturating_sub(2));
    f.render_widget(Clear, area);
    let block = Block::bordered()
        .border_style(Style::new().fg(t.accent))
        .title(Span::styled(
            format!(" {title} "),
            Style::new().fg(t.text).add_modifier(Modifier::BOLD),
        ))
        .padding(Padding::horizontal(1))
        .style(Style::new().bg(t.panel_bg).fg(t.text));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let [body, foot] = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(inner);
    let text = Rect::new(body.x, body.y, body.width.saturating_sub(2), body.height);
    let para = Paragraph::new(lines).wrap(Wrap { trim: false });
    let max = para
        .line_count(text.width)
        .saturating_sub(usize::from(text.height));
    let top = scroll.min(max);
    f.render_widget(
        para.scroll((u16::try_from(top).unwrap_or(u16::MAX), 0)),
        text,
    );
    if max > 0 {
        scrollbar(f, t, body, max, top);
    }
    let muted = Style::new().fg(t.overlay0);
    let close = Span::styled(" esc close ", Style::new().bg(t.surface0).fg(t.text));
    f.render_widget(
        Paragraph::new(Line::from(vec![
            close,
            Span::styled("   ↑↓ PgUp PgDn wheel: scroll", muted),
        ])),
        foot,
    );
    h.keys.push((
        Rect::new(foot.x, foot.y, 11, 1).intersection(foot),
        key(KeyCode::Esc),
    ));
    h.window = Some(area);
    h.pager = text;
    h.pager_max = max;
}

/// Settings: tabs on top, rows below; the highlighted row is marked ▸,
/// the current values ✓.
fn settings_pane(
    f: &mut Frame,
    t: &Palette,
    h: &mut Hits,
    m: &Main,
    s: &Settings,
    tab: usize,
    at: usize,
) {
    const W: usize = 72;
    let shown = m.settings_tabs(s);
    let mut tabs = Vec::new();
    for (i, name) in TABS.iter().enumerate().filter(|(i, _)| shown.contains(i)) {
        let style = match i == tab {
            true => Style::new()
                .bg(t.accent)
                .fg(on_accent(t))
                .add_modifier(Modifier::BOLD),
            false => Style::new().bg(t.surface0).fg(t.text),
        };
        tabs.push(Span::styled(format!(" {name} "), style));
        tabs.push(Span::raw(" "));
    }
    let mut lines = vec![Line::from(tabs), Line::from("")];
    if tab == AI_TAB {
        let count = m.engine.ai_contacts().len();
        lines.push(Line::styled(
            "AI is not a person and never uses end-to-end encryption.",
            Style::new().fg(t.peach),
        ));
        lines.push(Line::from(match count {
            0 => "No AI contacts yet.".into(),
            1 => "1 AI contact.".into(),
            n => format!("{n} AI contacts."),
        }));
        lines.push(Line::from(""));
    }
    let row_base = lines.len();
    let rows = m.settings_rows(s, tab);
    for (i, (label, on)) in rows.iter().enumerate() {
        let here = i == at;
        let row = match here {
            true => Style::new().bg(t.selection_bg),
            false => Style::new(),
        };
        let mark = if here { "▸ " } else { "  " };
        let tick = if *on { " ✓" } else { "" };
        let pad = W.saturating_sub(2 + Span::raw(label).width() + tick.chars().count());
        lines.push(Line::from(vec![
            Span::styled(mark, row.fg(t.accent)),
            Span::styled(label.clone(), row.fg(t.text)),
            Span::styled(tick, row.fg(t.green)),
            Span::styled(" ".repeat(pad), row),
        ]));
    }
    let buttons = [
        ("↵ select", true, key(KeyCode::Enter)),
        ("tab next", false, key(KeyCode::Tab)),
        ("esc close", false, key(KeyCode::Esc)),
    ];
    let body = window(f, t, h, "settings", lines, &buttons, 78, false);
    let mut x = body.x;
    for (i, name) in (0u8..)
        .zip(TABS)
        .filter(|(i, _)| shown.contains(&usize::from(*i)))
    {
        let w = u16::try_from(name.len() + 2).unwrap_or(0);
        let spot = Rect::new(x, body.y, w, 1).intersection(body);
        h.keys.push((spot, key(KeyCode::F(TAB_KEY + i))));
        x += w + 1;
    }
    for (i, n) in (0u8..).zip(0..rows.len()) {
        click_row(h, body, row_base + n, key(KeyCode::F(ROW_KEY + i)));
    }
}

fn popup_pane(
    f: &mut Frame,
    t: &Palette,
    h: &mut Hits,
    m: &Main,
    popup: &Popup,
    settings: &Settings,
) {
    let plain = |s: &str| -> Vec<Line> { s.lines().map(|l| Line::from(l.to_string())).collect() };
    let strong = Style::new().fg(t.accent).add_modifier(Modifier::BOLD);
    let esc = key(KeyCode::Esc);
    let close: &[Button] = &[("esc close", false, esc)];
    let cancel = ("esc cancel", false, esc);
    match popup {
        Popup::Form(fm) => form(f, t, h, fm),
        Popup::Notice(text) => {
            let ok = [("↵ ok", true, key(KeyCode::Enter))];
            window(f, t, h, "note", plain(text), &ok, 70, false);
        }
        Popup::SendOnce(s) => {
            let lines = vec![
                Line::from("They can open it once. Up to 1024 bytes."),
                Line::from(""),
                secret_field(t, s, Some(s.cursor_chars()), 66),
                Line::from(""),
                Line::styled(
                    "Your chat keeps only \"Secret sent\" once the relay has it.",
                    Style::new().fg(t.subtext0),
                ),
            ];
            let buttons = [("↵ send", true, key(KeyCode::Enter)), cancel];
            window(f, t, h, "send once", lines, &buttons, 70, false);
        }
        Popup::ShowOnce(text) => {
            // From the contact: no control characters reach the terminal.
            let mut lines = plain(&zeroize::Zeroizing::new(engine::clean_text(text)));
            lines.push(Line::from(""));
            lines.push(Line::styled(
                "It cannot be opened again.",
                Style::new().fg(t.subtext0),
            ));
            let ok = [("↵ close", true, key(KeyCode::Enter))];
            window(f, t, h, "secret", lines, &ok, 70, false);
        }
        Popup::Commands => {
            let ok = [("↵ ok", true, key(KeyCode::Enter))];
            window(f, t, h, "commands", command_rows(t), &ok, 70, false);
        }
        Popup::AiContact { index, at } => {
            let contact = m.engine.data.contacts.get(*index);
            let title = contact.map(|c| name(m, c)).unwrap_or_else(|| "AI".into());
            let items = m.ai_contact_rows(*index);
            let mut lines = menu_rows(t, &items, *at, 48);
            if let Some(settings) = m.engine.ai_settings_at(*index) {
                let (_, second) = ai_notice(&settings.base_url);
                lines.push(Line::from(""));
                lines.push(Line::styled(second, Style::new().fg(t.peach)));
                lines.push(Line::from(format!("model: {}", settings.model)));
                lines.push(Line::from(match settings.key_stored {
                    true => "API key: stored",
                    false => "API key: not stored",
                }));
                if m.engine.ai_in_flight_at(*index) {
                    lines.push(Line::styled("request running", Style::new().fg(t.peach)));
                }
            }
            let body = window(f, t, h, &title, lines, close, 56, false);
            for (i, (c, _)) in items.iter().enumerate() {
                click_row(h, body, i, key(KeyCode::Char(*c)));
            }
        }
        Popup::Menu(at) | Popup::Actions(at) => {
            let (title, items) = match popup {
                Popup::Menu(_) => ("menu".to_string(), m.menu()),
                _ => (
                    m.current().map(|c| name(m, c)).unwrap_or_default(),
                    m.actions(),
                ),
            };
            let lines = menu_rows(t, &items, *at, 44);
            let body = window(f, t, h, &title, lines, close, 48, false);
            for (i, (c, _)) in items.iter().enumerate() {
                click_row(h, body, i, key(KeyCode::Char(*c)));
            }
        }
        Popup::Later(at) => {
            let items = m.later_rows();
            let lines = match items.is_empty() {
                true => plain(
                    "Type a message first, then pick when it goes.\nNothing waits to go later here.",
                ),
                false => menu_rows(t, &items, *at, 60),
            };
            let body = window(f, t, h, "send later", lines, close, 64, false);
            for (i, (c, _)) in items.iter().enumerate() {
                click_row(h, body, i, key(KeyCode::Char(*c)));
            }
        }
        Popup::Remind { row, .. } => {
            let items = crate::app::remind_rows();
            let lines = menu_rows(t, &items, *row, 44);
            let body = window(f, t, h, "remind me", lines, close, 48, false);
            for (i, (c, _)) in items.iter().enumerate() {
                click_row(h, body, i, key(KeyCode::Char(*c)));
            }
        }

        Popup::Emoji { filter, at } => {
            let choices = m.emoji_filtered(filter);
            let mut lines = vec![
                Line::from("Type to search; Enter inserts the exact reference."),
                field(t, filter, Some(filter.cursor_chars()), 58),
                Line::from(""),
            ];
            // The 14 rows shown follow the cursor down the list.
            let first = at.saturating_sub(13);
            for (i, choice) in choices.iter().enumerate().skip(first).take(14) {
                let row = if i == *at {
                    Style::new().bg(t.selection_bg).fg(t.text)
                } else {
                    Style::new().fg(t.text)
                };
                let pack = choice.pack.as_deref().unwrap_or("built-in");
                let shadow = match (choice.group, choice.shadowed) {
                    (true, _) => " · group pack",
                    (_, true) => " · shadowed",
                    _ => "",
                };
                lines.push(Line::styled(
                    format!(
                        "{} {} — {}{}",
                        if i == *at { "▸" } else { " " },
                        choice.reference,
                        pack,
                        shadow
                    ),
                    row,
                ));
            }
            if choices.is_empty() {
                lines.push(Line::styled(
                    "no matching emoji",
                    Style::new().fg(t.subtext0),
                ));
            } else {
                lines.push(Line::styled(
                    format!("{} of {}", at + 1, choices.len()),
                    Style::new().fg(t.subtext0),
                ));
            }
            let buttons = [
                ("↵ insert", true, key(KeyCode::Enter)),
                ("esc close", false, esc),
            ];
            window(f, t, h, "emoji", lines, &buttons, 64, false);
        }
        Popup::GroupPack(at) => {
            let rows = m.group_pack_rows();
            let items: Vec<(char, String)> = rows.iter().map(|(c, l, _)| (*c, l.clone())).collect();
            let mut lines = plain(
                "Everyone in this group sees this pack's sprites here.\nPick one of your packs to attach it, or remove the current one.",
            );
            lines.push(Line::from(""));
            lines.extend(menu_rows(t, &items, *at, 56));
            let body = window(f, t, h, "group emoji pack", lines, close, 62, false);
            for (i, (c, _)) in items.iter().enumerate() {
                click_row(h, body, i + 3, key(KeyCode::Char(*c)));
            }
        }
        Popup::AddPack(input) => {
            let lines = vec![
                Line::from(
                    "Path of the .emoji.txt file. It is checked before anything is installed.",
                ),
                Line::from(""),
                field(t, input, Some(input.cursor_chars()), 66),
            ];
            let buttons = [("↵ add pack", true, key(KeyCode::Enter)), cancel];
            window(f, t, h, "add emoji pack", lines, &buttons, 70, false);
        }
        Popup::ChooseSound(input) => {
            let lines = vec![
                Line::from(
                    "Absolute path of the sound file. Only its name is shown; the path is not in a backup.",
                ),
                Line::from(""),
                field(t, input, Some(input.cursor_chars()), 66),
            ];
            let buttons = [("↵ choose", true, key(KeyCode::Enter)), cancel];
            window(f, t, h, "choose sound", lines, &buttons, 74, false);
        }
        Popup::Pack { pack, at } => {
            let info = m.engine.emoji_packs().get(*pack).cloned();
            let items = vec![
                ('f', "forward to the open chat".to_string()),
                ('s', "save into ~/Downloads".to_string()),
                ('d', "delete".to_string()),
            ];
            let mut lines = match &info {
                Some(info) => vec![
                    Line::styled(&info.name, strong),
                    Line::from(format!(
                        "{} · version {} · {} sprites · {}",
                        info.author, info.version, info.sprites, info.short_hash
                    )),
                    Line::from(if info.valid {
                        ""
                    } else {
                        "invalid: only Delete is safe"
                    }),
                    Line::from(""),
                ],
                None => vec![Line::from("pack not found")],
            };
            lines.extend(menu_rows(t, &items, *at, 52));
            let body = window(f, t, h, "emoji pack", lines, close, 58, false);
            for (i, (c, _)) in items.iter().enumerate() {
                click_row(h, body, i + 4, key(KeyCode::Char(*c)));
            }
        }
        Popup::Settings { tab, at } => settings_pane(f, t, h, m, settings, *tab, *at),
        Popup::Pager {
            doc,
            filter,
            scroll,
        } => {
            let q = filter.to_lowercase();
            let (title, lines) = match doc {
                Doc::Keys => {
                    let filter_lines = |text| {
                        keyed(t, text)
                            .into_iter()
                            .zip(text.lines())
                            .filter(|(_, l)| l.to_lowercase().contains(&q))
                            .map(|(line, _)| line)
                    };
                    let mut lines: Vec<Line> = filter_lines(HELP).collect();
                    if settings.vim_keys {
                        lines.extend(filter_lines(VIM_HELP));
                    }
                    ("keys", lines)
                }
                Doc::Manual => ("manual", markdown(t, manual(), &q)),
                Doc::News => {
                    let text = m.update_note().unwrap_or_default() + news();
                    ("what's new", markdown(t, &text, &q))
                }
            };
            pager(f, t, h, title, lines, filter, *scroll);
        }
        Popup::Add(s) => {
            let lines = vec![
                Line::from("Paste their invite and press Enter."),
                Line::from(""),
                field(t, s, Some(s.cursor_chars()), 66),
            ];
            let buttons = [
                ("↵ add", true, key(KeyCode::Enter)),
                (
                    "^n add incognito",
                    false,
                    KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL),
                ),
                cancel,
            ];
            window(f, t, h, "add contact", lines, &buttons, 70, false);
        }
        Popup::Invite { text, kind } => {
            let about = match kind {
                Share::Once => "Works once: send it to one friend.",
                Share::Public => "Reusable: anyone with it can ask to add you.",
                Share::Incognito => "Works once, from a new identity used only with them.",
            };
            let me = Invite::decode(text).map(|i| i.identity.ed25519);
            let lines = vec![
                Line::from(about),
                Line::from(""),
                Line::styled(text.as_str(), strong),
                Line::from(""),
                Line::from(vec![
                    Span::styled("Your fingerprint  ", Style::new().fg(t.subtext0)),
                    Span::raw(me.map(|k| fingerprint(&k)).unwrap_or_default()),
                ]),
            ];
            let mut buttons = vec![("c copy", true, key(KeyCode::Char('c')))];
            match kind {
                Share::Once => buttons.extend([
                    ("p public", false, key(KeyCode::Char('p'))),
                    ("i incognito", false, key(KeyCode::Char('i'))),
                    ("r revoke unused", false, key(KeyCode::Char('r'))),
                ]),
                Share::Public => buttons.push(("n renew", false, key(KeyCode::Char('n')))),
                Share::Incognito => {}
            }
            buttons.push(("esc close", false, esc));
            let title = match kind {
                Share::Once => "your invite",
                Share::Public => "your public invite",
                Share::Incognito => "your incognito invite",
            };
            window(f, t, h, title, lines, &buttons, 70, false);
        }
        Popup::Bridges {
            lines,
            input,
            error,
        } => {
            let muted = Style::new().fg(t.subtext0);
            let mut text = vec![
                Line::from("Get bridges at bridges.torproject.org or from @GetBridgesBot"),
                Line::from("in Telegram. Paste them, or type one and press Enter."),
                Line::from(""),
            ];
            // Transport and address only: the rest of a line is its secret.
            for l in lines {
                let shown: Vec<&str> = l.split_whitespace().take(2).collect();
                text.push(Line::styled(
                    format!("  {}", clean(&shown.join(" "))),
                    muted,
                ));
            }
            if lines.is_empty() {
                text.push(Line::styled("  no bridges: Tor connects directly", muted));
            }
            text.push(Line::from(""));
            text.push(field(t, input, Some(input.cursor_chars()), 66));
            if !error.is_empty() {
                text.push(Line::styled(clean(error), Style::new().fg(t.red)));
            }
            let buttons = [
                ("↵ add line", false, key(KeyCode::Enter)),
                (
                    "^s save",
                    true,
                    KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
                ),
                (
                    "^x clear",
                    false,
                    KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
                ),
                cancel,
            ];
            window(f, t, h, "Tor bridges", text, &buttons, 70, false);
        }
        Popup::Search(s) => {
            let Some(c) = m.current() else { return };
            let muted = Style::new().fg(t.subtext0);
            let mut lines = vec![field(t, s, Some(s.cursor_chars()), 66), Line::from("")];
            if !s.trim().is_empty() {
                // Newest first; the shared matcher decides what is searchable.
                let found = engine::search_rows(&c.messages, s);
                for row in found.iter().rev().take(12) {
                    let msg = &c.messages[*row];
                    let who = if msg.mine {
                        "you".to_string()
                    } else {
                        name(m, c)
                    };
                    let text = fit(&clean(&msg.text), 52);
                    lines.push(Line::from(vec![
                        Span::styled(format!("{} · {}  ", who, age(msg.at)), muted),
                        Span::raw(text),
                    ]));
                }
                let more = found.len().saturating_sub(12);
                lines.push(Line::styled(
                    match (found.len(), more) {
                        (0, _) => "nothing found".to_string(),
                        (_, 0) => String::new(),
                        (_, n) => format!("and {n} older"),
                    },
                    muted,
                ));
            }
            let buttons = [("esc close", false, esc)];
            window(f, t, h, "search this chat", lines, &buttons, 70, false);
        }
        Popup::SearchAll(state) => {
            const W: usize = 66;
            let muted = Style::new().fg(t.subtext0);
            let mut lines = vec![
                field(t, &state.input, Some(state.input.cursor_chars()), W),
                Line::from(""),
            ];
            let len = state.hits.len();
            // One line per hit. The slice follows the highlighted row, so all
            // 50 stay reachable without a window taller than the terminal.
            let visible = usize::from(f.area().height).saturating_sub(12).clamp(4, 12);
            let start = match len > visible {
                true => state.at.saturating_sub(visible / 2).min(len - visible),
                false => 0,
            };
            let end = (start + visible).min(len);
            for (row, hit) in state.hits.iter().enumerate().skip(start).take(end - start) {
                let head = match &hit.author {
                    Some(author) => format!("{} · {} · {}", hit.chat_name, author, age(hit.at)),
                    None => format!("{} · {}", hit.chat_name, age(hit.at)),
                };
                let text = format!("{}  {}", fit(&head, 32), fit(&hit.snippet, 32));
                let pad = W.saturating_sub(Span::raw(&text).width());
                let style = match row == state.at {
                    true => Style::new().bg(t.selection_bg).fg(t.text),
                    false => Style::new(),
                };
                lines.push(Line::from(Span::styled(
                    format!("{text}{}", " ".repeat(pad)),
                    style,
                )));
            }
            if len == SEARCH_ALL_LIMIT {
                lines.push(Line::styled(
                    format!("Only the first {SEARCH_ALL_LIMIT} newest hits are shown"),
                    muted,
                ));
            } else if len == 0 && !state.input.trim().is_empty() {
                lines.push(Line::styled("nothing found", muted));
            } else if end < len {
                lines.push(Line::styled(
                    format!("{}-{} of {len}", start + 1, end),
                    muted,
                ));
            }
            let buttons = [
                ("↑↓ choose", false, key(KeyCode::Up)),
                ("↵ open", true, key(KeyCode::Enter)),
                cancel,
            ];
            let body = window(f, t, h, "search all chats", lines, &buttons, 70, false);
            for row in start..end {
                click_row(
                    h,
                    body,
                    2 + row - start,
                    key(KeyCode::F(ROW_KEY + row as u8)),
                );
            }
        }
        Popup::Incognito(s) => {
            let lines = vec![
                Line::from("A new identity for one contact: its own keys and name."),
                Line::from("The name they will see (empty: two random words):"),
                Line::from(""),
                field(t, s, Some(s.cursor_chars()), 66),
                Line::from(""),
                Line::styled(
                    if m.engine.data.tor {
                        "Over Tor the relay cannot tell it is you."
                    } else {
                        "Without Tor the relay can link it to you by IP address."
                    },
                    Style::new().fg(t.subtext0),
                ),
            ];
            let buttons = [("↵ create", true, key(KeyCode::Enter)), cancel];
            window(f, t, h, "incognito invite", lines, &buttons, 70, false);
        }
        Popup::Verify => {
            let Some(c) = m.current() else { return };
            let number = safety_number(&m.engine.me_for(c), &c.key);
            let groups: Vec<&str> = number.split(' ').collect();
            let mut lines = vec![
                Line::from(format!(
                    "Compare with {} in person or by phone.",
                    name(m, c)
                )),
                Line::from("Same numbers on both screens = nobody is in the middle."),
                Line::from(""),
            ];
            lines.extend(groups.chunks(4).map(|g| Line::styled(g.join(" "), strong)));
            lines.push(Line::from(""));
            lines.push(match c.verified {
                true => Line::styled("VERIFIED", Style::new().fg(t.green)),
                false => Line::styled("not verified", Style::new().fg(t.peach)),
            });
            let buttons = [
                ("v toggle verified", true, key(KeyCode::Char('v'))),
                ("q show as QR code", false, key(KeyCode::Char('q'))),
                ("esc close", false, esc),
            ];
            window(f, t, h, "safety number", lines, &buttons, 64, false);
        }
        Popup::VerifyCode => {
            let code = m.current().and(m.engine.safety_code(m.selected));
            let mut lines = code.as_deref().map(qr_lines).unwrap_or_default();
            lines.push(Line::from(""));
            lines.push(Line::from(
                "Their phone: safety number, Scan their code. Only from this screen.",
            ));
            let buttons = [
                ("↵ digits", true, key(KeyCode::Enter)),
                ("esc close", false, esc),
            ];
            window(f, t, h, "safety number", lines, &buttons, 72, false);
        }
        Popup::NewGroup(s) => {
            let lines = vec![
                Line::from("A small private group, by invitation only (up to 32)."),
                Line::from("Its name, seen only by its members:"),
                Line::from(""),
                field(t, s, Some(s.cursor_chars()), 46),
            ];
            let buttons = [("↵ create", true, key(KeyCode::Enter)), cancel];
            window(f, t, h, "new group", lines, &buttons, 56, false);
        }
        Popup::NewPoll(form) => {
            let width = usize::from(f.area().width.min(64).saturating_sub(4));
            let shown = usize::from(f.area().height.saturating_sub(8)).max(1);
            let first = (form.at + 1).saturating_sub(shown);
            let mut lines = vec![Line::from(fit("Group members can see who voted.", width))];
            for (i, input) in form.fields.iter().enumerate().skip(first).take(shown) {
                let label = if i == 0 {
                    "Question ".to_string()
                } else {
                    format!("Option {i} ")
                };
                let mut line = field(
                    t,
                    input,
                    (i == form.at).then(|| input.cursor_chars()),
                    width.saturating_sub(label.len()),
                );
                line.spans.insert(0, Span::raw(label));
                lines.push(line);
            }
            if !form.error.is_empty() {
                lines.push(Line::styled(
                    fit(&form.error, width),
                    Style::new().fg(t.red),
                ));
            }
            let multi = if form.multi {
                "Multiple answers on"
            } else {
                "Multiple answers off"
            };
            let mut buttons = vec![
                ("Create poll", true, key(KeyCode::Enter)),
                (multi, false, ctrl('t')),
            ];
            if form.fields.len() <= termchat_core::proto::MAX_POLL_OPTIONS {
                buttons.push(("Add option", false, ctrl('a')));
            }
            let body = window(f, t, h, "new poll", lines, &buttons, 64, false);
            for (n, i) in (first..form.fields.len()).take(shown).enumerate() {
                click_row(h, body, n + 1, key(KeyCode::F(ROW_KEY + i as u8)));
            }
        }
        Popup::NewEvent(form) => {
            let width = usize::from(f.area().width.min(64).saturating_sub(4));
            let labels = ["Title ", "Start ", "Minutes ", "Place "];
            let mut lines = vec![Line::from(fit(
                "Time is local on this device, or marked UTC.",
                width,
            ))];
            for (i, input) in form.fields.iter().enumerate() {
                let mut line = field(
                    t,
                    input,
                    (i == form.at).then(|| input.cursor_chars()),
                    width.saturating_sub(labels[i].len()),
                );
                line.spans.insert(0, Span::raw(labels[i]));
                lines.push(line);
            }
            if !form.error.is_empty() {
                lines.push(Line::styled(
                    fit(&form.error, width),
                    Style::new().fg(t.red),
                ));
            }
            let body = window(
                f,
                t,
                h,
                "new event",
                lines,
                &[("Create event", true, key(KeyCode::Enter)), cancel],
                64,
                false,
            );
            for i in 0..4 {
                click_row(h, body, i + 1, key(KeyCode::F(ROW_KEY + i as u8)));
            }
        }
        Popup::ChangeEvent { form, .. } => {
            let width = usize::from(f.area().width.min(64).saturating_sub(4));
            let labels = ["Start ", "Minutes "];
            let mut lines = vec![Line::from(fit(
                "Time is local on this device, or marked UTC.",
                width,
            ))];
            for (i, input) in form.fields.iter().take(2).enumerate() {
                let mut line = field(
                    t,
                    input,
                    (i == form.at).then(|| input.cursor_chars()),
                    width.saturating_sub(labels[i].len()),
                );
                line.spans.insert(0, Span::raw(labels[i]));
                lines.push(line);
            }
            if !form.error.is_empty() {
                lines.push(Line::styled(
                    fit(&form.error, width),
                    Style::new().fg(t.red),
                ));
            }
            window(
                f,
                t,
                h,
                "change time",
                lines,
                &[("Change time", true, key(KeyCode::Enter)), cancel],
                64,
                false,
            );
        }
        Popup::Event { target } => {
            let Some((g, at)) = m.event_row(*target) else {
                window(
                    f,
                    t,
                    h,
                    "event",
                    vec![Line::from("This event is gone.")],
                    &[cancel],
                    52,
                    false,
                );
                return;
            };
            let Some(event) = m.engine.group_event(g, at) else {
                return;
            };
            let msg = &m.engine.data.groups[g].messages[at];
            let width = usize::from(f.area().width.min(64).saturating_sub(4));
            let length = event
                .duration
                .map(|d| format!(" · {} min", d / 60))
                .unwrap_or_default();
            let when = engine::event_time::show_event_time(event.starts_at);
            let mut lines = vec![
                Line::styled(fit(&clean(&msg.text), width), strong),
                Line::styled(
                    fit(&format!("{when}{length}"), width),
                    Style::new().fg(t.accent),
                ),
            ];
            if let Some(place) = event.place {
                lines.push(Line::from(fit(&place, width)));
            }
            if event.cancelled {
                lines.push(Line::styled("cancelled", Style::new().fg(t.red)));
            } else if event.changed {
                lines.push(Line::styled("time changed", Style::new().fg(t.yellow)));
            }
            lines.push(Line::from(""));
            lines.push(Line::from(fit(
                &format!(
                    "going {} · maybe {} · can't go {}",
                    event.going.len(),
                    event.maybe.len(),
                    event.cant_go.len()
                ),
                width,
            )));
            for (label, rows) in [
                ("going", event.going),
                ("maybe", event.maybe),
                ("can't go", event.cant_go),
            ] {
                if !rows.is_empty() {
                    lines.push(Line::styled(label, strong.fg(t.accent)));
                    lines.extend(rows.iter().map(|r| {
                        Line::styled(
                            format!("  {}", fit(&r.name, width.saturating_sub(2))),
                            Style::new().fg(name_colour(t, &r.key)),
                        )
                    }));
                }
            }
            // The chosen answer and reminder stand out, as pressed.
            let answer = |n| event.own_answer == n;
            let remind = |s| event.reminder == Some(s);
            let answers = [
                ("1 Going", answer(1), key(KeyCode::Char('1'))),
                ("2 Maybe", answer(2), key(KeyCode::Char('2'))),
                ("3 Can't go", answer(3), key(KeyCode::Char('3'))),
            ];
            let reminders = [
                ("5 at start", remind(0), key(KeyCode::Char('5'))),
                ("6 15 min before", remind(900), key(KeyCode::Char('6'))),
                ("7 1 hour before", remind(3600), key(KeyCode::Char('7'))),
            ];
            let mut actions = Vec::new();
            if msg.mine {
                actions.push(("t change time", false, key(KeyCode::Char('t'))));
                if !event.cancelled {
                    actions.push(("c cancel event", false, key(KeyCode::Char('c'))));
                }
            }
            actions.push(("esc close", false, esc));
            let open: &[Button] = if event.cancelled { &[] } else { &answers };
            let remind: &[Button] = if event.cancelled { &[] } else { &reminders };
            let rows = [("Answer", open), ("Remind me", remind), ("", &actions)];
            window_rows(f, t, h, "event", lines, &rows, 72, false);
        }
        Popup::Poll {
            target,
            show_voters,
            scroll,
        } => {
            let Some((g, at)) = m.poll_row(*target) else {
                window(
                    f,
                    t,
                    h,
                    "poll",
                    vec![Line::from("This poll is gone.")],
                    &[cancel],
                    52,
                    false,
                );
                return;
            };
            let Some(poll) = m.engine.group_poll(g, at) else {
                return;
            };
            let msg = &m.engine.data.groups[g].messages[at];
            let width = usize::from(f.area().width.min(64).saturating_sub(4));
            let question = fit(&clean(&msg.text), width);
            let status = if poll.closed { " · closed" } else { "" };
            let mut lines = vec![
                Line::styled(question, strong),
                Line::from(fit(&format!("{} voted{status}", poll.voters), width)),
            ];
            let mut choices = Vec::new();
            let mut option_lines = Vec::new();
            for (i, option) in poll.options.iter().enumerate() {
                let digit = char::from(b'0' + (i as u8 + 1) % 10);
                let label = clean(&option.text);
                if *show_voters {
                    // The option, then its voters in their chat colours.
                    let head = format!("{label}  {}", option.voters.len());
                    option_lines.extend(
                        wrap(&head, width.max(1), 0)
                            .0
                            .into_iter()
                            .map(|line| Line::styled(line, strong.fg(t.accent))),
                    );
                    if option.voters.is_empty() {
                        option_lines.push(Line::styled("  no votes", Style::new().fg(t.overlay1)));
                    }
                    option_lines.extend(option.voters.iter().zip(&option.keys).map(
                        |(voter, key)| {
                            Line::styled(
                                format!("  {}", fit(voter, width.saturating_sub(2))),
                                Style::new().fg(name_colour(t, key)),
                            )
                        },
                    ));
                } else {
                    let first = format!("{digit} ");
                    let (label, _) = wrap(&label, width.saturating_sub(26).max(1), 0);
                    for (row, text) in label.into_iter().enumerate() {
                        option_lines.push(if row == 0 {
                            poll_option(t, option, poll.voters, &first, &text, width)
                        } else {
                            Line::from(format!("  {text}"))
                        });
                        choices.push(digit);
                    }
                }
            }
            let shown = usize::from(f.area().height.saturating_sub(8)).max(1);
            let max = option_lines.len().saturating_sub(shown);
            let first = (*scroll).min(max);
            lines.extend(option_lines.into_iter().skip(first).take(shown));
            let mut buttons = vec![
                (
                    if *show_voters { "Options" } else { "Voters" },
                    false,
                    key(KeyCode::Char('v')),
                ),
                ("Close", false, esc),
            ];
            if msg.mine && poll.active {
                buttons.insert(0, ("Close poll", true, key(KeyCode::Char('c'))));
            }
            let body = window(f, t, h, "poll", lines, &buttons, 64, false);
            h.pager = body;
            h.pager_max = max;
            if poll.active {
                for (n, digit) in choices.into_iter().skip(first).take(shown).enumerate() {
                    click_row(h, body, n + 2, key(KeyCode::Char(digit)));
                }
            }
        }
        Popup::ModLog(scroll) => {
            let Some(g) = m.group_index() else { return };
            let rows = m.engine.group_modlog(g);
            let mut lines = vec![Line::from(
                "Times are when this device learned the action, shown in UTC.",
            )];
            if rows.is_empty() {
                lines.push(Line::from(""));
                lines.push(Line::from(
                    "No moderation actions are known yet. The log starts when this device joins \
                     the group and starts anew after Clear history or a rejoin.",
                ));
            } else {
                lines.extend(rows.into_iter().map(|row| {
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
                    if row.uncertain {
                        Line::from(Span::styled(text, Style::new().fg(t.peach)))
                    } else {
                        Line::from(text)
                    }
                }));
            }
            modlog_pane(f, t, h, "moderation log", lines, *scroll);
        }
        Popup::Members(at) => {
            let Some(g) = m.current_group() else { return };
            let me = m.engine.me();
            let admins = g.admin_keys();
            let moderators = g.moderator_keys();
            let at_now = termchat_engine::engine::now();
            let rows: Vec<(char, String)> = g
                .members()
                .iter()
                .map(|x| {
                    // ADR-067: the shared resolver; the icon is the profile
                    // choice, never the local contact icon of a direct chat.
                    let mut label = g
                        .display_name_of(&x.ed25519)
                        .unwrap_or_else(|| "someone".into());
                    if let Some(icon) = g
                        .icon_of(&x.ed25519)
                        .and_then(termchat_engine::contact_icons::ContactIcon::at)
                    {
                        label = format!("{} {label}", icon.ascii());
                    }
                    if x.ed25519 == me {
                        label.push_str("  (you)");
                    }
                    match admins.iter().position(|k| *k == x.ed25519) {
                        Some(0) => label.push_str("  main admin"),
                        Some(_) => label.push_str("  admin"),
                        None if moderators.contains(&x.ed25519) => label.push_str("  moderator"),
                        None => {}
                    }
                    if g.mute_of(&x.ed25519)
                        .and_then(|write| write.until)
                        .is_some_and(|end| end > at_now)
                    {
                        label.push_str("  muted");
                    }
                    if m.engine.blocked_in_group(&x.ed25519) {
                        label.push_str("  blocked");
                    }
                    label.push_str(&format!("  {}", &fingerprint(&x.ed25519)[..11]));
                    for name in g.labels_of(&x.ed25519) {
                        label.push_str(" @");
                        label.push_str(name);
                    }
                    ('·', label)
                })
                .collect();
            let mut lines = menu_rows(t, &rows, *at, 52);
            let mut buttons: Vec<Button> = Vec::new();
            let main = g.is_admin() && admins.first() == Some(&me);
            if g.is_admin() {
                lines.push(Line::from(""));
                buttons.push(("a invite a contact", false, key(KeyCode::Char('a'))));
            }
            if m.group_index()
                .is_some_and(|gi| m.engine.can_edit_labels(gi))
            {
                buttons.push(("b Mention labels", false, key(KeyCode::Char('b'))));
            }
            buttons.push(("l moderation log", false, key(KeyCode::Char('l'))));
            if m.group_index()
                .is_some_and(|gi| m.engine.can_edit_channels(gi) || m.engine.channels_offered(gi))
            {
                buttons.push(("c channels", false, key(KeyCode::Char('c'))));
            }
            if main {
                buttons.push(("g group code", false, key(KeyCode::Char('g'))));
                buttons.push(("x remove", false, key(KeyCode::Char('x'))));
                buttons.push(("m admin on/off", false, key(KeyCode::Char('m'))));
                if g.members()
                    .get(*at)
                    .is_some_and(|x| x.ed25519 != me && !admins.contains(&x.ed25519))
                {
                    buttons.push(("o moderator on/off", false, key(KeyCode::Char('o'))));
                }
            }
            if let Some(gi) = m.group_index()
                && g.members()
                    .get(*at)
                    .is_some_and(|x| x.ed25519 != me && m.engine.can_mute_member(gi, &x.ed25519))
            {
                buttons.push(("t timeout", false, key(KeyCode::Char('t'))));
            }
            if g.members().get(*at).is_some_and(|x| x.ed25519 != me) {
                buttons.push(("B block in groups", false, key(KeyCode::Char('B'))));
                buttons.push(("R report and block", false, key(KeyCode::Char('R'))));
            }
            if main {
                buttons.push(("h hand over", false, key(KeyCode::Char('h'))));
            } else if g.is_admin() {
                buttons.push(("d step down", false, key(KeyCode::Char('d'))));
            }
            buttons.push(("esc close", false, esc));
            window(
                f,
                t,
                h,
                &format!("{} · members", clean(g.name())),
                lines,
                &buttons,
                56,
                false,
            );
        }
        Popup::SetStatus { text, dnd, end } => {
            let ends = m.status_ends();
            let end_label = ends.get(*end).map_or("No end", |(l, _)| l.as_str());
            let mut lines = plain(
                "Shown to your contacts inside the encryption; it is not sent to incognito contacts or groups.\nIt reaches each contact with the next message or within about ten minutes.",
            );
            lines.push(Line::from(""));
            lines.push(Line::from(format!(
                "do not disturb: {}",
                if *dnd { "on" } else { "off" }
            )));
            lines.push(Line::from(format!("end: {end_label}")));
            lines.push(Line::from(""));
            let count = text.chars().count();
            let max = termchat_core::proto::MAX_STATUS_CHARS;
            lines.push(Line::from(format!("text ({count}/{max}):")));
            lines.push(field(t, text, Some(text.cursor_chars()), 52));
            let rows: [(&str, &[Button]); 2] = [
                (
                    "",
                    &[
                        ("↵ save", true, key(KeyCode::Enter)),
                        ("^x clear", false, ctrl('x')),
                        ("esc cancel", false, esc),
                    ],
                ),
                (
                    "",
                    &[
                        ("^d do not disturb", false, ctrl('d')),
                        ("tab end", false, key(KeyCode::Tab)),
                    ],
                ),
            ];
            window_rows(f, t, h, "set status", lines, &rows, 56, false);
        }
        Popup::GroupProfile { nick, icon } => {
            let mut lines = plain(
                "Your name and icon in this group only, for everyone in it.\nAn empty nickname is your roster nickname; the letter is no icon.",
            );
            lines.push(Line::from(""));
            let drawing = icon
                .and_then(termchat_engine::contact_icons::ContactIcon::at)
                .map(|i| format!("{} {}", i.ascii(), i.name()))
                .unwrap_or_else(|| "letter (no icon)".into());
            lines.push(Line::from(format!("icon: {drawing}")));
            lines.push(Line::from(""));
            lines.push(Line::from("nickname:"));
            lines.push(field(t, nick, Some(nick.cursor_chars()), 52));
            let buttons = [
                ("↵ save", true, key(KeyCode::Enter)),
                ("tab icon (next one)", false, key(KeyCode::Tab)),
                ("esc cancel", false, esc),
            ];
            window(f, t, h, "your group profile", lines, &buttons, 56, false);
        }
        Popup::Introduce(to) => {
            let rows: Vec<(char, String)> = m
                .introducible()
                .iter()
                .map(|&k| ('·', name(m, &m.engine.data.contacts[k])))
                .collect();
            let lines = match rows.is_empty() {
                true => plain("Nobody to introduce them to yet."),
                false => {
                    let mut lines = plain(
                        "They are asked first and see this contact's nickname and fingerprint.",
                    );
                    lines.extend(menu_rows(t, &rows, *to, 52));
                    lines
                }
            };
            let buttons = [("↵ introduce", true, key(KeyCode::Enter)), cancel];
            window(f, t, h, "introduce to", lines, &buttons, 56, false);
        }
        Popup::AiFile {
            preview, contact, ..
        } => {
            let c = &m.engine.data.contacts[*contact];
            let settings = m.engine.ai_settings_at(*contact);
            let base_url = settings.as_ref().map(|s| s.base_url.as_str()).unwrap_or("");
            let host = termchat_engine::Engine::validate_ai_endpoint(base_url)
                .map(|e| e.host)
                .unwrap_or_else(|_| base_url.into());
            let mut lines = Vec::new();
            let mut put = |text: String| lines.extend(plain(&text));
            put(format!("File: {}", preview.name));
            put(format!(
                "Type: {}",
                if preview.image { "image" } else { "text" }
            ));
            put(format!(
                "Source size: {}",
                termchat_engine::data::size_text(preview.size)
            ));
            if let (Some(mime), Some(size)) = (&preview.output_mime, preview.output_size) {
                put(format!(
                    "Sent as: {mime}, {}",
                    termchat_engine::data::size_text(size as u32)
                ));
            }
            put(format!("To: {} at {host}", name(m, c)));
            put("The file goes to that provider in plaintext; no end-to-end encryption protects it there.".into());
            put("No byte leaves this device before you confirm.".into());
            let buttons = [("↵ send", true, key(KeyCode::Enter)), cancel];
            window(f, t, h, "send file to AI", lines, &buttons, 64, false);
        }
        Popup::Forward { to, confirm_ai, .. } => {
            let people = m.engine.data.people();
            let mut rows: Vec<(char, String)> = (0..people)
                .map(|i| {
                    let c = &m.engine.data.contacts[i];
                    let mut label = name(m, c);
                    if c.ai {
                        label.push_str(" — sent to the model provider");
                    }
                    ('·', label)
                })
                .collect();
            rows.extend(m.engine.data.groups.iter().map(|g| ('#', clean(g.name()))));
            let mut lines = menu_rows(t, &rows, *to, 52);
            if *confirm_ai {
                let where_to = m
                    .engine
                    .ai_settings_at(*to)
                    .map(|s| s.base_url)
                    .unwrap_or_default();
                let (first, second) = ai_notice(&where_to);
                lines.push(Line::from(""));
                for text in [
                    first,
                    second,
                    "A disappearing local copy is still plain text at the provider.".to_string(),
                    "Press Enter again to send.".to_string(),
                ] {
                    lines.push(Line::from(Span::styled(text, Style::new().fg(t.peach))));
                }
            }
            let buttons = [("↵ forward", true, key(KeyCode::Enter)), cancel];
            window(f, t, h, "forward to", lines, &buttons, 56, false);
        }
        Popup::Links {
            message,
            at,
            scroll,
        } => {
            let width = usize::from(f.area().width.min(72).saturating_sub(4)).max(1);
            let page = f.area().height.saturating_sub(5).max(1);
            let addresses = m.links(*message);
            let lines = if let Some(address) = addresses.get(*at) {
                let (mut rows, _) = wrap(address, width, 0);
                if rows.last().is_some_and(String::is_empty) {
                    rows.pop();
                }
                h.pager_max = rows.len().saturating_sub(usize::from(page));
                let start = (*scroll).min(h.pager_max);
                let mut summary = format!("{} of {} · ↑/↓ choose", at + 1, addresses.len());
                if h.pager_max > 0 {
                    summary.push_str(" · PgUp/PgDn scroll");
                }
                // Keep the summary on one row so a narrow terminal leaves the buttons in view.
                let mut lines = vec![Line::from(fit(&summary, width))];
                lines.extend(
                    rows.into_iter()
                        .skip(start)
                        .take(usize::from(page))
                        .map(Line::from),
                );
                lines
            } else {
                plain("Link address no longer here.")
            };
            let buttons = [("↵ copy address", true, key(KeyCode::Enter)), cancel];
            let body = window(f, t, h, "link address", lines, &buttons, 72, false);
            h.pager = Rect::new(body.x, body.y, body.width, page.min(body.height));
        }
        Popup::InviteToGroup(at) => {
            let Some(gi) = m.group_index() else { return };
            let rows: Vec<(char, String)> = m
                .engine
                .invitable(gi)
                .iter()
                .map(|&i| ('·', name(m, &m.engine.data.contacts[i])))
                .collect();
            let lines = match rows.is_empty() {
                true => {
                    plain("No contact to invite: everyone is in, or none of your contacts can be.")
                }
                false => menu_rows(t, &rows, *at, 52),
            };
            let buttons = [("↵ invite", true, key(KeyCode::Enter)), cancel];
            window(f, t, h, "invite to the group", lines, &buttons, 56, false);
        }
        Popup::RemoveMember(who) => {
            let name = m
                .current_group()
                .and_then(|g| g.members().iter().find(|x| x.ed25519 == *who))
                .map_or_else(String::new, |x| clean(&x.nickname));
            let lines = plain(&format!(
                "Remove {name} from the group?\nThe group moves to a new queue; they read nothing from now on."
            ));
            let buttons = [
                ("y remove", true, key(KeyCode::Char('y'))),
                ("esc keep", false, esc),
            ];
            window(f, t, h, "remove from the group", lines, &buttons, 64, true);
        }
        Popup::LinkCode(code) => {
            let mut lines = plain(
                "On your main device: Ctrl+P, v devices, a add, and paste this code.\nThen compare the fingerprint both screens show.\n",
            );
            lines.push(Line::styled(code.as_str(), strong));
            let buttons = [
                ("c copy", true, key(KeyCode::Char('c'))),
                ("esc close", false, esc),
            ];
            window(
                f,
                t,
                h,
                "link to my main device",
                lines,
                &buttons,
                76,
                false,
            );
        }
        Popup::GroupCode => {
            let live = m.group_index().and_then(|gi| m.engine.group_join_code(gi));
            let buttons = [
                ("c copy", true, key(KeyCode::Char('c'))),
                ("r revoke", false, key(KeyCode::Char('r'))),
                ("esc close", false, esc),
            ];
            match live {
                Some((code, until)) => {
                    let left = until.saturating_sub(termchat_engine::engine::now()) / 3600;
                    let mut lines = plain(
                        "One join per code. Whoever pastes it enters without a contact; you do not confirm.
It dies in a day, on a move and when you leave or lose the main admin role.
",
                    );
                    lines.push(Line::styled(code, strong));
                    lines.push(Line::from(""));
                    lines.push(Line::from(format!("dies in about {left} h")));
                    window(f, t, h, "group join code", lines, &buttons, 76, false);
                }
                None => {
                    let lines = plain(
                        "No live code. Press g in the members list to issue one.
",
                    );
                    window(f, t, h, "group join code", lines, &[cancel], 60, false);
                }
            }
        }
        Popup::JoinGroup { code, nick } => {
            let issuer = termchat_core::proto::GroupCode::decode(code)
                .map(|c| c.identity.ed25519)
                .ok();
            let mut lines = plain(
                "You do not know the group's name yet; it shows once you are in.
Members will see your keys and the nickname below. Joining is consent.
",
            );
            lines.push(Line::from(vec![
                Span::styled("issuer's fingerprint  ", Style::new().fg(t.subtext0)),
                Span::raw(issuer.map(|k| fingerprint(&k)).unwrap_or_default()),
            ]));
            lines.push(Line::from(""));
            lines.push(Line::from("Your nickname in the group:"));
            lines.push(field(t, nick, Some(nick.cursor_chars()), 46));
            let buttons = [("↵ join group", true, key(KeyCode::Enter)), cancel];
            window(f, t, h, "join with a code", lines, &buttons, 70, false);
        }
        Popup::ReportMember { who, input } => {
            let name = m
                .current_group()
                .and_then(|g| g.display_name_of(who))
                .unwrap_or_else(|| "this member".into());
            let mut lines = plain(&format!(
                "In your own words: what did {name} do? The text goes to the operator of the
relay hosting this group, who reads it. Nothing else is attached: no history,
no keys, no names. They get blocked in your groups either way.
",
            ));
            lines.push(Line::from(""));
            lines.push(field(t, input, Some(input.cursor_chars()), 66));
            let buttons = [("↵ report and block", true, key(KeyCode::Enter)), cancel];
            window(
                f,
                t,
                h,
                "report to the relay operator",
                lines,
                &buttons,
                76,
                false,
            );
        }
        Popup::Devices(at) => {
            let me = m.engine.me();
            let rows: Vec<(char, String)> = m
                .engine
                .device_rows()
                .iter()
                .enumerate()
                .map(|(n, (k, label))| {
                    let mut s = match label.is_empty() {
                        true => fingerprint(k)[..11].to_string(),
                        false => format!("{label}  {}", &fingerprint(k)[..11]),
                    };
                    if n == 0 {
                        s.push_str("  main");
                    }
                    if *k == me {
                        s.push_str("  (this device)");
                    }
                    ('·', s)
                })
                .collect();
            let mut lines = menu_rows(t, &rows, *at, 52);
            lines.push(Line::from(""));
            let mut buttons = Vec::new();
            if m.engine.is_primary() {
                buttons.push(("a add a device", true, key(KeyCode::Char('a'))));
                buttons.push(("r rename", false, key(KeyCode::Char('r'))));
                buttons.push(("x remove", false, key(KeyCode::Char('x'))));
            } else {
                lines.push(Line::from(
                    "Your main device adds, renames and removes them.",
                ));
            }
            buttons.push(("esc close", false, esc));
            window(f, t, h, "devices", lines, &buttons, 56, false);
        }
        Popup::AddDevice(s) => {
            let lines = vec![
                Line::from("On the new device: Ctrl+P, l. Paste its code here and press Enter."),
                Line::from(""),
                field(t, s, Some(s.cursor_chars()), 66),
            ];
            let buttons = [("↵ add", true, key(KeyCode::Enter)), cancel];
            window(f, t, h, "add a device", lines, &buttons, 70, false);
        }
        Popup::Link(i) if m.engine.link_waiting(*i) => {
            let lines = plain(
                "Reaching the new device… Its screen shows the fingerprint in a moment\n(through Tor this takes up to half a minute). Then compare.",
            );
            let buttons = [("n cancel", false, key(KeyCode::Char('n')))];
            window(f, t, h, "link a device", lines, &buttons, 72, false);
        }
        Popup::Link(_) => {
            let mut lines = plain(
                "Both screens show this fingerprint. Go on only if they are the same:\nsomeone who copied the link code would show another one.\n",
            );
            lines.push(Line::styled(m.engine.link_fingerprint(), strong));
            let buttons = [
                ("y the same", true, key(KeyCode::Char('y'))),
                ("n cancel", false, key(KeyCode::Char('n'))),
            ];
            window(f, t, h, "link a device", lines, &buttons, 72, false);
        }
        Popup::RenameDevice(_, s) => {
            let lines = vec![
                Line::from("A label like \"phone\" or \"laptop\", seen only on your own devices."),
                Line::from(""),
                field(t, s, Some(s.cursor_chars()), 46),
            ];
            let buttons = [("↵ save", true, key(KeyCode::Enter)), cancel];
            window(f, t, h, "rename a device", lines, &buttons, 60, false);
        }
        Popup::RemoveDevice(_) => {
            let lines = plain(
                "Remove this device?\nIt keeps what it has, and reads and sends nothing more.",
            );
            let buttons = [
                ("y remove", true, key(KeyCode::Char('y'))),
                ("esc keep", false, esc),
            ];
            window(f, t, h, "remove a device", lines, &buttons, 60, true);
        }
        Popup::MuteMember(who) => {
            let group = m.current_group();
            let name = group
                .and_then(|g| g.display_name_of(who))
                .unwrap_or_default();
            let mut lines = plain(&format!(
                "Mute {name} for a bounded time?\nTheir app stops offering the input, and apps hide what they write during the timeout. A modified client can still write: this is a cooperative timeout, not a ban."
            ));
            let active = group
                .and_then(|g| g.mute_of(who))
                .and_then(|write| write.until)
                .filter(|end| *end > termchat_engine::engine::now());
            if let Some(end) = active {
                lines.push(Line::from(""));
                lines.push(Line::from(format!(
                    "Muted until {} UTC now.",
                    termchat_engine::engine::utc_minute(end)
                )));
            }
            let mut buttons = vec![
                ("1 1 hour", true, key(KeyCode::Char('1'))),
                ("2 1 day", false, key(KeyCode::Char('2'))),
                ("3 7 days", false, key(KeyCode::Char('3'))),
            ];
            if active.is_some() {
                buttons.push(("u unmute", false, key(KeyCode::Char('u'))));
            }
            buttons.push(("esc cancel", false, esc));
            window(f, t, h, "mute a member", lines, &buttons, 66, true);
        }
        Popup::SshKey {
            from,
            keys,
            at,
            plan,
        } => {
            use crate::ssh::{Change, File};
            let Some(k) = keys.get(*at) else { return };
            let file = k.file().name();
            let mut text = match from.as_str() {
                "" => "From your Notes.".to_string(),
                name => format!("From {name}, a verified contact."),
            };
            if keys.len() > 1 {
                text += &format!(" Key {} of {}.", at + 1, keys.len());
            }
            text += &format!("\n\n{}\n{}\n\n", k.line(), k.fingerprint());
            let mut buttons = Vec::new();
            match plan {
                Ok(Change::Append(_)) => {
                    text += &format!("Adds this line to ~/.ssh/{file}.");
                    if k.file() == File::AuthorizedKeys {
                        text += "\nThis lets whoever holds the private key log in to this account.";
                    }
                    buttons.push(("y add", true, key(KeyCode::Char('y'))));
                }
                Ok(Change::Already) => text += &format!("Already in ~/.ssh/{file}."),
                Ok(Change::Replace { old, .. }) => {
                    text += "The host key changed. If you did not expect this, someone may be in the middle.\nOld:";
                    for fp in old {
                        text += &format!("\n  {fp}");
                    }
                    text += &format!(
                        "\nReplace puts the new line in ~/.ssh/{file} instead. Hashed lines stay: ssh-keygen -R HOST removes them."
                    );
                    buttons.push(("r replace", false, key(KeyCode::Char('r'))));
                }
                Err(e) => text += e,
            }
            if keys.len() > 1 {
                buttons.push(("tab next", false, key(KeyCode::Tab)));
            }
            buttons.push(("esc cancel", !matches!(plan, Ok(Change::Append(_))), esc));
            let lines = plain(&text);
            window(
                f,
                t,
                h,
                "SSH key",
                lines,
                &buttons,
                76,
                matches!(plan, Ok(Change::Replace { .. })),
            );
        }
        Popup::RemoveForEveryone(_) => {
            let lines = plain(
                "Delete this message for everyone?\nApps that accept the removal wipe it and show who removed it. A copy, screenshot or old client can keep what it already had.",
            );
            let buttons = [
                ("y delete", true, key(KeyCode::Char('y'))),
                ("esc keep", false, esc),
            ];
            window(f, t, h, "delete for everyone", lines, &buttons, 64, true);
        }
        Popup::Admin(what, who) => {
            let name = m
                .current_group()
                .and_then(|g| g.display_name_of(who))
                .unwrap_or_default();
            let (title, text) = match what {
                AdminChange::Make => (
                    "make an admin",
                    format!(
                        "Make {name} an admin?\nThey can invite their own contacts. Only you remove people,\nset the timer and make admins. Choose someone you trust:\nan admin can also cut a member off at the relay."
                    ),
                ),
                AdminChange::Unmake => (
                    "remove an admin",
                    format!(
                        "Take the admin role from {name}?\nThey stay a member. The group moves to a new queue,\nso the key they held opens nothing."
                    ),
                ),
                AdminChange::StepDown => (
                    "step down",
                    "Stop being an admin?\nYou stay a member; the main admin moves the group."
                        .to_string(),
                ),
                AdminChange::HandOver => (
                    "hand the group over",
                    format!(
                        "Make {name} the main admin?\nYou can no longer remove people, set the timer or\nmake admins. They move the group to a new queue."
                    ),
                ),
                AdminChange::MakeModerator => (
                    "make a moderator",
                    format!(
                        "Make {name} a moderator?\nThey can remove ordinary members' messages and mute\nordinary members. They cannot invite, remove members,\npin, or act on admins and other moderators."
                    ),
                ),
                AdminChange::RemoveModerator => (
                    "remove a moderator",
                    format!(
                        "Take the moderator role from {name}?\nThey stay a member. Making them an admin or removing\nthem from the group ends the role too."
                    ),
                ),
            };
            let lines = plain(&text);
            let mut buttons = vec![("y yes", true, key(KeyCode::Char('y')))];
            if *what == AdminChange::HandOver {
                buttons = vec![
                    ("y hand over, stay", true, key(KeyCode::Char('y'))),
                    ("l hand over, leave", false, key(KeyCode::Char('l'))),
                ];
            }
            buttons.push(("esc cancel", false, esc));
            window(f, t, h, title, lines, &buttons, 66, true);
        }
        Popup::ClearHistory => {
            let lines = plain(match m.current().is_some_and(|c| c.notes) {
                true => {
                    "Delete every note here on this device?\nYour other devices keep theirs.\nThis cannot be undone."
                }
                false => {
                    "Delete every message here on this device?\nThe others, and your other devices, keep theirs.\nWhat is still on its way stays. This cannot be undone."
                }
            });
            let buttons = [
                ("y clear", true, key(KeyCode::Char('y'))),
                ("esc keep", false, esc),
            ];
            window(f, t, h, "clear the history", lines, &buttons, 60, true);
        }
        Popup::DeleteHere => {
            let lines = plain(&format!(
                "Delete {} message(s) here on this device?\nThe others, and your other devices, keep theirs.\nWhat is still on its way stays. This cannot be undone.",
                m.marked.len()
            ));
            let buttons = [
                ("y delete", true, key(KeyCode::Char('y'))),
                ("esc keep", false, esc),
            ];
            window(f, t, h, "delete here", lines, &buttons, 60, true);
        }
        Popup::LeaveGroup => {
            let note = m.current_group().map(|g| g.leave_note(m.engine.me()));
            let lines = plain(&format!("Leave this group?\n{}", note.unwrap_or_default()));
            let buttons = [
                ("y leave", true, key(KeyCode::Char('y'))),
                ("esc stay", false, esc),
            ];
            window(f, t, h, "leave the group", lines, &buttons, 60, true);
        }
        Popup::Channels(at) => {
            let Some(g) = m.current_group() else { return };
            let Some(gi) = m.group_index() else { return };
            let channels = m.channel_rows();
            let at = (*at).min(channels.len().saturating_sub(1));
            let rows: Vec<(char, String)> = channels
                .iter()
                .map(|(feed, c)| {
                    let mut label = match feed {
                        termchat_engine::engine::GroupFeed::Former => clean(&c.name),
                        _ => format!("#{}", clean(&c.name)),
                    };
                    if c.unread > 0 {
                        label.push_str(&format!("  {} unread", c.unread));
                    }
                    if crate::engine::muted(c.mute_until) {
                        label.push_str("  muted");
                    }
                    if c.admins_only {
                        label.push_str("  only admins post");
                    }
                    if !c.former && !c.write_open {
                        label.push_str("  sending…");
                    }
                    (if *feed == m.feed { '›' } else { '·' }, label)
                })
                .collect();
            let mut lines = menu_rows(t, &rows, at, 44);
            lines.push(Line::from(""));
            let mut buttons: Vec<Button> = vec![
                ("↵ open", true, key(KeyCode::Enter)),
                ("m mute", false, key(KeyCode::Char('m'))),
            ];
            if m.engine.can_edit_channels(gi) {
                buttons.push(("n new", false, key(KeyCode::Char('n'))));
                if channels.get(at).is_some_and(|(_, c)| !c.former) {
                    buttons.push(("r rules", false, key(KeyCode::Char('r'))));
                }
                let custom = channels.get(at).is_some_and(|(_, c)| !c.former && at > 0);
                if custom {
                    buttons.push(("e rename", false, key(KeyCode::Char('e'))));
                    buttons.push(("u up", false, key(KeyCode::Char('u'))));
                    buttons.push(("d down", false, key(KeyCode::Char('d'))));
                    buttons.push(("x delete", false, key(KeyCode::Char('x'))));
                }
            }
            buttons.push(("esc close", false, esc));
            window(
                f,
                t,
                h,
                &format!("{} · channels", clean(g.name())),
                lines,
                &buttons,
                52,
                false,
            );
        }
        Popup::ChannelName(id, s, admins_only) => {
            let lines = vec![
                Line::from("Letters, digits, - and _; up to 24 characters."),
                Line::from(""),
                field(t, s, Some(s.cursor_chars()), 30),
                Line::from(format!(
                    "Tab [{}] Only admins can post",
                    if *admins_only { "x" } else { " " }
                )),
            ];
            let buttons = [("↵ Save", true, key(KeyCode::Enter)), cancel];
            let title = if id.is_some() {
                "Rename channel"
            } else {
                "Create channel"
            };
            window(f, t, h, title, lines, &buttons, 40, false);
        }
        Popup::ChannelRules {
            channel,
            slow,
            speakers,
            at,
        } => {
            let secs = termchat_core::proto::SLOW_MODE_SECS[*slow];
            let label = match secs {
                0 => "Off".to_string(),
                s => termchat_engine::engine::slow_label(s),
            };
            let mut lines = vec![
                Line::from(format!("Slow mode  ← {label} →")),
                Line::styled(
                    "Members wait this long between posts. Admins and moderators do not.",
                    Style::new().fg(t.subtext0),
                ),
            ];
            let choices = m.speaker_choices(*channel);
            if !choices.is_empty() {
                lines.push(Line::from(""));
                lines.push(Line::from(
                    "Speakers post here like admins. Space marks one.",
                ));
                let rows: Vec<(char, String)> = choices
                    .iter()
                    .map(|(k, name)| {
                        let on = if speakers.contains(k) { "x" } else { " " };
                        (' ', format!("[{on}] {}", clean(name)))
                    })
                    .collect();
                lines.extend(menu_rows(t, &rows, *at, 46));
                let (older, unknown) = m
                    .group_index()
                    .map_or((0, 0), |g| m.engine.rules_older_members(g));
                if older + unknown > 0 {
                    lines.push(Line::styled(
                        format!(
                            "Apps older than 0.80 do not show speakers' posts: {older} members run one, {unknown} unknown."
                        ),
                        Style::new().fg(t.yellow),
                    ));
                }
            }
            let buttons = [("↵ Save", true, key(KeyCode::Enter)), cancel];
            window(f, t, h, "Channel rules", lines, &buttons, 50, false);
        }
        Popup::RemoveChannel(_) => {
            let lines = plain(
                "Remove this channel for everyone?\nIts messages stay readable under former channels on each device.",
            );
            let buttons = [("↵ Remove", true, key(KeyCode::Enter)), cancel];
            window(f, t, h, "Delete channel", lines, &buttons, 50, true);
        }
        Popup::MentionLabels(_, s) => {
            let lines = vec![
                Line::from("Separate with commas. Leave empty to clear."),
                Line::from(""),
                field(t, s, Some(s.cursor_chars()), 46),
            ];
            let buttons = [("↵ Save", true, key(KeyCode::Enter)), cancel];
            window(f, t, h, "Mention labels", lines, &buttons, 50, false);
        }
        Popup::Rename(s) => {
            let lines = vec![
                Line::from("New name, only on this device. Empty resets it."),
                Line::from(""),
                field(t, s, Some(s.cursor_chars()), 46),
            ];
            let buttons = [("↵ save", true, key(KeyCode::Enter)), cancel];
            window(f, t, h, "rename", lines, &buttons, 50, false);
        }
        Popup::Report(text) => {
            let mut lines = plain(
                "The relay operator will READ the text below. The relay does not know who\nwrote it, so it cannot ban anyone. The contact gets blocked.\n",
            );
            lines.extend(
                clean(text)
                    .lines()
                    .map(|l| Line::styled(l.to_string(), Style::new().fg(t.subtext0))),
            );
            let buttons = [
                ("y report and block", true, key(KeyCode::Char('y'))),
                cancel,
            ];
            window(
                f,
                t,
                h,
                "report to the relay operator",
                lines,
                &buttons,
                76,
                true,
            );
        }
        Popup::Leaving => {
            let lines = plain("Telling your contacts and the relay…");
            window(f, t, h, "wipe everything", lines, &[], 50, false);
        }
        Popup::WipeAnyway(why) => {
            let lines = plain(&format!("{why}\nWipe without telling your contacts?"));
            let buttons = [
                ("y wipe", true, key(KeyCode::Char('y'))),
                ("esc cancel", false, esc),
            ];
            window(f, t, h, "wipe everything", lines, &buttons, 60, true);
        }
        Popup::Unsend(_) => {
            let lines = plain(match m.current().is_some_and(|c| c.notes) {
                true => "Delete this note?\nIt goes from your other devices too.",
                false => {
                    "Delete this message for both of you?\nTheir app removes it; a copy or screenshot they made stays."
                }
            });
            let buttons = [
                ("y delete", true, key(KeyCode::Char('y'))),
                ("esc keep", false, esc),
            ];
            window(f, t, h, "delete message", lines, &buttons, 64, true);
        }
        Popup::Delete => {
            let ai = m.current().is_some_and(|c| c.ai);
            let lines = plain(match ai {
                true => "Delete the AI contact, its local history, settings and stored key?",
                false => "Delete this contact and the chat?",
            });
            let buttons = [
                ("y delete", true, key(KeyCode::Char('y'))),
                ("esc keep", false, esc),
            ];
            window(f, t, h, "delete contact", lines, &buttons, 50, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_strips_escapes_and_bidi() {
        assert_eq!(clean("hi\x1b[2Jthere\u{202E}lol\nok"), "hi[2Jtherelol ok");
        assert_eq!(clean("Ёжик 🦔"), "Ёжик 🦔");
    }

    #[test]
    fn wrap_places_the_cursor() {
        let (rows, at) = wrap("abcdef", 4, 5);
        assert_eq!(rows, ["abcd", "ef"]);
        assert_eq!(at, (1, 1));
        // Cursor at the end of a full row moves to a new one.
        let (rows, at) = wrap("abcd", 4, 4);
        assert_eq!(rows, ["abcd", ""]);
        assert_eq!(at, (1, 0));
        assert_eq!(wrap("", 4, 0), (vec![String::new()], (0, 0)));
        // Wide characters take two columns.
        assert_eq!(wrap("日本語", 4, 3).0, ["日本", "語"]);
        assert_eq!(
            wrap("аб\n\nв", 4, 4),
            (vec!["аб".into(), String::new(), "в".into()], (2, 0))
        );
        // A tab shows as four columns; the cursor after it sits past them.
        assert_eq!(wrap("\tx", 8, 1), (vec!["    x".into()], (0, 4)));
    }

    #[test]
    fn diff_colours_follow_every_palette_and_keep_the_markers() {
        let source = "```patch\n--- old\n+++ new\n@@\n-foo\n+bar\n```";
        for (name, t) in crate::theme::THEMES.iter() {
            let (lines, _) = message_lines(t, source, 40, true);
            let expected = [t.overlay1, t.overlay1, t.accent, t.red, t.green];
            assert_eq!(lines.len(), expected.len());
            for (line, color) in lines.iter().zip(expected) {
                assert_eq!(line.spans[0].style.fg, Some(color), "{name}");
            }
            assert_eq!(lines[3].to_string(), "-foo");
            assert_eq!(lines[4].to_string(), "+bar");
        }
    }

    #[test]
    fn message_markdown_keeps_full_links_and_clips_fenced_code() {
        let t = crate::theme::by_name("catppuccin");
        let address = "https://example.org/complete";
        let source = format!("> **word** [label]({address})\n```\n日本語です\n```");
        let (raw, raw_code) = message_lines(t, &source, 5, false);
        assert!(!raw_code);
        assert_eq!(
            raw.iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
            source
        );
        let (lines, code_last) = message_lines(t, &source, 5, true);
        assert!(code_last);
        assert_eq!(lines[0].to_string(), format!("│ word label <{address}>"));
        assert!(
            lines[0].spans[1]
                .style
                .add_modifier
                .contains(Modifier::BOLD)
        );
        assert_eq!(lines[1].to_string(), "日本…");
        assert_eq!(lines[1].width(), 5);

        use ratatui::{Terminal, backend::TestBackend};
        let Ok(mut terminal) = Terminal::new(TestBackend::new(10, 12));
        assert!(
            terminal
                .draw(|f| {
                    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), f.area());
                })
                .is_ok()
        );
        let buffer = terminal.backend().buffer();
        let shown: String = buffer
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>()
            .chars()
            .filter(|ch| *ch != ' ')
            .collect();
        assert!(shown.contains(&format!("<{address}>")), "{shown}");
    }

    #[test]
    fn news_starts_with_this_version() {
        let v = format!("## {}\n", env!("CARGO_PKG_VERSION"));
        assert!(news().contains(&v), "CHANGELOG.md has no {v}");
    }

    #[test]
    fn manual_is_the_guide() {
        let m = manual();
        assert!(m.starts_with("# First run"), "{}", &m[..40]);
        let t0 = crate::theme::by_name("catppuccin");
        assert_eq!(markdown(t0, "# First run", "")[0].to_string(), "FIRST RUN");
        assert!(m.contains("# If something goes wrong"));
        assert!(!m.contains("title:") && !m.contains("Русская версия"));
        let t = crate::theme::by_name("catppuccin");
        let lines = markdown(t, "## A\n- **b** `c` [d](e)\n|---|\n| x | y |", "");
        let text: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        assert_eq!(text, ["A", " • b c d", "x  │  y"]);
        assert_eq!(markdown(t, "one\ntwo\n\nthree", "tw").len(), 2);
    }

    #[test]
    fn window_rows_click_where_drawn() {
        use ratatui::{Terminal, backend::TestBackend};
        let t = crate::theme::by_name("catppuccin");
        let k = |c| key(KeyCode::Char(c));
        let first: &[Button] = &[("1 Going", true, k('1')), ("2 Maybe", false, k('2'))];
        let second: &[Button] = &[
            ("5 at start", false, k('5')),
            ("6 15 min before", true, k('6')),
        ];
        let third: &[Button] = &[("esc close", false, k('x'))];
        let rows = [("Answer", first), ("Remind me", second), ("", third)];
        let mut h = Hits::default();
        let Ok(mut terminal) = Terminal::new(TestBackend::new(80, 24));
        let body = vec![Line::from("Dinner"), Line::from("at home")];
        assert!(
            terminal
                .draw(|f| {
                    window_rows(f, t, &mut h, "event", body, &rows, 72, false);
                })
                .is_ok()
        );
        let buffer = terminal.backend().buffer();
        assert_eq!(h.keys.len(), 5);
        for (rect, event) in &h.keys {
            let shown: String = (rect.x..rect.x + rect.width)
                .map(|x| buffer[(x, rect.y)].symbol())
                .collect();
            let KeyCode::Char(c) = event.code else {
                panic!("not a char key");
            };
            let want = if c == 'x' {
                "esc".to_string()
            } else {
                c.to_string()
            };
            assert!(shown.trim().starts_with(&want), "{c}: {shown:?}");
        }
    }

    #[test]
    fn fit_cuts_to_width() {
        assert_eq!(fit("alice", 10), "alice");
        assert_eq!(fit("alexandra", 5), "alex…");
        assert_eq!(fit("日本語です", 5), "日本…");
    }
}

/// ADR-037: a QR code in half blocks, two rows of modules per line, dark on
/// white whatever the terminal's theme, with a two-module margin.
fn qr_lines(text: &str) -> Vec<Line<'static>> {
    let Ok(code) = qrcode::QrCode::with_error_correction_level(text, qrcode::EcLevel::L) else {
        return Vec::new();
    };
    let width = code.width();
    let dark = code.to_colors();
    let margin = 2;
    let side = width + 2 * margin;
    let at = |x: usize, y: usize| {
        let inside = (margin..margin + width).contains(&x) && (margin..margin + width).contains(&y);
        inside && dark[(y - margin) * width + (x - margin)] == qrcode::Color::Dark
    };
    let ink = Style::new().fg(Color::Black).bg(Color::White);
    (0..side)
        .step_by(2)
        .map(|y| {
            let row: String = (0..side)
                .map(|x| match (at(x, y), at(x, y + 1)) {
                    (true, true) => '█',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    (false, false) => ' ',
                })
                .collect();
            Line::from(Span::styled(row, ink))
        })
        .collect()
}

#[cfg(test)]
mod qr_tests {
    use super::*;

    /// The half blocks give back exactly the code's modules, with the margin.
    #[test]
    fn qr_lines_draw_every_module() {
        let text = "TERMCHAT-SAFETY:123456789012345678901234567890123456789012345678901234567890";
        let code = qrcode::QrCode::with_error_correction_level(text, qrcode::EcLevel::L).unwrap();
        let (width, dark) = (code.width(), code.to_colors());
        let lines = qr_lines(text);
        let side = width + 4;
        assert_eq!(lines.len(), side.div_ceil(2));
        assert!(
            side <= 40 && lines.len() <= 20,
            "fits a 80x24 terminal: {side}"
        );
        for (row, line) in lines.iter().enumerate() {
            let chars: Vec<char> = line.spans[0].content.chars().collect();
            assert_eq!(chars.len(), side);
            for (x, ch) in chars.iter().enumerate() {
                let (top, bottom) = match ch {
                    '█' => (true, true),
                    '▀' => (true, false),
                    '▄' => (false, true),
                    _ => (false, false),
                };
                for (y, got) in [(2 * row, top), (2 * row + 1, bottom)] {
                    let want = (2..2 + width).contains(&x)
                        && (2..2 + width).contains(&y)
                        && dark[(y - 2) * width + (x - 2)] == qrcode::Color::Dark;
                    assert_eq!(got, want, "module {x},{y}");
                }
            }
        }
    }
}

/// A chat's local icon as the terminal shows it: two ASCII characters and a space.
fn ascii_icon(icon: Option<&str>) -> String {
    icon.and_then(termchat_engine::contact_icons::ContactIcon::from_name)
        .map(|i| format!("{} ", i.ascii()))
        .unwrap_or_default()
}

/// A member's name colour: the same slot the other apps use (`themes::name_slot`).
fn name_colour(t: &Palette, key: &termchat_core::proto::Ed25519Key) -> Color {
    match termchat_engine::themes::name_slot(key) {
        12 => t.green,
        13 => t.yellow,
        15 => t.teal,
        16 => t.peach,
        _ => t.mauve,
    }
}
