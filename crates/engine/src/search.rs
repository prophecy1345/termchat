//! ADR-071: search the visible history already held in memory.

use termchat_core::proto::{Ed25519Key, GroupId};

use crate::data::{Msg, MsgKey, Status};

use super::{Engine, clean, now};

/// A conversation a hit belongs to. Keys are stable while result rows move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitChat {
    Contact(Ed25519Key),
    Group(GroupId),
}

/// One display-ready hit. `row` is only where the message was when searched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub chat: HitChat,
    pub chat_name: String,
    pub key: MsgKey,
    pub row: usize,
    pub at: u64,
    pub snippet: String,
    pub author: Option<String>,
    /// ADR-074: the group channel this row belongs to; zero outside groups
    /// and for `#general`.
    pub channel: [u8; 16],
}

/// One original character and its bytes in the lowercased string.
struct LowerChar {
    lower_start: usize,
    lower_end: usize,
    char_index: usize,
}

/// Lowercase each character independently, remembering where it landed.
fn lowercase_each(text: &str) -> (String, Vec<LowerChar>) {
    let mut lower = String::new();
    let mut chars = Vec::new();
    for (char_index, c) in text.chars().enumerate() {
        let lower_start = lower.len();
        lower.extend(c.to_lowercase());
        chars.push(LowerChar {
            lower_start,
            lower_end: lower.len(),
            char_index,
        });
    }
    (lower, chars)
}

/// `text.to_lowercase()` plus a map back to original character positions.
/// Lowercase expansions change byte lengths (`İ` does), so byte positions in
/// the lowercase string must never index the source string.
fn lowercase_mapped(text: &str) -> (String, Vec<LowerChar>) {
    let lower = text.to_lowercase();
    let mut chars = Vec::new();
    let mut at = 0;
    let mut aligned = true;
    for (char_index, c) in text.chars().enumerate() {
        let ordinary: String = c.to_lowercase().collect();
        // Final sigma is the one context-dependent lowercase form. Pick the
        // form the standard conversion actually wrote at this position.
        let piece = if lower[at..].starts_with(&ordinary) {
            ordinary
        } else if c == 'Σ' && lower[at..].starts_with('ς') {
            "ς".to_string()
        } else {
            aligned = false;
            break;
        };
        let lower_start = at;
        at += piece.len();
        chars.push(LowerChar {
            lower_start,
            lower_end: at,
            char_index,
        });
    }
    if aligned && at == lower.len() {
        (lower, chars)
    } else {
        lowercase_each(text)
    }
}

/// The first match in `text` of already-lowercase `needle`, as original
/// character positions: start inclusive, end exclusive.
fn first_match(text: &str, needle: &str) -> Option<(usize, usize)> {
    let (lower, chars) = lowercase_mapped(text);
    let at = lower.find(needle)?;
    let end = at + needle.len();
    let start = chars
        .iter()
        .find(|c| at >= c.lower_start && at < c.lower_end)?
        .char_index;
    let end_char = chars
        .iter()
        .find(|c| end > c.lower_start && end <= c.lower_end)?
        .char_index
        + 1;
    Some((start, end_char))
}

const SNIPPET_CHARS: usize = 80;

