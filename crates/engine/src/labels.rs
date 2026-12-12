use super::*;
use data::{GroupLabelsWrite, ModLogEvent};
use proto::GroupLabel;

impl GroupLabelsWrite {
    fn order(&self) -> (u64, Ed25519Key) {
        (self.seq, self.device)
    }
    fn body(&self, group: proto::GroupId) -> Body {
        Body::GroupLabels {
            group,
            seq: self.seq,
            device: self.device,
            labels: self.labels.clone(),
        }
    }
}

impl data::Group {
    pub fn labels_of(&self, who: &Ed25519Key) -> impl Iterator<Item = &str> {
        let current = self.members().iter().any(|m| m.ed25519 == *who);
        self.labels
            .iter()
            .flat_map(|w| &w.labels)
            .filter(move |l| current && l.members.contains(who))
            .map(|l| l.name.as_str())
    }

    pub(super) fn erase_labels(&mut self) {
        self.rollback_labels();
        self.labels = None;
        self.labels_heard = None;
        self.labels_sent.clear();
    }

    pub(crate) fn rollback_labels(&mut self) {
        self.outbox
            .retain(|b| !matches!(b, Body::GroupLabels { .. }));
        if let Some(undo) = self.labels_undo.take() {
            self.labels = undo
                .into_iter()
                .chain(self.labels_heard.clone())
                .max_by_key(GroupLabelsWrite::order);
        }
    }

    fn log_labels(&mut self, by: Ed25519Key, write: &GroupLabelsWrite) {
        let mut changes = std::collections::BTreeMap::new();
        for (added, labels) in [(false, self.labels_heard.as_ref()), (true, Some(write))] {
            for l in labels.into_iter().flat_map(|w| &w.labels) {
                for &member in &l.members {
                    let key = (l.name.to_lowercase(), member);
                    if changes.remove(&key).is_none() {
                        changes.insert(key, (added, l.name.clone()));
                    }
                }
            }
        }
        let seq = write.seq;
        let at = now();
        for ((_, member), (added, label)) in changes {
            self.modlog_push(
                at,
                if added {
                    ModLogEvent::GroupLabelMemberAdded {
                        by,
                        label,
                        member,
                        seq,
                    }
                } else {
                    ModLogEvent::GroupLabelMemberRemoved {
                        by,
                        label,
                        member,
                        seq,
                    }
                },
            );
        }
        self.labels_heard = Some(write.clone());
    }
}

impl Engine {
    pub fn can_edit_labels(&self, g: usize) -> bool {
        self.data
            .groups
            .get(g)
            .is_some_and(|group| !group.left && group.main_admin() == Some(self.identity_key()))
            && !self.removed()
    }

    pub fn set_member_labels(
        &mut self,
        g: usize,
        who: &Ed25519Key,
        input: &str,
    ) -> Result<(), String> {
        if !self.can_edit_labels(g) {
            return Err("only the main admin can change mention labels".into());
        }
        let group = &self.data.groups[g];
        if !group.members().iter().any(|m| m.ed25519 == *who) {
            return Err("no such member".into());
        }
        let seq = group
            .labels
            .as_ref()
            .map_or(0, |w| w.seq)
            .checked_add(1)
            .ok_or("mention label ordering exhausted")?
            .max(now());
        let mut labels = group
            .labels
            .as_ref()
            .map(|w| w.labels.clone())
            .unwrap_or_default();
        for l in &mut labels {
            l.members.retain(|k| k != who);
        }
        let invalid = "invalid or duplicate mention labels, or group limit exceeded";
        if !input.trim().is_empty() {
            for (i, name) in input.split(',').map(str::trim).enumerate() {
                if i >= proto::MAX_GROUP_LABELS || name.len() > proto::MAX_GROUP_LABEL_NAME_BYTES {
                    return Err(invalid.into());
                }
                let fold = name.to_lowercase();
                if let Some(l) = labels.iter_mut().find(|l| l.name.to_lowercase() == fold) {
                    if l.members.contains(who) {
                        return Err(invalid.into());
                    }
                    l.members.push(*who);
                } else {
                    labels.push(GroupLabel {
                        name: name.into(),
                        members: vec![*who],
                    });
                }
            }
        }
        labels.retain(|l| !l.members.is_empty());
        proto::check_group_labels(seq, &labels).map_err(|_| invalid)?;
        if group
            .members()
            .iter()
            .filter_map(|m| group.base_name_of(&m.ed25519))
            .any(|name| {
                labels
                    .iter()
                    .any(|l| l.name.to_lowercase() == clean(&name).trim().to_lowercase())
            })
        {
            return Err("mention label matches a member name".into());
        }
        let write = GroupLabelsWrite {
            seq,
            device: self.me(),
            labels,
            broadcast: true,
        };
        let group = &mut self.data.groups[g];
        group
            .labels_undo
            .get_or_insert_with(|| group.labels.clone());
        group
            .outbox
            .retain(|b| !matches!(b, Body::GroupLabels { .. }));
        group.outbox.push(write.body(group.id));
        group.labels = Some(write);
        self.persist();
        self.flush_group(g);
        Ok(())
    }

