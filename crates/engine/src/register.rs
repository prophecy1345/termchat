//! ADR-072 and ADR-074. Keep the public Group fields and their JSON names.
use super::*;
use data::Group;

impl Group {
    pub(crate) fn rollback_registers(&mut self) {
        Labels::rollback(self);
        Channels::rollback(self);
        self.rollback_rules();
    }

    pub(super) fn erase_registers(&mut self) {
        Labels::erase(self);
        Channels::erase(self);
        self.erase_rules();
        self.channel_mutes.clear();
    }
}

impl Engine {
    pub(super) fn can_edit_register(&self, g: usize) -> bool {
        self.data
            .groups
            .get(g)
            .is_some_and(|group| !group.left && group.main_admin() == Some(self.identity_key()))
            && !self.removed()
    }

    pub(super) fn take_register(
        &mut self,
        g: usize,
        from: Ed25519Key,
        body: Body,
        broadcast: bool,
    ) {
        if matches!(body, Body::ChannelRules { .. }) {
            return self.take_rules(g, from, body, broadcast);
        }
        let state = &mut self.data.groups[g];
        if matches!(body, Body::GroupLabels { .. }) {
            Labels::take(state, from, body, broadcast);
        } else if Channels::take(state, from, body, broadcast) {
            self.after_channels_shown(g);
        }
    }

    pub(super) fn catch_up_registers(&mut self, i: usize, previous: u16) {
        Labels::catch_up(self, i, previous);
        Channels::catch_up(self, i, previous);
        self.catch_up_rules(i, previous);
    }
}

impl Labels {
    fn level(&self) -> u16 {
        proto::GROUP_LABELS_LEVEL
    }

    fn copy(group: &Group) -> Option<&Self> {
        group.labels.as_ref().filter(|w| !w.labels.is_empty())
    }
}

impl Channels {
    fn level(&self) -> u16 {
        if self.channels.iter().any(|c| c.admins_only) {
            proto::ANNOUNCEMENTS_LEVEL
        } else {
            proto::GROUP_CHANNELS_LEVEL
        }
    }

    fn copy(group: &Group) -> Option<&Self> {
        // Only confirmed channels, including a reset to #general.
        group.channels_heard.as_ref()
    }
}