/// One line around the first match, at most 80 Unicode scalar values.
/// The match stays whole when it fits; otherwise its start is shown.
fn snippet_match(text: &str, needle: &str) -> Option<String> {
    let (match_start, match_end) = first_match(text, needle)?;
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let match_len = match_end - match_start;
    let boundary_markers = usize::from(match_start > 0) + usize::from(match_end < len);
    let mut lo = match_start;
    let mut hi = match_end;
    if match_len > SNIPPET_CHARS - boundary_markers {
        // Even the match does not fit. No context: show its start, cut only
        // at character boundaries.
        // Cutting the match always leaves more of it to the right.
        let capacity = SNIPPET_CHARS - usize::from(match_start > 0) - 1;
        hi = match_start + capacity.min(match_len);
    } else {
        // Grow around the match, alternating sides so the hit stays in view.
        // Reaching a boundary removes its marker and frees one more character.
        loop {
            let markers = usize::from(lo > 0) + usize::from(hi < len);
            let capacity = SNIPPET_CHARS - markers;
            if hi - lo >= capacity || (lo == 0 && hi == len) {
                break;
            }
            let left_chars = match_start - lo;
            let right_chars = hi - match_end;
            let left = lo > 0 && (left_chars <= right_chars || hi == len);
            if left {
                lo -= 1;
            } else if hi < len {
                hi += 1;
            } else if lo > 0 {
                lo -= 1;
            } else {
                break;
            }
        }
    }
    let mut out = String::new();
    if lo > 0 {
        out.push('…');
    }
    out.extend(chars[lo..hi].iter());
    if hi < len {
        out.push('…');
    }
    Some(clean(&out))
}

/// Text searched for a document or an ordinary message. Document bytes and
/// generated size/progress labels are never searched (ADR-071).
fn searchable_text(m: &Msg) -> &str {
    m.file.as_ref().map_or(m.text.as_str(), |f| f.name.as_str())
}

/// A row visible enough to search at `at`: not deleted, not system, not expired.
fn visible(m: &Msg, at: u64) -> bool {
    !m.deleted && m.status != Status::System && m.expires_at.is_none_or(|end| at < end)
}

fn matches(m: &Msg, needle: &str, at: u64) -> bool {
    if !visible(m, at) {
        return false;
    }
    searchable_text(m).to_lowercase().contains(needle)
}

/// Rows matching `query`, oldest first. This is the one matcher the clients'
/// per-chat searches use too.
pub fn search_rows(messages: &[Msg], query: &str) -> Vec<usize> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let at = now();
    messages
        .iter()
        .enumerate()
        .filter(|(_, m)| matches(m, &needle, at))
        .map(|(row, _)| row)
        .collect()
}

/// ADR-074: rows of one channel matching `query`, oldest first. The channel
/// filter runs before the caller's result limit, never after it.
pub fn search_channel_rows(messages: &[Msg], channel: [u8; 16], query: &str) -> Vec<usize> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let at = now();
    messages
        .iter()
        .enumerate()
        .filter(|(_, m)| m.channel == channel && matches(m, &needle, at))
        .map(|(row, _)| row)
        .collect()
}

/// The row of a hit now: first its positional hint, then a fresh key lookup.
/// A deleted or expired target is gone; nothing else is substituted.
pub fn hit_row(messages: &[Msg], key: &MsgKey, hint: usize) -> Option<usize> {
    let at = now();
    let live = |row: usize| {
        messages
            .get(row)
            .is_some_and(|m| visible(m, at) && MsgKey::of(m) == *key)
    };
    if live(hint) {
        return Some(hint);
    }
    key.row(messages).filter(|row| live(*row))
}