    pub(super) fn take_labels(&mut self, g: usize, from: Ed25519Key, body: Body, broadcast: bool) {
        let Body::GroupLabels {
            group,
            seq,
            device,
            labels,
        } = body
        else {
            return;
        };
        let state = &mut self.data.groups[g];
        let Some(by) = state.owner(&from) else { return };
        if state.left
            || state.id != group
            || state.main_admin() != Some(by)
            || (broadcast && device != from)
            || seq.saturating_sub(now()) > PIN_CLOCK_AHEAD
            || proto::check_group_labels(seq, &labels).is_err()
        {
            return;
        }
        let write = GroupLabelsWrite {
            seq,
            device,
            labels,
            broadcast,
        };
        if !broadcast && state.labels_heard.is_some() {
            return;
        }
        if broadcast
            && state
                .labels_heard
                .as_ref()
                .is_none_or(|h| h.order() < write.order())
        {
            state.log_labels(by, &write);
        }
        if let Some(old) = &mut state.labels {
            if broadcast && old.order() == write.order() && old.labels == write.labels {
                old.broadcast = true;
            }
            if old.order() >= write.order() || (!broadcast && old.broadcast) {
                return;
            }
        }
        state.labels = Some(write);
        state.labels_undo = None;
        state
            .outbox
            .retain(|b| !matches!(b, Body::GroupLabels { .. }));
    }

    pub(super) fn labels_copy_for(&self, g: usize, who: &Ed25519Key) -> Option<Body> {
        let group = &self.data.groups[g];
        let owner = group.owner(who)?;
        let w = group.labels.as_ref()?;
        if !self.can_edit_labels(g)
            || group.labels_sent.contains(who)
            || w.labels.is_empty()
            || self.index(&owner).is_some_and(|i| {
                matches!(
                    self.data.contacts[i].understands,
                    1..proto::GROUP_LABELS_LEVEL
                )
            })
        {
            return None;
        }
        Some(w.body(group.id))
    }

    pub(super) fn catch_up_labels(&mut self, i: usize) {
        let key = self.data.contacts[i].key;
        for g in 0..self.data.groups.len() {
            if !self.can_edit_labels(g) {
                continue;
            }
            for m in self.data.groups[g].devices() {
                let who = m.ed25519;
                if who != self.me()
                    && self.data.groups[g].owner(&who) == Some(key)
                    && let Some(body) = self.labels_copy_for(g, &who)
                {
                    if who == key {
                        if self.transmit(&key, body).is_err() {
                            continue;
                        }
                    } else {
                        self.transmit_device(&key, who, body);
                    }
                    self.data.groups[g].labels_sent.push(who);
                }
            }
        }
    }

    pub(super) fn requeue_unheard_labels(&mut self) {
        let (own, me) = (self.identity_key(), self.me());
        for group in &mut self.data.groups {
            if !group.left
                && group.main_admin() == Some(own)
                && let Some(w) = &group.labels
                && w.broadcast
                && w.device == me
                && group
                    .labels_heard
                    .as_ref()
                    .is_none_or(|h| h.order() < w.order())
                && !group
                    .outbox
                    .iter()
                    .any(|b| matches!(b, Body::GroupLabels { .. }))
            {
                group.outbox.push(w.body(group.id));
            }
        }
    }
}
