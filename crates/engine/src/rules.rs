//! ADR-074 I16: each channel's slow mode and stage speakers. One register
//! per channel, `#general` included, written by the main admin alone.
use super::*;
use data::{ChannelRulesWrite as Rules, Group, ModLogEvent};

/// Rules kept for ids outside the register, waiting for their channel.
const MAX_PENDING_RULES: usize = 16;

impl Rules {
    fn order(&self) -> (u64, Ed25519Key) {
        (self.seq, self.device)
    }

    fn body(&self, group: proto::GroupId) -> Body {
        Body::ChannelRules {
            group,
            channel: self.channel,
            seq: self.seq,
            device: self.device,
            slow: self.slow,
            speakers: self.speakers.clone(),
        }
    }
}

fn queued(body: &Body, channel: &[u8; 16]) -> bool {
    matches!(body, Body::ChannelRules { channel: c, .. } if c == channel)
}

impl Group {
    /// The confirmed rules of `channel`, which reception, slow mode and
    /// catch-up go by; a local unsent write is not one.
    pub fn rules(&self, channel: &[u8; 16]) -> Option<&Rules> {
        self.channel_rules_heard
            .iter()
            .find(|r| r.channel == *channel)
    }

    /// The rules the main admin's form shows, an unsent write included.
    pub fn shown_rules(&self, channel: &[u8; 16]) -> Option<&Rules> {
        self.channel_rules.iter().find(|r| r.channel == *channel)
    }

    /// A speaker on stage `channel` now: named in its confirmed rules, a
    /// current member and not an admin, whatever the list still says.
    pub(crate) fn speaker(&self, channel: [u8; 16], who: Ed25519Key) -> bool {
        self.rules(&channel)
            .is_some_and(|r| r.speakers.contains(&who))
            && self.members().iter().any(|m| m.ed25519 == who)
            && !self.admin_keys().contains(&who)
    }

    /// `channel`'s slow-mode interval as it holds `own`: zero when off,
    /// and for admins and moderators, who are not slowed.
    pub(crate) fn slowed(&self, channel: &[u8; 16], own: Ed25519Key) -> u16 {
        match self.rules(channel) {
            Some(r)
                if !self.admin_keys().contains(&own) && !self.moderator_keys().contains(&own) =>
            {
                r.slow
            }
            _ => 0,
        }
    }

    /// Seconds until `own` may add new content to `channel` under its slow
    /// mode; none when it may now. Admins and moderators are not slowed.
    pub(crate) fn slow_wait(&self, channel: [u8; 16], own: Ed25519Key, t: u64) -> Option<u64> {
        let slow = u64::from(self.slowed(&channel, own));
        if slow == 0 {
            return None;
        }
        // Our posts from every device of ours come back as our own rows.
        let last = self
            .messages
            .iter()
            .filter(|m| {
                m.mine
                    && m.channel == channel
                    && !matches!(m.status, Status::System | Status::Failed(_))
            })
            .map(|m| m.at)
            .max()?;
        let next = last.saturating_add(slow);
        (next > t).then(|| next - t)
    }

    /// Replaces `rules.channel`'s entry in the shown or the heard list.
    /// Past the cap, rules for ids outside the register go, oldest first.
    fn put_rules(&mut self, heard: bool, rules: Rules) {
        let known: Vec<[u8; 16]> = self
            .channel_rules
            .iter()
            .chain(&self.channel_rules_heard)
            .map(|r| r.channel)
            .filter(|c| self.channel_known(c))
            .collect();
        let list = if heard {
            &mut self.channel_rules_heard
        } else {
            &mut self.channel_rules
        };
        list.retain(|r| r.channel != rules.channel);
        list.push(rules);
        let mut pending: Vec<_> = list
            .iter()
            .filter(|r| !known.contains(&r.channel))
            .map(|r| (r.order(), r.channel))
            .collect();
        if pending.len() > MAX_PENDING_RULES {
            pending.sort();
            let gone: Vec<_> = pending[..pending.len() - MAX_PENDING_RULES]
                .iter()
                .map(|(_, c)| *c)
                .collect();
            list.retain(|r| !gone.contains(&r.channel));
        }
    }

    fn rules_channel_name(&self, channel: &[u8; 16]) -> String {
        if *channel == proto::GENERAL_CHANNEL {
            return "general".into();
        }
        self.channels
            .iter()
            .flat_map(|w| &w.channels)
            .find(|c| c.id == *channel)
            .map_or_else(
                || channel[..4].iter().map(|b| format!("{b:02x}")).collect(),
                |c| c.name.clone(),
            )
    }

