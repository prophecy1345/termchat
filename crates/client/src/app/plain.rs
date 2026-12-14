//! One session, one append-only stream. No script inbox is consumed.
use super::*;
use engine::GroupFeed;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

mod lines;
mod terminal;
pub use terminal::run;

fn number<T: PartialEq>(list: &mut Vec<T>, key: T) -> usize {
    if let Some(i) = list.iter().position(|v| v == &key) {
        return i + 1;
    }
    list.push(key);
    list.len()
}
fn index(s: &str) -> Result<usize, String> {
    s.parse::<usize>()
        .ok()
        .and_then(|n| n.checked_sub(1))
        .ok_or_else(|| "expected a positive number".into())
}
fn split(s: &str) -> (&str, &str) {
    s.split_once(char::is_whitespace)
        .map_or((s, ""), |(a, b)| (a, b.trim()))
}
fn chat(m: &Main, i: usize) -> Option<HitChat> {
    match i.checked_sub(m.engine.data.people()) {
        None => Some(HitChat::Contact(m.engine.data.contacts[i].key)),
        Some(g) => Some(HitChat::Group(m.engine.data.groups.get(g)?.id)),
    }
}
fn locate(m: &Main, id: HitChat) -> Option<usize> {
    match id {
        HitChat::Contact(key) => m.engine.index(&key).filter(|&i| i < m.engine.data.people()),
        HitChat::Group(id) => m
            .engine
            .data
            .groups
            .iter()
            .position(|g| g.id == id)
            .map(|i| i + m.engine.data.people()),
    }
}
fn messages(m: &Main, i: usize) -> &[Msg] {
    match i.checked_sub(m.engine.data.people()) {
        None => &m.engine.data.contacts[i].messages,
        Some(g) => &m.engine.data.groups[g].messages,
    }
}

