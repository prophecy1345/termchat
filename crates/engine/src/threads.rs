use std::collections::HashMap;

use crate::data::{Msg, Status};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ThreadSummary {
    pub count: usize,
    pub last_at: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThreadIndex {
    orphans: std::collections::HashSet<usize>,
    summaries: HashMap<usize, ThreadSummary>,
    roots: HashMap<usize, usize>,
    replies: HashMap<usize, Vec<usize>>,
}

impl ThreadIndex {
    pub fn summary(&self, row: usize) -> Option<ThreadSummary> {
        self.summaries.get(&row).copied()
    }

    pub fn root(&self, row: usize) -> Option<usize> {
        self.roots.get(&row).copied()
    }

    pub fn replies(&self, root: usize) -> &[usize] {
        self.replies.get(&root).map_or(&[], Vec::as_slice)
    }

    pub fn is_empty(&self) -> bool {
        self.summaries.is_empty() && self.orphans.is_empty()
    }

    /// An answer inside a thread: the main chat leaves it to the thread.
    pub fn in_thread(&self, row: usize) -> bool {
        self.orphans.contains(&row) || self.root(row).is_some_and(|root| root != row)
    }

    /// The thread `row` belongs to, root first; a message without answers
    /// starts one of its own when it can (`threadable`).
    pub fn rows(&self, row: usize, messages: &[Msg]) -> Vec<usize> {
        match self.root(row) {
            Some(root) => std::iter::once(root)
                .chain(self.replies(root).iter().copied())
                .collect(),
            None if messages.get(row).is_some_and(threadable) => vec![row],
            None => Vec::new(),
        }
    }
}

/// A group's threads (W2): flat, built from the answers its messages carry.
pub fn threads(messages: &[Msg]) -> ThreadIndex {
    let resolved = resolve_roots(messages);
    let mut replies: HashMap<usize, Vec<usize>> = HashMap::new();
    for (row, root) in resolved.iter().copied().enumerate() {
        if let Some(root) = root.filter(|&root| root != row && threadable(&messages[row])) {
            replies.entry(root).or_default().push(row);
        }
    }
    for rows in replies.values_mut() {
        rows.sort_by_key(|&row| (messages[row].at, row));
    }
    let mut index = ThreadIndex::default();
    for (root, rows) in replies {
        let Some(summary) = rows.last().map(|&last| ThreadSummary {
            count: rows.len(),
            last_at: messages[last].at,
        }) else {
            continue;
        };
        index.roots.insert(root, root);
        for &row in &rows {
            index.roots.insert(row, root);
        }
        index.summaries.insert(root, summary);
        index.replies.insert(root, rows);
    }
    for (row, m) in messages.iter().enumerate() {
        if m.thread_only && !index.in_thread(row) {
            index.orphans.insert(row);
        }
    }
    index
}

/// The new edge must bind uniquely. Follow already bound W2 edges only,
/// rejecting cycles and incomplete chains instead of inventing a root.
pub(super) fn valid_reply(messages: &[Msg], channel: [u8; 16], id: u64) -> bool {
    let Some(mut row) = crate::data::quote_row(messages, id) else {
        return false;
    };
    let first = &messages[row];
    if first.channel != channel
        || !threadable(first)
        || crate::data::bind_quote(messages, id).is_none()
    {
        return false;
    }
    if first.reply_to.is_none() {
        return !first.thread_only;
    }
    let lookup = lookup(messages);
    for _ in 0..messages.len() {
        let Some(up) = parent(&lookup, row, messages) else {
            return false;
        };
        row = up;
        if messages[row].reply_to.is_none() {
            return !messages[row].thread_only;
        }
    }
    false
}

/// Text with an id: it can be a thread's root or an answer in one.
pub fn threadable(m: &Msg) -> bool {
    m.id.is_some() && m.file.is_none() && m.status != Status::System
}

fn resolve_roots(messages: &[Msg]) -> Vec<Option<usize>> {
    let lookup = lookup(messages);
    const UNSEEN: u8 = 0;
    const WALKING: u8 = 1;
    const DONE: u8 = 2;
    let mut state = vec![UNSEEN; messages.len()];
    let mut roots = vec![None; messages.len()];
    for start in 0..messages.len() {
        if state[start] == DONE {
            continue;
        }
        let mut path = Vec::new();
        let mut at = start;
        let root = loop {
            if state[at] == DONE {
                break roots[at];
            }
            if state[at] == WALKING {
                break None;
            }
            state[at] = WALKING;
            path.push(at);
            match parent(&lookup, at, messages) {
                Some(up) if up != at => at = up,
                Some(_) => break None,
                None => break Some(at),
            }
        };
        for row in path {
            state[row] = DONE;
            roots[row] = root;
        }
    }
    roots
}

/// Rows by message id; which of them an answer means is bound on arrival
/// (ADR-062).
fn lookup(messages: &[Msg]) -> HashMap<u64, Vec<usize>> {
    let mut out: HashMap<u64, Vec<usize>> = HashMap::new();
    for (row, m) in messages.iter().enumerate() {
        if let Some(id) = m.id.filter(|_| threadable(m)) {
            out.entry(id).or_default().push(row);
        }
    }
    out
}

fn parent(lookup: &HashMap<u64, Vec<usize>>, row: usize, messages: &[Msg]) -> Option<usize> {
    let reference = messages[row].reply_to?;
    lookup.get(&reference.id)?.iter().copied().find(|&up| {
        messages[up].channel == messages[row].channel
            && messages[row].quotes_in_group(&messages[up])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::Msg;
    use termchat_proto::Ref;

    const THEM: [u8; 32] = [5; 32];

    fn msg(id: u64, mine: bool, at: u64) -> Msg {
        let mut m = Msg::default();
        m.mine = mine;
        m.author = (!mine).then_some(THEM);
        m.text = format!("m{id}");
        m.at = at;
        m.status = Status::Received;
        m.id = Some(id);
        m
    }

    fn reply(id: u64, mine: bool, at: u64, to: u64, theirs: bool) -> Msg {
        let mut m = msg(id, mine, at);
        m.reply_to = Some(Ref { id: to, theirs });
        m.reply_author = Some(match theirs {
            true => crate::data::QuoteAuthor::Member(THEM),
            false => crate::data::QuoteAuthor::Mine,
        });
        m
    }

    fn rows(index: &ThreadIndex, root: usize) -> &[usize] {
        index.replies(root)
    }

    #[test]
    fn a_reply_to_a_reply_belongs_to_the_root() {
        let mut msgs = vec![msg(1, false, 1), reply(2, true, 2, 1, true)];
        msgs.push(reply(3, false, 3, 2, false));
        msgs.push(reply(4, true, 4, 3, true));
        let index = threads(&msgs);
        assert_eq!(rows(&index, 0), [1, 2, 3]);
        assert_eq!(index.summary(0).unwrap().count, 3);
        assert_eq!(index.summary(0).unwrap().last_at, 4);
        assert_eq!(index.root(3), Some(0));
        assert!(!index.in_thread(0) && index.in_thread(3));
        assert_eq!(index.rows(2, &msgs), [0, 1, 2, 3]);
        let lone = [msg(9, false, 9)];
        assert_eq!(threads(&lone).rows(0, &lone), [0]);
    }

    #[test]
    fn cycles_self_links_and_long_chains_end_without_a_thread() {
        let mut msgs = vec![
            reply(1, false, 1, 2, true),
            reply(2, false, 2, 1, true),
            reply(3, true, 3, 3, false),
        ];
        for id in 10..210u64 {
            let up = id - 1;
            let mut m = reply(id, false, id, up, true);
            if id == 10 {
                m.reply_to = None;
            }
            msgs.push(m);
        }
        let index = threads(&msgs);
        assert!(index.root(0).is_none() && index.root(1).is_none() && index.root(2).is_none());
        assert_eq!(index.summary(3).unwrap().count, 199);
        assert!(!valid_reply(&msgs, [0; 16], 1));
        assert!(!valid_reply(&msgs, [0; 16], 3));
        assert!(valid_reply(&msgs, [0; 16], 209));
    }

    #[test]
    fn an_unknown_reference_only_becomes_a_fragment_when_answered() {
        let msgs = vec![reply(2, false, 2, 99, true)];
        let index = threads(&msgs);
        assert!(index.is_empty());
        let mut msgs = msgs;
        msgs.push(reply(3, true, 3, 2, true));
        let index = threads(&msgs);
        assert_eq!(rows(&index, 0), [1]);
        assert_eq!(index.root(1), Some(0));
    }

    #[test]
    fn a_deleted_root_keeps_its_thread_but_a_gone_root_does_not() {
        let mut msgs = vec![msg(1, false, 1), reply(2, true, 2, 1, true)];
        msgs[0].wipe();
        let index = threads(&msgs);
        assert_eq!(rows(&index, 0), [1]);
        msgs.remove(0);
        let index = threads(&msgs);
        assert!(index.is_empty());
    }

    /// ADR-062: an answer that came while two messages shared the id binds
    /// to neither, and stays unbound when one of them is gone.
    #[test]
    fn a_repeated_id_is_ambiguous() {
        let mut group = vec![
            msg(7, false, 1),
            msg(7, true, 2),
            reply(8, true, 3, 7, true),
        ];
        assert!(!valid_reply(&group, [0; 16], 7));
        group[2].reply_author = None;
        crate::data::bind_quotes(&mut group);
        assert!(threads(&group).is_empty());
        group.remove(1);
        assert!(threads(&group).is_empty());
    }

    /// ADR-062, the case from the review: a member copies the root's id;
    /// once the root expires, its answers do not move to the copy.
    #[test]
    fn a_copied_id_does_not_take_over_a_thread() {
        let mut group = vec![msg(7, true, 1), reply(8, false, 2, 7, false)];
        group[1].reply_author = None;
        crate::data::bind_quotes(&mut group);
        assert_eq!(rows(&threads(&group), 0), [1]);
        group.push(msg(7, false, 3));
        assert_eq!(rows(&threads(&group), 0), [1]);
        group.remove(0);
        assert!(threads(&group).is_empty());
        assert!(!group[0].quotes_in_group(&group[1]));
    }

    #[test]
    fn files_polls_and_system_lines_follow_their_reply_shape() {
        let mut file = msg(1, false, 1);
        file.file = Some(crate::data::FileMsg::default());
        let mut system = msg(2, false, 2);
        system.status = Status::System;
        let mut poll = msg(3, false, 3);
        poll.poll = Some(crate::data::Poll::new(
            vec!["yes".into(), "no".into()],
            false,
            None,
        ));
        let msgs = vec![
            file,
            system,
            poll,
            reply(4, true, 4, 1, true),
            reply(5, true, 5, 2, true),
            reply(6, true, 6, 3, true),
        ];
        let index = threads(&msgs);
        assert!(index.summary(0).is_none());
        assert!(index.summary(1).is_none());
        assert_eq!(rows(&index, 2), [5]);
    }

    #[test]
    fn an_old_message_without_reply_fields_opens() {
        let old: Msg = serde_json::from_str(
            r#"{"mine":false,"text":"x","at":1,"expires_at":null,"status":"Received"}"#,
        )
        .unwrap();
        let index = threads(&[old]);
        assert!(index.is_empty());
    }
}
