use std::collections::HashMap;

use crate::data::{Msg, Status};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatScope {
    Direct,
    Group,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ThreadSummary {
    pub count: usize,
    pub last_at: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThreadIndex {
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
        self.summaries.is_empty()
    }
}

pub fn threads(messages: &[Msg], scope: ChatScope) -> ThreadIndex {
    let resolved = resolve_roots(messages, scope);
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
    index
}

fn threadable(m: &Msg) -> bool {
    m.id.is_some() && m.file.is_none() && m.status != Status::System
}

fn resolve_roots(messages: &[Msg], scope: ChatScope) -> Vec<Option<usize>> {
    let lookup = lookup(messages, scope);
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
            match parent(&lookup, at, messages, scope) {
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

fn lookup(messages: &[Msg], scope: ChatScope) -> HashMap<(u64, bool), Option<usize>> {
    let mut out = HashMap::new();
    for (row, m) in messages.iter().enumerate() {
        let Some(id) = m.id.filter(|_| threadable(m)) else {
            continue;
        };
        let key = match scope {
            ChatScope::Direct => (id, !m.mine),
            ChatScope::Group => (id, false),
        };
        out.entry(key)
            .and_modify(|hit: &mut Option<usize>| *hit = None)
            .or_insert(Some(row));
    }
    out
}

fn parent(
    lookup: &HashMap<(u64, bool), Option<usize>>,
    row: usize,
    messages: &[Msg],
    scope: ChatScope,
) -> Option<usize> {
    let reference = messages[row].reply_to?;
    let key = match scope {
        ChatScope::Direct => (reference.id, reference.theirs),
        ChatScope::Group => (reference.id, false),
    };
    lookup.get(&key).copied().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::Msg;
    use termchat_proto::Ref;

    fn msg(id: u64, mine: bool, at: u64) -> Msg {
        let mut m = Msg::default();
        m.mine = mine;
        m.text = format!("m{id}");
        m.at = at;
        m.status = Status::Received;
        m.id = Some(id);
        m
    }

    fn reply(id: u64, mine: bool, at: u64, to: u64, theirs: bool) -> Msg {
        let mut m = msg(id, mine, at);
        m.reply_to = Some(Ref { id: to, theirs });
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
        let index = threads(&msgs, ChatScope::Direct);
        assert_eq!(rows(&index, 0), [1, 2, 3]);
        assert_eq!(index.summary(0).unwrap().count, 3);
        assert_eq!(index.summary(0).unwrap().last_at, 4);
        assert_eq!(index.root(3), Some(0));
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
        let index = threads(&msgs, ChatScope::Direct);
        assert!(index.root(0).is_none() && index.root(1).is_none() && index.root(2).is_none());
        assert_eq!(index.summary(3).unwrap().count, 199);
    }

    #[test]
    fn an_unknown_reference_only_becomes_a_fragment_when_answered() {
        let msgs = vec![reply(2, false, 2, 99, true)];
        let index = threads(&msgs, ChatScope::Direct);
        assert!(index.is_empty());
        let mut msgs = msgs;
        msgs.push(reply(3, true, 3, 2, true));
        let index = threads(&msgs, ChatScope::Direct);
        assert_eq!(rows(&index, 0), [1]);
        assert_eq!(index.root(1), Some(0));
    }

    #[test]
    fn a_deleted_root_keeps_its_thread_but_a_gone_root_does_not() {
        let mut msgs = vec![msg(1, false, 1), reply(2, true, 2, 1, true)];
        msgs[0].wipe();
        let index = threads(&msgs, ChatScope::Direct);
        assert_eq!(rows(&index, 0), [1]);
        msgs.remove(0);
        let index = threads(&msgs, ChatScope::Direct);
        assert!(index.is_empty());
    }

    #[test]
    fn direct_refs_need_the_right_side_group_refs_need_one_unique_id() {
        let direct = vec![
            msg(7, false, 1),
            msg(7, true, 2),
            reply(8, true, 3, 7, true),
        ];
        let index = threads(&direct, ChatScope::Direct);
        assert_eq!(rows(&index, 0), [2]);
        assert!(index.summary(1).is_none());

        let group = vec![
            msg(7, false, 1),
            msg(7, true, 2),
            reply(8, true, 3, 7, true),
        ];
        let index = threads(&group, ChatScope::Group);
        assert!(index.is_empty(), "a repeated group id is ambiguous");
        let mut group = group;
        group.remove(1);
        let index = threads(&group, ChatScope::Group);
        assert_eq!(rows(&index, 0), [1]);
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
        let index = threads(&msgs, ChatScope::Group);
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
        let index = threads(&[old], ChatScope::Direct);
        assert!(index.is_empty());
    }
}