    fn log_rules(&mut self, by: Ed25519Key, new: &Rules) {
        let (old_slow, old_speakers) = self
            .rules(&new.channel)
            .map_or((0, Vec::new()), |r| (r.slow, r.speakers.clone()));
        let name = self.rules_channel_name(&new.channel);
        let at = now();
        let (seq, device, channel) = (new.seq, new.device, new.channel);
        if old_slow != new.slow {
            self.modlog_push(
                at,
                ModLogEvent::ChannelSlow {
                    by,
                    seq,
                    device,
                    channel,
                    name: name.clone(),
                    slow: new.slow,
                },
            );
        }
        let changed = new
            .speakers
            .iter()
            .filter(|k| !old_speakers.contains(k))
            .map(|k| (*k, true))
            .chain(
                old_speakers
                    .iter()
                    .filter(|k| !new.speakers.contains(k))
                    .map(|k| (*k, false)),
            );
        for (member, speaker) in changed.collect::<Vec<_>>() {
            self.modlog_push(
                at,
                ModLogEvent::ChannelSpeaker {
                    by,
                    seq,
                    device,
                    channel,
                    name: name.clone(),
                    member,
                    speaker,
                },
            );
        }
    }

    /// Back to the confirmed rules after our unsent writes were dropped.
    // shortcut: the heard rules stand in for an undo, so a write sent but not
    // yet echoed reverts too; the main admin sets it again. Keep an undo per
    // channel if that ever matters.
    pub(crate) fn rollback_rules(&mut self) {
        self.outbox
            .retain(|b| !matches!(b, Body::ChannelRules { .. }));
        self.channel_rules = self.channel_rules_heard.clone();
    }

    pub(crate) fn erase_rules(&mut self) {
        self.outbox
            .retain(|b| !matches!(b, Body::ChannelRules { .. }));
        self.channel_rules.clear();
        self.channel_rules_heard.clear();
        self.rules_sent.clear();
    }
}

impl Engine {
    /// The main admin sets `channel`'s slow mode and speakers in group `g`.
    pub fn set_channel_rules(
        &mut self,
        g: usize,
        channel: [u8; 16],
        slow: u16,
        speakers: Vec<Ed25519Key>,
    ) -> Result<(), String> {
        if !self.can_edit_register(g) {
            return Err("only the main admin can change channel rules".into());
        }
        let group = &self.data.groups[g];
        if !group.channel_known(&channel) {
            return Err("no such channel".into());
        }
        let choices = self.speaker_choices(g, channel);
        if speakers.iter().any(|k| !choices.contains(k)) {
            return Err(
                "a speaker must be a member who is not an admin, where only admins post".into(),
            );
        }
        let seq = group
            .shown_rules(&channel)
            .map_or(0, |r| r.seq)
            .checked_add(1)
            .ok_or("channel rules ordering exhausted")?
            .max(now());
        proto::check_channel_rules(seq, slow, &speakers)
            .map_err(|_| "unknown slow mode interval or repeated speaker")?;
        let rules = Rules {
            channel,
            seq,
            device: self.me(),
            slow,
            speakers,
        };
        let before = self.data.groups[g].clone();
        let group = &mut self.data.groups[g];
        group.outbox.retain(|b| !queued(b, &channel));
        group.outbox.push(rules.body(group.id));
        group.put_rules(false, rules);
        if !self.persist() {
            self.data.groups[g] = before;
            self.persist();
            return Err("could not save the channel rules before sending".into());
        }
        self.flush_group(g);
        Ok(())
    }

    /// A rules write from `from`: broadcast in the group, or the main
    /// admin's one-to-one catch-up copy. Only a winning write replaces.
    pub(super) fn take_rules(&mut self, g: usize, from: Ed25519Key, body: Body, broadcast: bool) {
        let Body::ChannelRules {
            group,
            channel,
            seq,
            device,
            slow,
            speakers,
        } = body
        else {
            return;
        };
        let state = &mut self.data.groups[g];
        let Some(by) = state.owner(&from) else {
            return;
        };
        let heard = state.rules(&channel).map(Rules::order);
        // `#general` is never a stage. Elsewhere speakers count only while
        // the channel is one, so rules that beat its flag here are kept.
        let open = channel == proto::GENERAL_CHANNEL;
        if state.left
            || state.id != group
            || state.main_admin() != Some(by)
            || (broadcast && device != from)
            || seq.saturating_sub(now()) > PIN_CLOCK_AHEAD
            || proto::check_channel_rules(seq, slow, &speakers).is_err()
            || (open && !speakers.is_empty())
            || (!broadcast && heard.is_some())
        {
            return;
        }
        let rules = Rules {
            channel,
            seq,
            device,
            slow,
            speakers,
        };
        if heard.is_none_or(|h| h < rules.order()) {
            if broadcast {
                state.log_rules(by, &rules);
            }
            state.put_rules(true, rules.clone());
        }
        if state
            .shown_rules(&channel)
            .is_none_or(|r| r.order() < rules.order())
        {
            state.outbox.retain(|b| !queued(b, &channel));
            state.put_rules(false, rules);
        }
    }

    /// One-to-one copies of the confirmed rules for member device `who`,
    /// from the main admin, once, and never to a device known to be older.
    pub(super) fn rules_copies(&self, g: usize, who: &Ed25519Key) -> Vec<Body> {
        let group = &self.data.groups[g];
        let Some(owner) = group.owner(who) else {
            return Vec::new();
        };
        if !self.can_edit_register(g)
            || group.rules_sent.contains(who)
            || self
                .index(&owner)
                .or_else(|| self.index(who))
                .is_some_and(|i| {
                    (1..proto::CHANNEL_RULES_LEVEL).contains(&self.data.contacts[i].understands)
                })
        {
            return Vec::new();
        }
        group
            .channel_rules_heard
            .iter()
            .map(|r| r.body(group.id))
            .collect()
    }