// Keep the author as well as the wire id (ADR-062). Files lack wire message ids.
type Key = (
    Option<u64>,
    bool,
    u64,
    Option<Ed25519Key>,
    Option<u32>,
    [u8; 16],
    Option<u64>,
);
fn key(msg: &Msg) -> Key {
    (
        msg.id,
        msg.mine,
        msg.at,
        msg.author,
        msg.file.as_ref().map(|f| f.id),
        msg.channel,
        // Several system lines can arrive in the same second without an id.
        (msg.id.is_none() && msg.file.is_none()).then(|| {
            let mut h = DefaultHasher::new();
            msg.text.hash(&mut h);
            h.finish()
        }),
    )
}
#[derive(Default)]
struct Session {
    chats: Vec<HitChat>,
    channels: Vec<(usize, GroupFeed)>,
    active: Option<(usize, GroupFeed)>,
    numbers: HashMap<(usize, Key), usize>,
    last: usize,
    seen: HashMap<Key, (u64, Option<&'static str>)>,
    pending: HashMap<usize, (HitChat, Key, &'static str)>,
    unread: HashMap<usize, (usize, bool)>,
    before: Option<Key>,
    day: String,
    out: Vec<String>,
    once: bool,
}
impl Session {
    fn say(&mut self, text: impl AsRef<str>) {
        self.out.push(lines::clean(text.as_ref()))
    }
    fn date(&mut self, at: u64) -> String {
        let (day, time) = lines::local(at);
        if day != self.day {
            self.say(&day);
            self.day = day;
        }
        time
    }
    fn id(&mut self, msg: &Msg) -> usize {
        let Some((chat, _)) = self.active else {
            return 0;
        };
        *self.numbers.entry((chat, key(msg))).or_insert_with(|| {
            self.last += 1;
            self.last
        })
    }
    fn row(&self, m: &Main, arg: &str) -> Result<usize, String> {
        let n = index(arg)? + 1;
        let (chat, _) = self.active.ok_or("open a chat first")?;
        let mut rows =
            m.messages().iter().enumerate().filter(|(i, msg)| {
                m.in_feed(*i) && self.numbers.get(&(chat, key(msg))) == Some(&n)
            });
        let (i, msg) = rows.next().ok_or("message unavailable in this chat")?;
        if rows.next().is_some()
            || msg.deleted
            || msg.expires_at.is_some_and(|t| t <= engine::now())
        {
            return Err("message unavailable".into());
        }
        Ok(i)
    }
    fn show(&mut self, m: &Main, i: usize) {
        let msg = &m.messages()[i];
        let n = self.id(msg);
        let time = self.date(msg.at);
        let reply = msg
            .reply_to
            .and_then(|r| {
                m.messages()[..i].iter().find(|q| {
                    !q.deleted
                        && if m.current_group().is_some() {
                            msg.quotes_in_group(q)
                        } else {
                            q.id == Some(r.id) && q.mine != r.theirs
                        }
                })
            })
            .map(|q| self.id(q));
        self.say(lines::message(m, i, n, &time, reply));
    }
    fn page(&mut self, m: &Main, older: bool) {
        let end = if older {
            let Some(at) = self
                .before
                .and_then(|k| m.messages().iter().position(|msg| key(msg) == k))
            else {
                self.say("Use /latest to restart history");
                return;
            };
            at
        } else {
            m.messages().len()
        };
        let rows: Vec<_> = (0..end).rev().filter(|&i| m.in_feed(i)).take(10).collect();
        if let Some(&start) = rows.last() {
            self.before = Some(key(&m.messages()[start]));
        } else if older {
            self.say("No older messages")
        } else {
            self.date(engine::now());
            self.say("No messages")
        }
        for i in rows.into_iter().rev() {
            self.show(m, i)
        }
    }
    fn list(&mut self, m: &Main, cmd: &str) {
        let data = &m.engine.data;
        let mut requests = 0;
        for c in data.contacts.iter().take(data.people()) {
            let n = number(&mut self.chats, HitChat::Contact(c.key));
            let request = m.engine.is_request(&c.key);
            let (old, asked) = self
                .unread
                .insert(n, (c.unread, request))
                .unwrap_or_default();
            requests += usize::from(request);
            if cmd == "/chats" || (request && (cmd == "/requests" || !asked)) {
                self.say(lines::contact(m, c, n))
            } else if cmd.is_empty() && c.unread > old && !engine::muted(c.muted_until) {
                self.say(format!("Chat {n}, {} unread", c.unread))
            }
        }
        if cmd == "/requests" && requests == 0 {
            self.say("No contact requests")
        }
        for g in &data.groups {
            let n = number(&mut self.chats, HitChat::Group(g.id));
            let (old, _) = self.unread.insert(n, (g.unread, false)).unwrap_or_default();
            if cmd == "/chats"
                || (cmd.is_empty()
                    && g.unread > old
                    && !engine::muted(g.muted_until)
                    && g.messages
                        .last()
                        .is_none_or(|msg| !g.channel_muted(&msg.channel)))
            {
                let state = if g.left { ", read only" } else { "" };
                self.say(format!(
                    "Chat {n}, group {}{state}, {} unread",
                    g.name(),
                    g.unread
                ))
            }
        }
    }
    fn channels(&mut self, m: &Main, all: bool) {
        let (Some(g), Some((n, _))) = (m.current_group(), self.active) else {
            self.say("Open a group first");
            return;
        };
        for (feed, info) in m.channel_rows() {
            let id = number(&mut self.channels, (n, feed));
            if all || feed == m.feed {
                let state = if g.left || info.former {
                    ", read only"
                } else if info.admins_only {
                    ", restricted posting"
                } else {
                    ""
                };
                self.say(format!(
                    "Group {}, channel {id}, {}{state}, {} unread",
                    g.name(),
                    info.name,
                    info.unread
                ))
            }
        }
    }
    // Compare after a relay event, tick or submission, never on each keystroke.
    fn refresh(&mut self, m: &Main) {
        self.list(m, "");
        let current = chat(m, m.selected).map(|c| (number(&mut self.chats, c), m.feed));
        let changed = current != self.active;
        self.active = current;
        if changed {
            self.before = None;
            self.day.clear();
            self.once = false;
            if let Some((n, _)) = current {
                if let Some(c) = m.current() {
                    let header = lines::contact(m, c, n);
                    if !self.out.contains(&lines::clean(&header)) {
                        self.say(header)
                    }
                } else {
                    self.channels(m, false)
                }
                self.page(m, false)
            }
        }
        let mut next = HashMap::with_capacity(self.seen.len());
        for (i, msg) in m
            .messages()
            .iter()
            .enumerate()
            .filter(|(i, _)| m.in_feed(*i))
        {
            let k = key(msg);
            let mut hash = DefaultHasher::new();
            (
                &msg.text,
                msg.deleted,
                msg.edited,
                matches!(msg.once, Some(data::Once::Held(_))),
            )
                .hash(&mut hash);
            let stamp = hash.finish();
            let state = lines::status(msg);
            next.insert(k, (stamp, state));
            let prior = self.seen.get(&k).copied();
            if !changed && prior.map(|v| v.0) != Some(stamp) {
                self.show(m, i)
            }
            if let Some(state) = state
                && let Some(id) = chat(m, m.selected)
            {
                let waiting = matches!(msg.status, data::Status::Queued | data::Status::Sending(_));
                let announce = !changed && prior.and_then(|v| v.1) != Some(state);
                if (!announce && !waiting) || m.current().is_some_and(|c| c.notes || c.ai) {
                    continue;
                }
                let n = self.id(msg);
                if announce
                    && !self.pending.contains_key(&n)
                    && let Some(line) = lines::delivery(n, msg)
                {
                    self.say(line)
                }
                if waiting {
                    self.pending.entry(n).or_insert((id, k, state));
                }
            }
        }
        if !changed && let Some((n, _)) = current {
            for &k in self.seen.keys().filter(|k| !next.contains_key(*k)) {
                if let Some(id) = self.numbers.remove(&(n, k)) {
                    self.out.push(format!("Message {id} no longer available"))
                }
            }
        }
        self.seen = next;
        self.pending.retain(|&n, (id, k, last)| {
            let Some(msg) =
                locate(m, *id).and_then(|i| messages(m, i).iter().find(|msg| key(msg) == *k))
            else {
                return false;
            };
            let Some(state) = lines::status(msg) else {
                return false;
            };
            if state != *last {
                *last = state;
                if let Some(line) = lines::delivery(n, msg) {
                    self.out.push(lines::clean(&line))
                }
            }
            matches!(msg.status, data::Status::Queued | data::Status::Sending(_))
        });
    }

    fn submit(&mut self, m: &mut Main, text: &str) -> Result<(), String> {
        if self.once {
            self.once = false;
            return m.engine.send_once(m.selected, text);
        }
        let (cmd, arg) = split(text);
        match cmd {
            "/chats" | "/requests" if arg.is_empty() => self.list(m, cmd),
            "/channels" if arg.is_empty() => self.channels(m, true),
            "/chat" | "/accept" => {
                let &id = self.chats.get(index(arg)?).ok_or("unknown chat")?;
                let i = locate(m, id).ok_or("chat unavailable")?;
                if cmd == "/accept" {
                    let HitChat::Contact(k) = id else {
                        return Err("not a contact".into());
                    };
                    if !m.engine.is_request(&k) {
                        return Err("no pending request".into());
                    }
                    m.engine.accept(i);
                    if m.engine.is_request(&k) {
                        return Err("could not accept request".into());
                    }
                    self.say("Request accepted")
                } else {
                    m.select(i);
                    self.active = None;
                }
            }
            "/channel" => {
                let &(n, feed) = self.channels.get(index(arg)?).ok_or("unknown channel")?;
                m.group_index().ok_or("open a group first")?;
                if self.active != Some((n, m.feed)) || !m.channel_rows().iter().any(|r| r.0 == feed)
                {
                    return Err("channel unavailable".into());
                }

                m.switch_feed(feed);
                self.active = None;
            }
            "/older" | "/latest" if arg.is_empty() => self.page(m, cmd == "/older"),
            "/thread" => {
                let i = self.row(m, arg)?;
                let rows = m.thread_rows(MsgKey::of(&m.messages()[i]));
                if rows.is_empty() {
                    return Err("no thread here".into());
                }
                for row in rows {
                    if m.in_feed(row) {
                        self.show(m, row)
                    }
                }
            }
            "/reply" => {
                let (target, body) = split(arg);
                let i = self.row(m, target)?;
                let msg = &m.messages()[i];
                if body.is_empty() || msg.once.is_some() || msg.id.is_none() {
                    return Err("cannot reply, use /reply N text".into());
                }
                if let Some(g) = m.group_index() {
                    m.write_channel()?;
                    m.engine.reply_group_in_thread(g, i, body)?
                } else {
                    m.engine.reply(m.selected, i, body)?
                }
            }
            _ if commands::reserved(text) && !text.starts_with("//") => {
                let draft = std::mem::replace(&mut m.input, Input::from(text));
                m.run_command();
                m.input = draft;
                match m.popup.take() {
                    Some(Popup::Commands) => {
                        for (name, args, about) in commands::help_rows() {
                            self.say(format!("{name} {args} - {about}"))
                        }
                        for line in [
                            "/chats, /chat N, /channels, /channel N",
                            "/older, /latest, /reply N text, /thread N",
                            "/requests, /accept N, /open N",
                            "/lock, /quit",
                        ] {
                            self.say(line)
                        }
                    }
                    Some(Popup::Search(s)) => {
                        let rows = engine::search_rows(m.messages(), &s);
                        if rows.is_empty() {
                            self.say("No matches")
                        }
                        for &i in rows.iter().rev().take(SEARCH_ALL_LIMIT) {
                            self.show(m, i)
                        }
                    }
                    Some(Popup::SearchAll(s)) => {
                        if s.hits.is_empty() {
                            self.say("No matches")
                        }
                        for hit in &s.hits {
                            let n = number(&mut self.chats, hit.chat);
                            let channel = match hit.chat {
                                HitChat::Group(id) => m
                                    .engine
                                    .data
                                    .groups
                                    .iter()
                                    .position(|g| g.id == id)
                                    .map(|g| {
                                        let feed = m.feed_of(g, hit.row);
                                        let c = number(&mut self.channels, (n, feed));
                                        format!(", channel {c}")
                                    })
                                    .unwrap_or_default(),
                                _ => String::new(),
                            };
                            let time = self.date(hit.at);
                            self.say(format!(
                                "Chat {n}, {}{channel} at {time}: {}",
                                hit.chat_name, hit.snippet
                            ))
                        }
                    }
                    Some(Popup::SendOnce(_)) => {
                        self.once = true;
                        self.say("Enter secret, hidden. Enter sends, Esc cancels")
                    }
                    Some(Popup::Notice(note)) => self.say(note),
                    Some(_) => self.say("Review this action in termchat. Nothing sent"),
                    None => self.say(&m.status),
                }
                m.status.clear();
            }
            _ if !text.trim().is_empty() => {
                if self.active.is_none() {
                    return Err("open a chat first".into());
                }
                if m.composer_blocked() {
                    return Err("use /reply N text".into());
                }
                let draft = std::mem::replace(&mut m.input, Input::from(text));
                m.send();
                m.input = draft;
                m.stash_draft();
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