impl Engine {
    /// Newest-first hits in the unlocked in-memory history. No IO, network
    /// access, logging, persistence or mutation (ADR-071).
    pub fn search_all(&self, query: &str, limit: usize) -> Vec<Hit> {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() || limit == 0 {
            return Vec::new();
        }
        let at = now();
        // Audit 2026-12-13, finding 7: cheap matches first, newest first;
        // snippets and names only for the rows that are returned.
        // (time, in a group, chat or group index, row)
        let mut found: Vec<(u64, bool, usize, usize)> = Vec::new();
        for (i, c) in self
            .data
            .contacts
            .iter()
            .take(self.data.people())
            .enumerate()
        {
            if c.own || c.blocked {
                continue;
            }
            for (row, m) in c.messages.iter().enumerate().rev() {
                if matches(m, &needle, at) {
                    found.push((m.at, false, i, row));
                }
            }
        }
        for (g, group) in self.data.groups.iter().enumerate() {
            for (row, m) in group.messages.iter().enumerate().rev() {
                if matches(m, &needle, at) {
                    found.push((m.at, true, g, row));
                }
            }
        }
        // Stable sort: equal times keep the deterministic collection order
        // (contacts then groups, then newer rows in each history).
        found.sort_by_key(|f| std::cmp::Reverse(f.0));
        let mut hits = Vec::new();
        for (_, in_group, i, row) in found {
            if hits.len() == limit {
                break;
            }
            let hit = match in_group {
                false => {
                    let c = &self.data.contacts[i];
                    let m = &c.messages[row];
                    let Some(snippet) = snippet_match(searchable_text(m), &needle) else {
                        continue;
                    };
                    Hit {
                        chat: HitChat::Contact(c.key),
                        chat_name: self.name(c),
                        key: MsgKey::of(m),
                        row,
                        at: m.at,
                        snippet,
                        author: None,
                        channel: termchat_core::proto::GENERAL_CHANNEL,
                    }
                }
                true => {
                    let g = &self.data.groups[i];
                    let m = &g.messages[row];
                    let Some(snippet) = snippet_match(searchable_text(m), &needle) else {
                        continue;
                    };
                    let author = match m.mine {
                        true => Some("you".into()),
                        false => Some(
                            m.author
                                .and_then(|key| g.display_name_of(&key))
                                .unwrap_or_else(|| "someone".into()),
                        ),
                    };
                    Hit {
                        chat: HitChat::Group(g.id),
                        chat_name: clean(g.name()),
                        key: MsgKey::of(m),
                        row,
                        at: m.at,
                        snippet,
                        author,
                        channel: m.channel,
                    }
                }
            };
            hits.push(hit);
        }
        hits
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{Contact, FileMsg, Group};
    use crate::{Setup, engine::now};
    use termchat_core::proto::{Roster, RosterMember};

    fn snippet(text: &str, query: &str) -> String {
        snippet_match(text, &query.trim().to_lowercase()).unwrap()
    }

    fn msg(text: &str, at: u64) -> Msg {
        let mut m = Msg::default();
        m.mine = false;
        m.text = text.into();
        m.at = at;
        m.expires_at = None;
        m.status = Status::Received;
        m.id = Some(at + 1000);
        m
    }

    fn offline(name: &str) -> (Box<Engine>, std::path::PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("termchat-search-{name}-{}", std::process::id()));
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

    fn contact(key: u8, name: &str) -> Contact {
        Contact {
            key: [key; 32],
            petname: Some(name.into()),
            verified: true,
            ..Default::default()
        }
    }

    fn group(name: &str, me: Ed25519Key) -> Group {
        let member = |key: Ed25519Key, nickname: &str| RosterMember {
            ed25519: key,
            curve25519: key,
            nickname: nickname.into(),
            reader: [1; 16],
        };
        Group {
            id: [7; 16],
            roster: Some(Roster {
                group: [7; 16],
                no: 1,
                admin: me,
                name: name.into(),
                members: vec![member(me, "me"), member([2; 32], "Alice")],
                expires_in: None,
                signature: [0; 64],
            }),
            ..Default::default()
        }
    }

    #[test]
    fn snippets_stay_inside_80_scalars_and_around_the_match() {
        let text = format!("{} needle {}", "a".repeat(100), "b".repeat(100));
        let got = snippet(&text, "needle");
        assert!(got.chars().count() <= 80);
        assert!(got.contains("needle"));
        assert!(got.starts_with('…'));
        assert!(got.ends_with('…'));
        assert_eq!(snippet("short needle", "NEEDLE"), "short needle");
    }

    #[test]
    fn a_long_match_is_cut_at_character_boundaries() {
        let text = "😀".repeat(120);
        let got = snippet(&text, &text);
        assert_eq!(got.chars().count(), 80);
        assert!(got.ends_with('…'));
        assert!(got.chars().filter(|c| *c == '😀').count() > 70);
    }

    #[test]
    fn snippets_are_cleaned_to_one_line() {
        let got = snippet("one\n\u{202e} needle\tX", "needle");
        assert!(!got.contains(['\n', '\t', '\u{202e}']));
        assert!(got.contains("needle X"));
    }

    #[test]
    fn unicode_case_and_byte_length_changes_do_not_corrupt_positions() {
        assert_eq!(snippet("Привет МИР", "мир"), "Привет МИР");
        assert_eq!(snippet("😀😀 needle", "NEEDLE"), "😀😀 needle");
        assert_eq!(snippet("ẞang needle", "ßang"), "ẞang needle");
        assert_eq!(snippet("İİ needle", "needle"), "İİ needle");
        assert_eq!(
            snippet("İstanbul needle", "i\u{307}stanbul"),
            "İstanbul needle"
        );
        assert_eq!(snippet("ΟΣ needle", "ος"), "ΟΣ needle");
    }

    #[test]
    fn diacritics_and_normalization_forms_are_significant() {
        assert!(first_match("café", "e").is_none());
        assert!(first_match("cafe\u{301}", "é").is_none());
    }

    #[test]
    fn rows_use_only_live_text_and_document_names() {
        let at = now();
        let mut document = FileMsg::default();
        document.name = "needle.pdf".into();
        document.size = 2048;
        let mut file = msg("needle.pdf", at);
        file.file = Some(document);
        let mut rows = vec![file.clone(), msg("plain needle", at + 1)];
        assert_eq!(search_rows(&rows, "NEEDLE"), vec![0, 1]);
        assert!(search_rows(&rows, "2 KB").is_empty());
        file.deleted = true;
        rows[0] = file;
        let mut system = msg("system needle", at + 2);
        system.status = Status::System;
        rows.push(system);
        let mut expired = msg("expired needle", at + 3);
        expired.expires_at = Some(at);
        rows.push(expired);
        let mut future = msg("future needle", at + 4);
        future.expires_at = Some(at + 60);
        rows.push(future);
        assert_eq!(search_rows(&rows, "needle"), vec![1, 4]);
        assert!(search_rows(&rows, "  ").is_empty());
        let key = MsgKey::of(&rows[1]);
        assert_eq!(hit_row(&rows, &key, 0), Some(1));
        rows[1].deleted = true;
        assert_eq!(hit_row(&rows, &key, 1), None);
    }

    #[tokio::test]
    async fn search_all_orders_chats_and_carries_display_data() {
        let (mut e, dir) = offline("order");
        let me = e.me();
        let notes = e.notes().unwrap();
        e.data.contacts[notes].messages.push(msg("note needle", 20));
        let c = e.data.push_person(contact(3, "Bob"));
        e.data.contacts[c].messages.push(msg("chat needle", 10));
        e.data.groups.push(group("team", me));
        let mut group_msg = msg("group needle", 30);
        group_msg.author = Some([2; 32]);
        e.data.groups[0].messages.push(group_msg);
        let hits = e.search_all(" needle ", 50);
        assert_eq!(hits.len(), 3);
        assert_eq!(hits[0].chat, HitChat::Group([7; 16]));
        assert_eq!(hits[0].chat_name, "team");
        assert_eq!(hits[0].author.as_deref(), Some("Alice"));
        assert_eq!(hits[1].chat_name, "Notes");
        assert_eq!(hits[2].chat_name, "Bob");
        assert_eq!(hits[2].row, 0);
        assert_eq!(hits[2].key, MsgKey::of(&e.data.contacts[c].messages[0]));
        assert_eq!(e.search_all("needle", 2).len(), 2);
        e.data.contacts[c].messages.push(msg("tie needle", 30));
        let mut group_tie = msg("group tie needle", 30);
        group_tie.author = Some([2; 32]);
        e.data.groups[0].messages.push(group_tie);
        let ties: Vec<_> = e
            .search_all("tie needle", 50)
            .iter()
            .map(|hit| (hit.chat, hit.row))
            .collect();
        assert_eq!(
            ties,
            vec![(HitChat::Contact([3; 32]), 1), (HitChat::Group([7; 16]), 1)],
            "equal times keep a deterministic contact-then-group, newer-row order"
        );
        assert!(e.search_all(" ", 50).is_empty());
        assert!(e.search_all("needle", 0).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn search_all_respects_the_visible_history_boundary() {
        let (mut e, dir) = offline("boundary");
        let c = e.data.push_person(contact(4, "Ann"));
        e.data.contacts[c]
            .messages
            .push(msg("visible needle", now()));
        e.data.contacts[c].hidden.push(msg("hidden needle", now()));
        let blocked = e.data.push_person(contact(5, "Blocked"));
        e.data.contacts[blocked].blocked = true;
        e.data.contacts[blocked]
            .messages
            .push(msg("blocked needle", now()));
        e.data.contacts.push(Contact {
            key: [9; 32],
            own: true,
            messages: vec![msg("own needle", now())],
            ..Default::default()
        });
        let notes = e.notes().unwrap();
        e.data.contacts[notes]
            .messages
            .push(msg("unfiltered note needle", now()));
        let ai = e.data.push_person(contact(6, "AI"));
        e.data.contacts[ai].ai = true;
        e.data.contacts[ai].messages.push(msg("ai needle", now()));
        let hits = e.search_all("needle", 50);
        let snippets: Vec<_> = hits.iter().map(|h| h.snippet.as_str()).collect();
        assert!(snippets.contains(&"visible needle"));
        assert!(snippets.contains(&"unfiltered note needle"));
        assert!(snippets.contains(&"ai needle"));
        assert!(!snippets.iter().any(|s| s.contains("hidden")));
        assert!(!snippets.iter().any(|s| s.contains("blocked")));
        assert!(!snippets.iter().any(|s| s.contains("own")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn document_bytes_are_not_searched_but_names_are() {
        let (mut e, dir) = offline("files");
        let c = e.data.push_person(contact(8, "Files"));
        let mut document = FileMsg::default();
        document.name = "report.pdf".into();
        document.data = Some(b"needle-in-bytes".to_vec());
        let mut row = msg("report.pdf", now());
        row.file = Some(document);
        e.data.contacts[c].messages.push(row);
        assert!(e.search_all("needle-in-bytes", 50).is_empty());
        let hits = e.search_all("REPORT", 50);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].snippet, "report.pdf");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn channel_search_filters_before_the_limit_and_stale_hits_open_nothing() {
        let (mut e, dir) = offline("channels");
        let me = e.me();
        e.data.groups.push(group("team", me));
        let dev = [1; 16];
        let mut dev_hit = msg("dev needle", 10);
        dev_hit.channel = dev;
        dev_hit.author = Some([2; 32]);
        let mut general_hit = msg("general needle", 20);
        general_hit.author = Some([2; 32]);
        e.data.groups[0].messages.push(dev_hit);
        e.data.groups[0].messages.push(general_hit);
        assert_eq!(
            search_channel_rows(&e.data.groups[0].messages, dev, "needle"),
            vec![0]
        );
        assert_eq!(
            search_channel_rows(
                &e.data.groups[0].messages,
                termchat_core::proto::GENERAL_CHANNEL,
                "needle"
            ),
            vec![1]
        );

        let hit = e.search_all("dev needle", 1).remove(0);
        assert_eq!(hit.channel, dev);
        assert_eq!(
            hit_row(&e.data.groups[0].messages, &hit.key, hit.row),
            Some(0)
        );
        e.data.groups[0].messages[0].expires_at = Some(now());
        assert_eq!(hit_row(&e.data.groups[0].messages, &hit.key, hit.row), None);
        assert!(e.search_all("dev needle", 10).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