    /// Contact `i` reads rules from now: their devices in our groups get them.
    pub(super) fn catch_up_rules(&mut self, i: usize, previous: u16) {
        let level = proto::CHANNEL_RULES_LEVEL;
        if previous >= level || self.data.contacts[i].understands < level {
            return;
        }
        let (key, own) = (self.data.contacts[i].key, self.data.contacts[i].own);
        for g in 0..self.data.groups.len() {
            if !self.can_edit_register(g) || self.data.groups[g].channel_rules_heard.is_empty() {
                continue;
            }
            // ADR-074 amendment 3: our broadcasts again, for a device that
            // read them as unknown and takes no copy over them.
            let me = self.me();
            let group = &self.data.groups[g];
            let member = group
                .devices()
                .iter()
                .any(|m| (own && m.ed25519 == key) || group.owner(&m.ed25519) == Some(key));
            let again: Vec<Body> = group
                .channel_rules_heard
                .iter()
                .filter(|r| {
                    member && r.device == me && !group.outbox.iter().any(|b| queued(b, &r.channel))
                })
                .map(|r| r.body(group.id))
                .collect();
            if !again.is_empty() {
                self.data.groups[g].outbox.extend(again);
                self.flush_group(g);
            }
            for m in self.data.groups[g].devices() {
                let who = m.ed25519;
                if who == self.me()
                    || !((own && who == key) || self.data.groups[g].owner(&who) == Some(key))
                {
                    continue;
                }
                let copies = self.rules_copies(g, &who);
                if !copies.is_empty()
                    && copies
                        .into_iter()
                        .all(|b| self.send_to_member((who != key).then_some(key), who, b))
                {
                    self.data.groups[g].rules_sent.push(who);
                }
            }
        }
    }

    /// After a restart: our own rules writes no echo confirmed go again.
    pub(super) fn requeue_unheard_rules(&mut self) {
        let (own, me) = (self.identity_key(), self.me());
        for group in &mut self.data.groups {
            if group.left || group.main_admin() != Some(own) {
                continue;
            }
            let unheard: Vec<Body> = group
                .channel_rules
                .iter()
                .filter(|r| {
                    r.device == me
                        && group
                            .rules(&r.channel)
                            .is_none_or(|h| h.order() < r.order())
                        && !group.outbox.iter().any(|b| queued(b, &r.channel))
                })
                .map(|r| r.body(group.id))
                .collect();
            group.outbox.extend(unheard);
        }
    }
}

/// A slow-mode interval as the apps show it: "10 s", "5 min", "1 h".
pub fn slow_label(secs: u16) -> String {
    match secs {
        s if s % 3600 == 0 => format!("{} h", s / 3600),
        s if s % 60 == 0 => format!("{} min", s / 60),
        s => format!("{s} s"),
    }
}

impl Engine {
    /// ADR-074 I16: `channel`'s slow mode as it holds us: the interval and
    /// the seconds left before our next post. None when it does not hold us.
    pub fn group_slow(&self, g: usize, channel: [u8; 16]) -> Option<(u16, Option<u64>)> {
        let group = self.data.groups.get(g)?;
        let own = self.identity_key();
        let slow = group.slowed(&channel, own);
        (slow > 0).then(|| (slow, group.slow_wait(channel, own, now())))
    }

    /// ADR-074 I16: who may be a speaker in `channel` of group `g`:
    /// members who are not admins, when only admins post there.
    pub fn speaker_choices(&self, g: usize, channel: [u8; 16]) -> Vec<Ed25519Key> {
        let Some(group) = self.data.groups.get(g) else {
            return Vec::new();
        };
        let stage = group
            .channels
            .iter()
            .flat_map(|w| &w.channels)
            .any(|c| c.id == channel && c.admins_only);
        if !stage {
            return Vec::new();
        }
        let admins = group.admin_keys();
        group
            .members()
            .iter()
            .map(|m| m.ed25519)
            .filter(|k| !admins.contains(k))
            .collect()
    }

    /// ADR-074 I16.5: members whose app shows no speakers' posts: below
    /// level 20, and members whose level we do not know.
    pub fn rules_older_members(&self, g: usize) -> (usize, usize) {
        self.older_members(g, proto::CHANNEL_RULES_LEVEL)
    }

    /// ADR-074 I16: new content in `channel` now, or why it must wait.
    pub(super) fn check_slow(&self, g: usize, channel: [u8; 16]) -> Result<(), String> {
        let group = self.data.groups.get(g).ok_or("no such group")?;
        match group.slow_wait(channel, self.identity_key(), now()) {
            Some(wait) => Err(format!("Slow mode: next message in {wait} s")),
            None => Ok(()),
        }
    }
}
