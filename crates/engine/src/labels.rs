use super::*;
use data::ModLogEvent;
use proto::GroupLabel;

impl data::Group {
    pub fn labels_of(&self, who: &Ed25519Key) -> impl Iterator<Item = &str> {
        let current = self.members().iter().any(|m| m.ed25519 == *who);
        self.labels
            .iter()
            .flat_map(|w| &w.labels)
            .filter(move |l| current && l.members.contains(who))
            .map(|l| l.name.as_str())
    }

    pub(super) fn log_labels(&mut self, by: Ed25519Key, write: &Labels) {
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
    }
}

impl Engine {
    pub fn can_edit_labels(&self, g: usize) -> bool {
        self.can_edit_register(g)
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
        let seq = Labels::next_seq(group).ok_or("mention label ordering exhausted")?;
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
        let write = Labels {
            seq,
            device: self.me(),
            labels,
            broadcast: true,
        };
        let was = self.data.groups[g].clone();
        write.queue(&mut self.data.groups[g]);
        self.save_group_or_restore(g, was)?;
        self.flush_group(g);
        Ok(())
    }
}
