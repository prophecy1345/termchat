use super::*;
use data::{GroupChannelsWrite, ModLogEvent};

impl GroupChannelsWrite {
    fn order(&self) -> (u64, Ed25519Key) {
        (self.seq, self.device)
    }

    fn body(&self, group: proto::GroupId) -> Body {
        Body::GroupChannels {
            group,
            seq: self.seq,
            device: self.device,
            channels: self.channels.clone(),
        }
    }
}

impl data::Group {
    pub(super) fn erase_channels(&mut self) {
        self.rollback_channels();
        self.channels = None;
        self.channels_heard = None;
        self.channels_sent.clear();
    }

    pub(crate) fn rollback_channels(&mut self) {
        self.outbox
            .retain(|b| !matches!(b, Body::GroupChannels { .. }));
        if let Some(undo) = self.channels_undo.take() {
            self.channels = undo
                .into_iter()
                .chain(self.channels_heard.clone())
                .max_by_key(GroupChannelsWrite::order);
        }
    }

    fn log_channels(&mut self, by: Ed25519Key, write: &GroupChannelsWrite) {
        let old = self
            .channels_heard
            .as_ref()
            .map(|w| w.channels.clone())
            .unwrap_or_default();
        let old = old.as_slice();
        let new = write.channels.as_slice();
        let old_by_id: std::collections::BTreeMap<_, _> =
            old.iter().map(|c| (c.id, c.name.as_str())).collect();
        let new_by_id: std::collections::BTreeMap<_, _> =
            new.iter().map(|c| (c.id, c.name.as_str())).collect();
        let at = now();
        for (id, name) in old_by_id
            .iter()
            .filter(|(id, _)| !new_by_id.contains_key(*id))
        {
            self.modlog_push(
                at,
                ModLogEvent::ChannelRemoved {
                    by,
                    seq: write.seq,
                    device: write.device,
                    channel: *id,
                    name: (*name).to_string(),
                },
            );
        }
        for (id, name) in new_by_id
            .iter()
            .filter(|(id, _)| !old_by_id.contains_key(*id))
        {
            self.modlog_push(
                at,
                ModLogEvent::ChannelCreated {
                    by,
                    seq: write.seq,
                    device: write.device,
                    channel: *id,
                    name: (*name).to_string(),
                },
            );
        }
        for (id, name) in &new_by_id {
            let Some(before) = old_by_id.get(id) else {
                continue;
            };
            if before == name {
                continue;
            }
            self.modlog_push(
                at,
                ModLogEvent::ChannelRenamed {
                    by,
                    seq: write.seq,
                    device: write.device,
                    channel: *id,
                    old: (*before).to_string(),
                    new: (*name).to_string(),
                },
            );
        }
        let common_old: Vec<_> = old
            .iter()
            .filter_map(|c| new_by_id.contains_key(&c.id).then_some(c.id))
            .collect();
        let common_new: Vec<_> = new
            .iter()
            .filter_map(|c| old_by_id.contains_key(&c.id).then_some(c.id))
            .collect();
        if common_old != common_new {
            self.modlog_push(
                at,
                ModLogEvent::ChannelsReordered {
                    by,
                    seq: write.seq,
                    device: write.device,
                    channels: common_new,
                },
            );
        }
        self.channels_heard = Some(write.clone());
    }
}

impl Engine {
    pub fn can_edit_channels(&self, g: usize) -> bool {
        self.data
            .groups
            .get(g)
            .is_some_and(|group| !group.left && group.main_admin() == Some(self.identity_key()))
            && !self.removed()
    }

    /// ADR-074: replaces the whole channel list of group `g`. The vector is
    /// the wire form: `#general` is implicit and never included.
    pub fn set_group_channels(
        &mut self,
        g: usize,
        channels: Vec<proto::Channel>,
    ) -> Result<(), String> {
        if !self.can_edit_channels(g) {
            return Err("only the main admin can change channels".into());
        }
        let group = &self.data.groups[g];
        let seq = group
            .channels
            .as_ref()
            .map_or(0, |w| w.seq)
            .checked_add(1)
            .ok_or("channel ordering exhausted")?
            .max(now());
        proto::check_group_channels(seq, &channels)
            .map_err(|_| "invalid or duplicate channel names, or group limit exceeded")?;
        let write = GroupChannelsWrite {
            seq,
            device: self.me(),
            channels,
            broadcast: true,
        };
        let group = &mut self.data.groups[g];
        group
            .channels_undo
            .get_or_insert_with(|| group.channels.clone());
        group
            .outbox
            .retain(|b| !matches!(b, Body::GroupChannels { .. }));
        group.outbox.push(write.body(group.id));
        group.channels = Some(write);
        self.persist();
        self.flush_group(g);
        Ok(())
    }