macro_rules! register {
    ($write:ident { $value:ident, $heard:ident, $undo:ident, $sent:ident };
     $body:ident $(| $v2:ident)?, $check:ident, $log:ident) => {
        impl $write {
            fn order(&self) -> (u64, Ed25519Key) {
                (self.seq, self.device)
            }

            pub(super) fn next_seq(group: &Group) -> Option<u64> {
                let seq = group.$value.as_ref().map_or(0, |w| w.seq);
                Some(seq.checked_add(1)?.max(now()))
            }

            fn unheard(&self, group: &Group) -> bool {
                group
                    .$heard
                    .as_ref()
                    .is_none_or(|h| h.order() < self.order())
            }

            fn body(&self, group: proto::GroupId) -> Body {
                $(if self.level() == proto::ANNOUNCEMENTS_LEVEL {
                    return Body::$v2 { group, seq: self.seq, device: self.device, $value: self.$value.clone() };
                })?
                Body::$body {
                    group,
                    seq: self.seq,
                    device: self.device,
                    $value: self.$value.clone(),
                }
            }

            fn queued(body: &Body) -> bool {
                matches!(body, Body::$body { .. } $(| Body::$v2 { .. })?)
            }

            pub(super) fn queue(self, group: &mut Group) {
                group.$undo.get_or_insert_with(|| group.$value.clone());
                group.outbox.retain(|b| !Self::queued(b));
                group.outbox.push(self.body(group.id));
                group.$value = Some(self);
            }

            pub(super) fn forget_sent_undo(group: &mut Group) {
                if !group.outbox.iter().any(Self::queued) {
                    group.$undo = None;
                }
            }

            fn rollback(group: &mut Group) {
                group.outbox.retain(|b| !Self::queued(b));
                if let Some(undo) = group.$undo.take() {
                    group.$value = undo
                        .into_iter()
                        .chain(group.$heard.clone())
                        .max_by_key(Self::order);
                }
            }

            fn erase(group: &mut Group) {
                group.outbox.retain(|b| !Self::queued(b));
                group.$undo = None;
                group.$value = None;
                group.$heard = None;
                group.$sent.clear();
            }

            // Only a winning write replaces the displayed register.
            fn take(state: &mut Group, from: Ed25519Key, body: Body, broadcast: bool) -> bool {
                let (group, seq, device, $value) = match body {
                    Body::$body { group, seq, device, $value }
                    $(| Body::$v2 { group, seq, device, $value })? => (group, seq, device, $value),
                    _ => return false,
                };
                let Some(by) = state.owner(&from) else {
                    return false;
                };
                if state.left
                    || state.id != group
                    || state.main_admin() != Some(by)
                    || (broadcast && device != from)
                    || seq.saturating_sub(now()) > PIN_CLOCK_AHEAD
                    || proto::$check(seq, &$value).is_err()
                    || (!broadcast && state.$heard.is_some())
                {
                    return false;
                }
                let write = Self {
                    seq,
                    device,
                    $value,
                    broadcast,
                };
                // Log broadcasts even under a newer optimistic write or copy.
                if broadcast && write.unheard(state) {
                    state.$log(by, &write);
                    state.$heard = Some(write.clone());
                }
                if let Some(old) = &mut state.$value {
                    if broadcast && old.order() == write.order() && old.$value == write.$value {
                        old.broadcast = true;
                    }
                    if old.order() >= write.order() || (!broadcast && old.broadcast) {
                        return false;
                    }
                }
                state.$value = Some(write);
                state.$undo = None;
                state.outbox.retain(|b| !Self::queued(b));
                true
            }

            pub(super) fn copy_for(e: &Engine, g: usize, who: &Ed25519Key) -> Option<Body> {
                let group = &e.data.groups[g];
                let owner = group.owner(who)?;
                let w = Self::copy(group)?;
                // Our own linked device has its own level, not our identity's.
                if !e.can_edit_register(g)
                    || group.$sent.contains(who)
                    || e.index(&owner)
                        .or_else(|| e.index(who))
                        .is_some_and(|i| (1..w.level()).contains(&e.data.contacts[i].understands))
                {
                    return None;
                }
                Some(w.body(group.id))
            }

            fn catch_up(e: &mut Engine, i: usize, previous: u16) {
                if previous >= e.data.contacts[i].understands {
                    return;
                }
                let (key, own) = (e.data.contacts[i].key, e.data.contacts[i].own);
                for g in 0..e.data.groups.len() {
                    if !e.can_edit_register(g) || Self::copy(&e.data.groups[g]).is_none_or(|w|
                        previous >= w.level() || e.data.contacts[i].understands < w.level()
                    ) {
                        continue;
                    }
                    // ADR-074 amendment 3: a device that read our broadcast as
                    // unknown takes no copy over it; say the same write again.
                    let member = e.data.groups[g].devices().iter().any(|m| {
                        (own && m.ed25519 == key) || e.data.groups[g].owner(&m.ed25519) == Some(key)
                    });
                    let group = &e.data.groups[g];
                    if member
                        && !group.outbox.iter().any(Self::queued)
                        && let Some(w) = group.$heard.as_ref().filter(|w| w.device == e.me())
                    {
                        let body = w.body(group.id);
                        e.data.groups[g].outbox.push(body);
                        e.flush_group(g);
                    }
                    for m in e.data.groups[g].devices() {
                        let who = m.ed25519;
                        // Contact `i` owns `who`, or is our own linked device `who`.
                        if who != e.me()
                            && ((own && who == key) || e.data.groups[g].owner(&who) == Some(key))
                            && let Some(body) = Self::copy_for(e, g, &who)
                            && e.send_to_member((who != key).then_some(key), who, body)
                        {
                            e.data.groups[g].$sent.push(who);
                        }
                    }
                }
            }

            pub(super) fn requeue_unheard(e: &mut Engine) {
                let (own, me) = (e.identity_key(), e.me());
                for group in &mut e.data.groups {
                    if !group.left
                        && group.main_admin() == Some(own)
                        && let Some(w) = &group.$value
                        && w.broadcast
                        && w.device == me
                        && w.unheard(group)
                        && !group.outbox.iter().any(Self::queued)
                    {
                        group.outbox.push(w.body(group.id));
                    }
                }
            }
        }
    };
}

register!(
    Labels { labels, labels_heard, labels_undo, labels_sent };
    GroupLabels, check_group_labels, log_labels
);
register!(
    Channels { channels, channels_heard, channels_undo, channels_sent };
    GroupChannels | GroupChannelsV2, check_group_channels, log_channels
);