    pub(super) fn take_channels(
        &mut self,
        g: usize,
        from: Ed25519Key,
        body: Body,
        broadcast: bool,
    ) {
        let Body::GroupChannels {
            group,
            seq,
            device,
            channels,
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
            || proto::check_group_channels(seq, &channels).is_err()
        {
            return;
        }
        let write = GroupChannelsWrite {
            seq,
            device,
            channels,
            broadcast,
        };
        if !broadcast && state.channels_heard.is_some() {
            return;
        }
        if broadcast
            && state
                .channels_heard
                .as_ref()
                .is_none_or(|h| h.order() < write.order())
        {
            state.log_channels(by, &write);
        }
        if let Some(old) = &mut state.channels {
            if broadcast && old.order() == write.order() && old.channels == write.channels {
                old.broadcast = true;
            }
            if old.order() >= write.order() || (!broadcast && old.broadcast) {
                return;
            }
        }
        state.channels = Some(write);
        state.channels_undo = None;
        state
            .outbox
            .retain(|b| !matches!(b, Body::GroupChannels { .. }));
    }

    pub(super) fn channels_copy_for(&self, g: usize, who: &Ed25519Key) -> Option<Body> {
        let group = &self.data.groups[g];
        let owner = group.owner(who)?;
        // ADR-074: only a write heard back from the group is confirmed;
        // an optimistic local write is never a catch-up copy.
        let w = group.channels_heard.as_ref()?;
        if !self.can_edit_channels(g)
            || group.channels_sent.contains(who)
            || self.index(&owner).is_some_and(|i| {
                matches!(
                    self.data.contacts[i].understands,
                    1..proto::GROUP_CHANNELS_LEVEL
                )
            })
        {
            return None;
        }
        Some(w.body(group.id))
    }

    pub(super) fn catch_up_channels(&mut self, i: usize) {
        let key = self.data.contacts[i].key;
        for g in 0..self.data.groups.len() {
            if !self.can_edit_channels(g) {
                continue;
            }
            for m in self.data.groups[g].devices() {
                let who = m.ed25519;
                if who != self.me()
                    && self.data.groups[g].owner(&who) == Some(key)
                    && let Some(body) = self.channels_copy_for(g, &who)
                {
                    if who == key {
                        if self.transmit(&key, body).is_err() {
                            continue;
                        }
                    } else {
                        self.transmit_device(&key, who, body);
                    }
                    self.data.groups[g].channels_sent.push(who);
                }
            }
        }
    }

    pub(super) fn requeue_unheard_channels(&mut self) {
        let (own, me) = (self.identity_key(), self.me());
        for group in &mut self.data.groups {
            if !group.left
                && group.main_admin() == Some(own)
                && let Some(w) = &group.channels
                && w.broadcast
                && w.device == me
                && group
                    .channels_heard
                    .as_ref()
                    .is_none_or(|h| h.order() < w.order())
                && !group
                    .outbox
                    .iter()
                    .any(|b| matches!(b, Body::GroupChannels { .. }))
            {
                group.outbox.push(w.body(group.id));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offline(name: &str) -> (Box<Engine>, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "termchat-channels-test-{name}-{}",
            std::process::id()
        ));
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

    fn channel(byte: u8, name: &str) -> proto::Channel {
        proto::Channel {
            id: [byte; 16],
            name: name.into(),
        }
    }

    fn write_body(
        group: proto::GroupId,
        seq: u64,
        device: Ed25519Key,
        channels: Vec<proto::Channel>,
    ) -> Body {
        Body::GroupChannels {
            group,
            seq,
            device,
            channels,
        }
    }

    fn channel_group(e: &mut Engine) -> (usize, Ed25519Key, Ed25519Key, Ed25519Key, Ed25519Key) {
        let (main, helper, moderator, ordinary) = ([1; 32], [2; 32], [3; 32], [4; 32]);
        let me = e.me();
        let gid = [7; 16];
        let members = [main, helper, moderator, ordinary, me];
        let roster_members = members
            .iter()
            .enumerate()
            .map(|(n, key)| proto::RosterMember {
                ed25519: *key,
                curve25519: *key,
                nickname: if *key == me {
                    "me".into()
                } else {
                    format!("m{n}")
                },
                reader: [(n + 1) as u8; 16],
            })
            .collect();
        e.data.groups.push(data::Group {
            id: gid,
            roster: Some(proto::Roster {
                group: gid,
                no: 1,
                admin: main,
                name: "ops".into(),
                members: roster_members,
                expires_in: None,
                signature: [0; 64],
            }),
            admins: vec![proto::AdminList {
                group: gid,
                no: 1,
                signer: main,
                admins: vec![main, helper],
                resign: None,
                signature: [0; 64],
            }],
            moderators: vec![proto::ModeratorList {
                group: gid,
                no: 1,
                signer: main,
                admin_signature: [0; 64],
                moderators: vec![moderator],
                signature: [0; 64],
            }],
            ..Default::default()
        });
        (e.data.groups.len() - 1, main, helper, moderator, ordinary)
    }

    fn add_linked_device(e: &mut Engine, g: usize, owner: Ed25519Key, device: Ed25519Key) {
        e.data.groups[g].member_devices.push((
            owner,
            proto::DeviceList {
                identity: owner,
                no: 1,
                devices: vec![proto::Device {
                    ed25519: device,
                    curve25519: device,
                    proof: [0; 64],
                }],
                signature: [0; 64],
            },
            vec![(device, [8; 16])],
        ));
    }

    #[tokio::test]
    async fn channel_writes_require_bound_main_admin_and_fresh_clock() {
        let (mut e, dir) = offline("admin");
        let (g, main, helper, moderator, ordinary) = channel_group(&mut e);
        let gid = e.data.groups[g].id;
        let linked = [9; 32];
        let channels = vec![channel(1, "dev")];

        for sender in [helper, moderator, ordinary, [55; 32]] {
            e.group_body(g, sender, write_body(gid, 1, sender, channels.clone()));
            assert!(e.data.groups[g].channels.is_none());
        }
        e.group_body(g, main, write_body([8; 16], 1, main, channels.clone()));
        assert!(e.data.groups[g].channels.is_none());
        e.group_body(
            g,
            main,
            write_body(gid, now() + PIN_CLOCK_AHEAD + 60, main, channels.clone()),
        );
        assert!(e.data.groups[g].channels.is_none());
        e.group_body(g, main, write_body(gid, 0, main, channels.clone()));
        assert!(e.data.groups[g].channels.is_none());

        // A device writes only while the owner's signed device list binds it.
        e.group_body(g, linked, write_body(gid, 1, linked, channels.clone()));
        assert!(e.data.groups[g].channels.is_none());
        add_linked_device(&mut e, g, main, linked);
        e.group_body(g, linked, write_body(gid, 1, linked, channels.clone()));
        assert_eq!(
            e.data.groups[g].channels.as_ref().map(|w| w.device),
            Some(linked)
        );
        e.data.groups[g].member_devices.clear();
        e.group_body(g, linked, write_body(gid, 2, linked, channels.clone()));
        assert_eq!(e.data.groups[g].channels.as_ref().map(|w| w.seq), Some(1));

        e.group_body(g, main, write_body(gid, 2, main, channels.clone()));
        assert_eq!(e.data.groups[g].channels.as_ref().map(|w| w.seq), Some(2));
        e.data.groups[g].left = true;
        e.group_body(g, main, write_body(gid, 3, main, channels.clone()));
        assert_eq!(e.data.groups[g].channels.as_ref().map(|w| w.seq), Some(2));

        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn parallel_channel_writes_agree_on_the_same_winner() {
        for reverse in [false, true] {
            let (mut e, dir) = offline(if reverse { "parallel-r" } else { "parallel" });
            let (g, main, ..) = channel_group(&mut e);
            let gid = e.data.groups[g].id;
            let linked = [9; 32];
            add_linked_device(&mut e, g, main, linked);
            let first = write_body(gid, 7, main, vec![channel(1, "dev")]);
            let second = write_body(gid, 7, linked, vec![channel(2, "ops")]);
            let (a, b) = if reverse {
                (second.clone(), first)
            } else {
                (first, second)
            };
            let sender_a = match &a {
                Body::GroupChannels { device, .. } => *device,
                _ => unreachable!(),
            };
            let sender_b = match &b {
                Body::GroupChannels { device, .. } => *device,
                _ => unreachable!(),
            };
            e.group_body(g, sender_a, a);
            e.group_body(g, sender_b, b);
            let winning = e.data.groups[g].channels.as_ref().unwrap();
            assert_eq!(winning.seq, 7);
            assert_eq!(winning.device, linked);
            assert_eq!(winning.channels[0].name, "ops");
            drop(e);
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[tokio::test]
    async fn channel_log_diffs_register_in_stable_event_order() {
        let (mut e, dir) = offline("log");
        let (g, main, ..) = channel_group(&mut e);
        let gid = e.data.groups[g].id;
        let old = vec![
            channel(10, "dev"),
            channel(11, "ops"),
            channel(12, "one"),
            channel(13, "two"),
        ];
        e.group_body(g, main, write_body(gid, 1, main, old));
        e.data.groups[g].modlog.clear();
        e.data.groups[g].modlog_dropped = 0;

        let new = vec![
            channel(13, "two"),
            channel(10, "code"),
            channel(12, "one"),
            channel(14, "new"),
        ];
        e.group_body(g, main, write_body(gid, 2, main, new));
        let events = &e.data.groups[g].modlog;
        assert_eq!(events.len(), 4);
        assert!(matches!(
            &events[0].event,
            data::ModLogEvent::ChannelRemoved {
                by,
                seq: 2,
                device,
                channel,
                name,
            } if *by == main && *device == main && *channel == [11; 16] && name == "ops"
        ));
        assert!(matches!(
            &events[1].event,
            data::ModLogEvent::ChannelCreated {
                channel,
                name,
                ..
            } if *channel == [14; 16] && name == "new"
        ));
        assert!(matches!(
            &events[2].event,
            data::ModLogEvent::ChannelRenamed {
                channel,
                old,
                new,
                ..
            } if *channel == [10; 16] && old == "dev" && new == "code"
        ));
        assert!(matches!(
            &events[3].event,
            data::ModLogEvent::ChannelsReordered { channels, .. }
                if channels == &vec![[13; 16], [10; 16], [12; 16]]
        ));

        let rows = e.group_modlog(g);
        assert!(rows.iter().any(|row| row.action == "removed the channel"));
        assert!(rows.iter().any(|row| row.action == "created the channel"));
        assert!(rows.iter().any(|row| row.action == "renamed the channel"));
        assert!(
            rows.iter()
                .any(|row| row.action == "reordered the channels")
        );

        e.group_body(
            g,
            main,
            write_body(gid, 1, main, vec![channel(15, "older")]),
        );
        assert_eq!(e.data.groups[g].modlog.len(), 4);
        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn channel_copies_catch_up_but_never_undo_group_writes() {
        let (mut e, dir) = offline("copy");
        let (g, main, ..) = channel_group(&mut e);
        let gid = e.data.groups[g].id;
        let linked = [9; 32];
        add_linked_device(&mut e, g, main, linked);
        let copied = write_body(gid, 5, linked, vec![channel(1, "dev")]);

        e.take_channels(g, main, copied.clone(), false);
        assert_eq!(
            e.data.groups[g].channels.as_ref().map(|w| w.broadcast),
            Some(false)
        );
        assert!(e.data.groups[g].modlog.is_empty());
        assert!(e.data.groups[g].channels_heard.is_none());

        e.group_body(g, linked, copied);
        let current = e.data.groups[g].channels.as_ref().unwrap();
        assert!(current.broadcast);
        assert_eq!(current.channels[0].name, "dev");
        assert_eq!(
            e.data.groups[g].channels_heard.as_ref().map(|w| w.seq),
            Some(5)
        );
        assert_eq!(e.data.groups[g].modlog.len(), 1);
        assert!(e.data.groups[g].messages.is_empty());
        assert_eq!(e.data.groups[g].unread, 0);

        e.take_channels(
            g,
            main,
            write_body(gid, 6, main, vec![channel(2, "ops")]),
            false,
        );
        assert_eq!(e.data.groups[g].channels.as_ref().map(|w| w.seq), Some(5));
        e.group_body(g, linked, write_body(gid, 6, linked, vec![]));
        let current = e.data.groups[g].channels.as_ref().unwrap();
        assert!(current.channels.is_empty());
        assert_eq!(current.seq, 6);
        e.take_channels(
            g,
            main,
            write_body(gid, 7, main, vec![channel(2, "ops")]),
            false,
        );
        assert!(
            e.data.groups[g]
                .channels
                .as_ref()
                .unwrap()
                .channels
                .is_empty()
        );
        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn channel_writes_rollback_strip_requeue_and_gate_copies() {
        let (mut e, dir) = offline("rollback");
        let (g, main, _helper, _moderator, ordinary) = channel_group(&mut e);
        let me = e.me();
        e.data.groups[g].admins[0].admins = vec![me];

        assert!(
            e.set_group_channels(g, vec![channel(1, "bad name!")])
                .is_err()
        );
        assert!(e.data.groups[g].channels.is_none());
        e.set_group_channels(g, vec![channel(1, "dev")]).unwrap();
        let first = e.data.groups[g].outbox.last().unwrap().clone();
        let Body::GroupChannels { seq: first_seq, .. } = first else {
            unreachable!();
        };
        e.data.groups[g].outbox.clear();
        // A real flush clears the undo when the write leaves the outbox.
        e.data.groups[g].channels_undo = None;
        e.group_body(g, me, first);
        assert_eq!(
            e.data.groups[g].channels_heard.as_ref().map(|w| w.seq),
            Some(first_seq)
        );

        e.set_group_channels(g, vec![channel(2, "ops")]).unwrap();
        assert_eq!(e.data.groups[g].outbox.len(), 1);
        let undo = e.data.groups[g].channels_undo.clone();
        let round: data::Group =
            serde_json::from_str(&serde_json::to_string(&e.data.groups[g]).unwrap()).unwrap();
        assert_eq!(
            serde_json::to_value(&round.channels_undo).unwrap(),
            serde_json::to_value(&undo).unwrap()
        );
        assert!(round.channels_undo.is_some_and(|u| u.is_some()));

        let mut backup = e.data.clone();
        backup.strip_conversations();
        let stripped = &backup.groups[g];
        assert!(stripped.channels_undo.is_none());
        assert!(stripped.channels_sent.is_empty());
        assert_eq!(
            stripped
                .channels
                .as_ref()
                .map(|w| w.channels[0].name.as_str()),
            Some("dev")
        );
        assert!(stripped.channels_heard.is_some());

        let backup_file = dir.join("backup");
        e.backup(&backup_file, "correct horse battery staple violin", None)
            .unwrap();
        let Unlocked::Open(restored) =
            Engine::unlock(&backup_file, b"correct horse battery staple violin").unwrap()
        else {
            panic!("backup must unlock");
        };
        let restored_group = &restored.data.groups[g];
        assert!(restored_group.messages.is_empty());
        assert!(restored_group.channels_undo.is_none());
        assert!(restored_group.channels_sent.is_empty());
        assert!(restored_group.channels_heard.is_some());
        assert_eq!(
            restored_group
                .channels
                .as_ref()
                .map(|w| w.channels[0].name.as_str()),
            Some("dev")
        );
        drop(restored);

        e.data.groups[g].admins[0].admins = vec![main];
        e.drop_pins_if_not_main(g);
        assert!(e.data.groups[g].outbox.is_empty());
        assert_eq!(
            e.data.groups[g]
                .channels
                .as_ref()
                .map(|w| w.channels[0].name.as_str()),
            Some("dev")
        );

        e.data.groups[g].admins[0].admins = vec![me];
        e.set_group_channels(g, vec![]).unwrap();
        e.data.groups[g].outbox.clear();
        e.requeue_unheard_channels();
        assert_eq!(
            e.data.groups[g]
                .outbox
                .iter()
                .filter(|b| matches!(b, Body::GroupChannels { .. }))
                .count(),
            1
        );
        e.requeue_unheard_channels();
        assert_eq!(
            e.data.groups[g]
                .outbox
                .iter()
                .filter(|b| matches!(b, Body::GroupChannels { .. }))
                .count(),
            1
        );

        let contact = data::Contact {
            key: ordinary,
            verified: true,
            ..Default::default()
        };
        let i = e.data.push_person(contact);
        e.data.contacts[i].understands = proto::GROUP_LABELS_LEVEL;
        assert!(e.channels_copy_for(g, &ordinary).is_none());
        assert!(!e.data.groups[g].channels_sent.contains(&ordinary));
        e.data.contacts[i].understands = proto::GROUP_CHANNELS_LEVEL;
        let copy = e.channels_copy_for(g, &ordinary).unwrap();
        let Body::GroupChannels { channels, .. } = copy else {
            unreachable!();
        };
        assert_eq!(channels[0].name, "dev");
        e.data.groups[g].channels_sent.push(ordinary);
        assert!(e.channels_copy_for(g, &ordinary).is_none());
        e.data.groups[g].reader = Some(proto::ReaderGrant {
            recv_id: [0; 16],
            send_id: [1; 16],
            token: [2; 32],
        });
        e.reshare_after_restart(ordinary);
        assert!(!e.data.groups[g].channels_sent.contains(&ordinary));
        e.set_group_channels(g, vec![channel(3, "reset")]).unwrap();
        let copy = e.channels_copy_for(g, &ordinary).unwrap();
        let Body::GroupChannels { channels, .. } = copy else {
            unreachable!();
        };
        assert_eq!(channels[0].name, "dev");

        e.data.groups[g].channels = Some(data::GroupChannelsWrite {
            seq: u64::MAX,
            device: me,
            channels: vec![],
            broadcast: true,
        });
        assert!(e.set_group_channels(g, vec![]).is_err());

        // A state file from before ADR-074 has no channel fields at all.
        let old: data::Group = serde_json::from_str("{}").unwrap();
        assert!(old.channels.is_none());
        assert!(old.channels_undo.is_none());
        assert!(old.channels_heard.is_none());
        assert!(old.channels_sent.is_empty());

        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn channel_write_at_the_clock_boundary_is_accepted() {
        let (mut e, dir) = offline("clock-edge");
        let (g, main, ..) = channel_group(&mut e);
        let gid = e.data.groups[g].id;
        let seq = now() + PIN_CLOCK_AHEAD;
        e.group_body(g, main, write_body(gid, seq, main, vec![channel(1, "dev")]));
        assert_eq!(e.data.groups[g].channels.as_ref().map(|w| w.seq), Some(seq));
        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn senior_broadcast_channel_write_displaces_pending_local() {
        let (mut e, dir) = offline("senior");
        let (g, ..) = channel_group(&mut e);
        let gid = e.data.groups[g].id;
        let me = e.me();
        let linked = [9; 32];
        e.data.groups[g].admins[0].admins = vec![me];
        add_linked_device(&mut e, g, me, linked);
        e.set_group_channels(g, vec![channel(1, "dev")]).unwrap();
        let local = e.data.groups[g].channels.as_ref().unwrap().seq;
        assert_eq!(e.data.groups[g].outbox.len(), 1);

        e.group_body(
            g,
            linked,
            write_body(gid, local + 1, linked, vec![channel(2, "ops")]),
        );
        let current = e.data.groups[g].channels.as_ref().unwrap();
        assert_eq!(current.channels[0].name, "ops");
        assert!(e.data.groups[g].outbox.is_empty());
        assert!(e.data.groups[g].channels_undo.is_none());
        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn unheard_channel_write_is_requeued_once_after_restart() {
        let (mut e, dir) = offline("restart");
        let (g, ..) = channel_group(&mut e);
        let me = e.me();
        e.data.groups[g].admins[0].admins = vec![me];
        e.set_group_channels(g, vec![channel(1, "dev")]).unwrap();
        e.data.groups[g].outbox.clear();
        assert!(e.persist());
        drop(e);

        let Unlocked::Open(mut e) =
            Engine::unlock(&dir.join("state"), b"correct horse battery staple violin").unwrap()
        else {
            panic!("state must unlock");
        };
        assert_eq!(
            e.data.groups[g]
                .outbox
                .iter()
                .filter(|b| matches!(b, Body::GroupChannels { .. }))
                .count(),
            1
        );
        e.requeue_unheard_channels();
        assert_eq!(
            e.data.groups[g]
                .outbox
                .iter()
                .filter(|b| matches!(b, Body::GroupChannels { .. }))
                .count(),
            1
        );
        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn channel_log_keeps_its_limit() {
        let (mut e, dir) = offline("limit");
        let (g, main, ..) = channel_group(&mut e);
        let gid = e.data.groups[g].id;
        for seq in 1..=520 {
            let channels = if seq % 2 == 0 {
                vec![]
            } else {
                vec![channel(1, "dev")]
            };
            e.group_body(g, main, write_body(gid, seq, main, channels));
        }
        assert_eq!(e.data.groups[g].modlog.len(), data::MODLOG_LIMIT);
        assert!(e.data.groups[g].modlog_dropped > 0);
        assert!(e.data.groups[g].modlog.iter().any(|row| matches!(
            row.event,
            data::ModLogEvent::ChannelRemoved { seq: 520, .. }
        )));
        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
