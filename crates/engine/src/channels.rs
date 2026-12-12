use super::*;
use data::{GroupChannelsWrite, ModLogEvent, PendingChannelTag};

/// ADR-074: pending channel tags kept for one sending device.
pub(crate) const MAX_PENDING_CHANNEL_TAGS: usize = 50;
/// Tags a sender has out before their content: well under the receiver's
/// `MAX_PENDING_CHANNEL_TAGS`, so a burst never pushes an unmatched tag out.
pub(crate) const MAX_TAGS_IN_FLIGHT: usize = 8;
/// ADR-074: a tag older than this never pairs with late content.
pub(crate) const CHANNEL_TAG_TTL: u64 = 14 * 86_400;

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

impl GroupFeed {
    /// ADR-074: whether row `m` of `group` belongs to this feed.
    pub fn shows(self, group: &data::Group, m: &data::Msg) -> bool {
        match self {
            GroupFeed::Channel(channel) => m.channel == channel,
            GroupFeed::Former => {
                m.channel != proto::GENERAL_CHANNEL && !group.channel_known(&m.channel)
            }
        }
    }

    /// The channel new content goes to; `None` in the read-only former view.
    pub fn channel(self) -> Option<[u8; 16]> {
        match self {
            GroupFeed::Channel(channel) => Some(channel),
            GroupFeed::Former => None,
        }
    }
}

impl Engine {
    /// ADR-074, section 8: a group shows its channels once a second channel
    /// or a former one exists; until then it looks as before.
    /// The channel picker's rows: active channels in order, then one row for
    /// every former channel together, with their unread summed.
    pub fn channel_rows(&self, g: usize) -> Vec<(GroupFeed, ChannelInfo)> {
        let mut rows: Vec<_> = self
            .group_channel_infos(g)
            .unwrap_or_default()
            .into_iter()
            .map(|c| (GroupFeed::Channel(c.id), c))
            .collect();
        let former = self.former_channel_infos(g).unwrap_or_default();
        if let Some(first) = former.first() {
            rows.push((
                GroupFeed::Former,
                ChannelInfo {
                    name: format!("former channels ({})", former.len()),
                    unread: former.iter().map(|c| c.unread).sum(),
                    ..first.clone()
                },
            ));
        }
        rows
    }

    pub fn channels_offered(&self, g: usize) -> bool {
        self.group_channel_infos(g).is_some_and(|c| c.len() > 1)
            || self.former_channel_infos(g).is_some_and(|c| !c.is_empty())
    }
}

impl data::Group {
    pub(super) fn erase_channels(&mut self) {
        self.rollback_channels();
        self.channels = None;
        self.channels_heard = None;
        self.channels_sent.clear();
        self.pending_channel_tags.clear();
        self.channel_mutes.clear();
    }

    /// ADR-074: whether `channel` is in the register currently shown.
    pub fn channel_known(&self, channel: &[u8; 16]) -> bool {
        *channel == proto::GENERAL_CHANNEL
            || self
                .channels
                .as_ref()
                .is_some_and(|w| w.channels.iter().any(|c| c.id == *channel))
    }

    /// Whether a channel may take new content now. A created channel waits
    /// for its register's echo; a removed one closes with the local write.
    pub fn channel_write_open(&self, channel: &[u8; 16]) -> bool {
        *channel == proto::GENERAL_CHANNEL
            || self
                .channels
                .as_ref()
                .is_some_and(|w| w.channels.iter().any(|c| c.id == *channel))
                && self
                    .channels_heard
                    .as_ref()
                    .is_some_and(|w| w.channels.iter().any(|c| c.id == *channel))
    }

    /// The channel is either active now or still has rows as a former one.
    pub fn channel_visible(&self, channel: &[u8; 16]) -> bool {
        *channel == proto::GENERAL_CHANNEL
            || self.channel_known(channel)
            || self.messages.iter().any(|m| m.channel == *channel)
    }

    /// The channel's own quiet setting, live or expired alike.
    pub fn channel_mute(&self, channel: &[u8; 16]) -> Option<u64> {
        self.channel_mutes
            .iter()
            .find(|m| m.channel == *channel)
            .and_then(|m| m.until)
    }

    pub fn channel_muted(&self, channel: &[u8; 16]) -> bool {
        muted(self.channel_mute(channel))
    }

    /// One more unread row in `channel`; the group total moves with it.
    pub fn add_channel_unread(&mut self, channel: [u8; 16]) {
        self.unread = self.unread.saturating_add(1);
        match self
            .channel_unread
            .iter_mut()
            .find(|(id, _)| *id == channel)
        {
            Some((_, n)) => *n = n.saturating_add(1),
            None => self.channel_unread.push((channel, 1)),
        }
    }

    pub fn channel_unread(&self, channel: &[u8; 16]) -> usize {
        self.channel_unread
            .iter()
            .find(|(id, _)| id == channel)
            .map_or(0, |(_, n)| *n)
    }

    /// Clears one channel's counter, including its thread replies.
    pub fn clear_channel_unread(&mut self, channel: &[u8; 16]) -> bool {
        if let Some(n) = self
            .channel_unread
            .iter()
            .position(|(id, _)| id == channel)
            .map(|at| self.channel_unread.remove(at).1)
        {
            self.unread = self.unread.saturating_sub(n);
            return n > 0;
        }
        false
    }

    /// ADR-074: unknown-id accounting is bounded by retained rows. Once the
    /// last row of a non-active id is gone, its unread entry goes with it.
    pub(crate) fn prune_unknown_channel_unread(&mut self) {
        let active: Vec<_> = self
            .channels
            .as_ref()
            .map(|w| w.channels.iter().map(|c| c.id).collect())
            .unwrap_or_default();
        let retained: std::collections::BTreeSet<_> =
            self.messages.iter().map(|m| m.channel).collect();
        let mut gone: usize = 0;
        self.channel_unread.retain(|(id, n)| {
            let keep =
                *id == proto::GENERAL_CHANNEL || active.contains(id) || retained.contains(id);
            if !keep {
                gone = gone.saturating_add(*n);
            }
            keep
        });
        self.unread = self.unread.saturating_sub(gone);
    }

    /// Clears the shared counter of every channel outside the active list.
    pub fn clear_former_channel_unread(&mut self) -> bool {
        let active: Vec<_> = self
            .channels
            .as_ref()
            .map(|w| w.channels.iter().map(|c| c.id).collect())
            .unwrap_or_default();
        let mut gone: usize = 0;
        self.channel_unread.retain(|(id, n)| {
            let keep = *id == proto::GENERAL_CHANNEL || active.contains(id);
            if !keep {
                gone = gone.saturating_add(*n);
            }
            keep
        });
        self.unread = self.unread.saturating_sub(gone);
        gone > 0
    }

    pub fn channel_draft(&self, channel: &[u8; 16]) -> &str {
        if *channel == proto::GENERAL_CHANNEL {
            return &self.draft;
        }
        self.channel_drafts
            .iter()
            .find(|d| d.channel == *channel)
            .map_or("", |d| d.text.as_str())
    }

    /// The channel's draft to edit in place; `#general` keeps the group draft.
    /// Rows whose channel tag is out and whose content is not yet sent.
    pub(crate) fn tags_in_flight(&self) -> usize {
        self.messages
            .iter()
            .filter(|m| m.channel_tag_waiting.is_some() || m.channel_tag_ready)
            .count()
    }

    pub fn channel_draft_slot(&mut self, channel: [u8; 16]) -> &mut String {
        if channel == proto::GENERAL_CHANNEL {
            return &mut self.draft;
        }
        let at = match self
            .channel_drafts
            .iter()
            .position(|d| d.channel == channel)
        {
            Some(at) => at,
            None => {
                self.channel_drafts.push(data::ChannelDraft {
                    channel,
                    text: String::new(),
                });
                self.channel_drafts.len() - 1
            }
        };
        &mut self.channel_drafts[at].text
    }

    /// The feed a row of this group lives in.
    pub fn feed_of(&self, m: &data::Msg) -> GroupFeed {
        if self.channel_known(&m.channel) {
            GroupFeed::Channel(m.channel)
        } else {
            GroupFeed::Former
        }
    }

    pub fn set_channel_draft(&mut self, channel: [u8; 16], text: String) {
        if channel == proto::GENERAL_CHANNEL {
            self.draft = text;
            return;
        }
        self.channel_drafts.retain(|d| d.channel != channel);
        if !text.is_empty() {
            self.channel_drafts
                .push(data::ChannelDraft { channel, text });
        }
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
    /// Whether the target a tag names already has a row. Ids belong to the
    /// member, not to one device; the target kind still separates text,
    /// polls, events and files.
    fn channel_target_row(
        group: &data::Group,
        owner: Ed25519Key,
        own: Ed25519Key,
        target: proto::ChannelTarget,
    ) -> bool {
        let author_matches = |m: &data::Msg| m.author == Some(owner) || (owner == own && m.mine);
        group.messages.iter().any(|m| {
            if !author_matches(m) {
                return false;
            }
            match target {
                proto::ChannelTarget::Message(id) => {
                    m.id == Some(id) && m.file.is_none() && m.poll.is_none() && m.event.is_none()
                }
                proto::ChannelTarget::Poll(id) => m.id == Some(id) && m.poll.is_some(),
                proto::ChannelTarget::Event(id) => m.id == Some(id) && m.event.is_some(),
                proto::ChannelTarget::File(id) => m.file.as_ref().is_some_and(|f| f.id == id),
            }
        })
    }

    fn prune_channel_tags(group: &mut data::Group, at: u64) {
        group
            .pending_channel_tags
            .retain(|tag| at.saturating_sub(tag.at) <= CHANNEL_TAG_TTL);
    }

    /// ADR-074: remembers a checked tag by exact sending device and target.
    /// Equal repeats are ignored; a conflicting second tag never replaces
    /// the first. Each device keeps at most 50, oldest first out.
    pub(super) fn remember_channel_tag(
        &mut self,
        g: usize,
        device: Ed25519Key,
        owner: Ed25519Key,
        channel: [u8; 16],
        target: proto::ChannelTarget,
    ) {
        if channel == proto::GENERAL_CHANNEL {
            return;
        }
        let at = now();
        let own = self.identity_key();
        let group = &mut self.data.groups[g];
        Self::prune_channel_tags(group, at);
        if Self::channel_target_row(group, owner, own, target)
            || group
                .pending_channel_tags
                .iter()
                .any(|tag| tag.device == device && tag.target == target)
        {
            return;
        }
        group.pending_channel_tags.push(PendingChannelTag {
            device,
            target,
            channel,
            at,
        });
        while group
            .pending_channel_tags
            .iter()
            .filter(|tag| tag.device == device)
            .count()
            > MAX_PENDING_CHANNEL_TAGS
        {
            let Some(oldest) = group
                .pending_channel_tags
                .iter()
                .position(|tag| tag.device == device)
            else {
                break;
            };
            group.pending_channel_tags.remove(oldest);
        }
    }

    /// Takes the first matching tag, even when the content itself is a
    /// repeat or is dropped next.
    pub(super) fn take_channel_tag(
        &mut self,
        g: usize,
        device: Ed25519Key,
        target: proto::ChannelTarget,
    ) -> Option<[u8; 16]> {
        let group = &mut self.data.groups[g];
        Self::prune_channel_tags(group, now());
        let at = group
            .pending_channel_tags
            .iter()
            .position(|tag| tag.device == device && tag.target == target)?;
        Some(group.pending_channel_tags.remove(at).channel)
    }

    /// Drops tags of devices no longer in the group, as after a roster or
    /// device-list change.
    pub(super) fn prune_channel_tag_devices(&mut self, g: usize) {
        let devices: Vec<_> = self.data.groups[g]
            .devices()
            .into_iter()
            .map(|m| m.ed25519)
            .collect();
        self.data.groups[g]
            .pending_channel_tags
            .retain(|tag| devices.contains(&tag.device));
    }

    fn former_channel_name(group: &data::Group, channel: [u8; 16]) -> String {
        group
            .modlog
            .iter()
            .rev()
            .find_map(|entry| match &entry.event {
                ModLogEvent::ChannelRemoved {
                    channel: id, name, ..
                } if *id == channel => Some(name.clone()),
                ModLogEvent::ChannelRenamed {
                    channel: id, new, ..
                } if *id == channel => Some(new.clone()),
                ModLogEvent::ChannelCreated {
                    channel: id, name, ..
                } if *id == channel => Some(name.clone()),
                _ => None,
            })
            .unwrap_or_else(|| channel[..4].iter().map(|b| format!("{b:02x}")).collect())
    }

    fn channel_info(group: &data::Group, id: [u8; 16], name: String, former: bool) -> ChannelInfo {
        ChannelInfo {
            id,
            name,
            unread: group.channel_unread(&id),
            mute_until: group.channel_mute(&id),
            write_open: !former && group.channel_write_open(&id),
            former,
        }
    }

    /// Active channels of group `g`, `#general` first, in register order.
    pub fn group_channel_infos(&self, g: usize) -> Option<Vec<ChannelInfo>> {
        let group = self.data.groups.get(g)?;
        let mut out = vec![Self::channel_info(
            group,
            proto::GENERAL_CHANNEL,
            "general".into(),
            false,
        )];
        if let Some(write) = &group.channels {
            out.extend(
                write.channels.iter().map(|channel| {
                    Self::channel_info(group, channel.id, channel.name.clone(), false)
                }),
            );
        }
        Some(out)
    }

    /// Former channels with rows still in history, in first-seen order.
    /// Their names come from this device's heard moderation log when it has one.
    pub fn former_channel_infos(&self, g: usize) -> Option<Vec<ChannelInfo>> {
        let group = self.data.groups.get(g)?;
        let active: Vec<_> = group
            .channels
            .as_ref()
            .map(|w| w.channels.iter().map(|c| c.id).collect())
            .unwrap_or_default();
        let mut ids = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for m in &group.messages {
            if m.channel != proto::GENERAL_CHANNEL
                && !active.contains(&m.channel)
                && seen.insert(m.channel)
            {
                ids.push(m.channel);
            }
        }
        Some(
            ids.into_iter()
                .map(|id| Self::channel_info(group, id, Self::former_channel_name(group, id), true))
                .collect(),
        )
    }

    /// ADR-074: opens one channel of group `g`, or its shared former view.
    /// Only that feed's unread counter is cleared.
    pub fn open_group_feed(&mut self, g: usize, feed: GroupFeed) -> Result<(), String> {
        let group = self.data.groups.get_mut(g).ok_or("no such group")?;
        if let GroupFeed::Channel(channel) = feed
            && !group.channel_known(&channel)
        {
            return Err("no such channel".into());
        }
        let cleared = match feed {
            GroupFeed::Channel(channel) => group.clear_channel_unread(&channel),
            GroupFeed::Former => group.clear_former_channel_unread(),
        };
        self.open_group = Some(self.data.groups[g].id);
        self.open_channel = feed;
        if cleared {
            self.persist();
        }
        Ok(())
    }

    pub fn close_group_feed(&mut self) {
        self.open_group = None;
        self.open_channel = GroupFeed::default();
    }

    /// Whether rows in `channel` of group `g` arrive straight into the open feed.
    /// A group alert for content in `channel` of group `g`.
    pub(crate) fn push_group_alert(&mut self, g: usize, channel: Option<[u8; 16]>) {
        let group = self.data.groups[g].id;
        let in_view = match channel {
            Some(channel) => self.group_feed_open(g, channel),
            None => self.open_group == Some(group),
        };
        self.happened.push(Happened::GroupAlert { group, in_view });
    }

    pub(crate) fn group_feed_open(&self, g: usize, channel: [u8; 16]) -> bool {
        let Some(group) = self.data.groups.get(g) else {
            return false;
        };
        if self.open_group != Some(group.id) {
            return false;
        }
        match self.open_channel {
            GroupFeed::Channel(open) => open == channel,
            GroupFeed::Former => {
                channel != proto::GENERAL_CHANNEL && !group.channel_known(&channel)
            }
        }
    }

    /// Whether a row in this channel is quiet before mention exceptions.
    pub(crate) fn group_channel_muted(&self, g: usize, channel: &[u8; 16]) -> bool {
        self.data
            .groups
            .get(g)
            .is_some_and(|group| muted(group.muted_until) || group.channel_muted(channel))
    }

    /// Applies the shown register to local sending and the open feed. Rows
    /// already on the wire finish; queued content not started in a removed
    /// channel stops where it is instead of falling back to `#general`.
    fn after_channels_shown(&mut self, g: usize) {
        let gid = self.data.groups[g].id;
        let open_gone = self.open_group == Some(gid)
            && match self.open_channel {
                GroupFeed::Channel(channel) => {
                    channel != proto::GENERAL_CHANNEL
                        && !self.data.groups[g].channel_known(&channel)
                }
                GroupFeed::Former => false,
            };
        if open_gone {
            self.close_group_feed();
        }
        let active: Vec<_> = self.data.groups[g]
            .channels
            .as_ref()
            .map(|w| w.channels.iter().map(|c| c.id).collect())
            .unwrap_or_default();
        for m in &mut self.data.groups[g].messages {
            if !m.mine
                || m.status != Status::Queued
                || m.channel == proto::GENERAL_CHANNEL
                || active.contains(&m.channel)
                || m.file.as_ref().is_some_and(|f| f.done > 0)
            {
                continue;
            }
            m.status = Status::Failed("the channel is no longer available".into());
            m.channel_tag_waiting = None;
            m.channel_tag_ready = false;
        }
    }

    /// ADR-074: whether new content may be queued for `channel` now.
    /// `#general` is always open in a joined group; another channel must be
    /// in the shown register and confirmed by its group echo.
    pub fn check_group_channel_write(&self, g: usize, channel: [u8; 16]) -> Result<(), String> {
        let group = self.data.groups.get(g).ok_or("no such group")?;
        if channel == proto::GENERAL_CHANNEL {
            return Ok(());
        }
        if !group.channel_known(&channel) {
            return Err("no such channel".into());
        }
        if !group.channel_write_open(&channel) {
            return Err("this channel is not ready yet".into());
        }
        Ok(())
    }

    /// ADR-074: sets one channel's mute end, or clears it with `None`.
    /// Unknown ids are refused; a former channel keeps its setting while rows last.
    pub fn set_channel_mute(
        &mut self,
        g: usize,
        channel: [u8; 16],
        until: Option<u64>,
    ) -> Result<(), String> {
        let group = self.data.groups.get(g).ok_or("no such group")?;
        if !group.channel_visible(&channel) {
            return Err("no such channel".into());
        }
        let until = until.filter(|end| *end > now());
        let before = self.data.groups[g].channel_mutes.clone();
        let group = &mut self.data.groups[g];
        group.channel_mutes.retain(|m| m.channel != channel);
        if until.is_some() {
            group
                .channel_mutes
                .push(data::ChannelMute { channel, until });
        }
        if !self.persist() {
            self.data.groups[g].channel_mutes = before;
            self.persist();
            return Err("could not save the channel mute".into());
        }
        Ok(())
    }

    /// Cycles one channel's local mute exactly as a group's: off, 1h, 1d,
    /// always, off. Group and channel settings never replace each other.
    pub fn cycle_channel_mute(
        &mut self,
        g: usize,
        channel: [u8; 16],
    ) -> Result<Option<u64>, String> {
        let group = self.data.groups.get(g).ok_or("no such group")?;
        if !group.channel_visible(&channel) {
            return Err("no such channel".into());
        }
        let until = next_mute(group.channel_mute(&channel));
        self.set_channel_mute(g, channel, until)?;
        Ok(until)
    }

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
        let before = self.data.groups[g].clone();
        let before_open = (self.open_group, self.open_channel);
        let group = &mut self.data.groups[g];
        group
            .channels_undo
            .get_or_insert_with(|| group.channels.clone());
        group
            .outbox
            .retain(|b| !matches!(b, Body::GroupChannels { .. }));
        group.outbox.push(write.body(group.id));
        group.channels = Some(write);
        self.after_channels_shown(g);
        if !self.persist() {
            self.data.groups[g] = before;
            (self.open_group, self.open_channel) = before_open;
            self.persist();
            return Err("could not save the channel list before sending".into());
        }
        self.flush_group(g);
        Ok(())
    }

    fn channel_list(&self, g: usize) -> Result<Vec<proto::Channel>, String> {
        let group = self.data.groups.get(g).ok_or("no such group")?;
        Ok(group
            .channels
            .as_ref()
            .map(|w| w.channels.clone())
            .unwrap_or_default())
    }

    /// ADR-074: creates a custom channel and returns its id. `#general` is
    /// implicit and is never in the wire list.
    pub fn create_group_channel(&mut self, g: usize, name: &str) -> Result<[u8; 16], String> {
        let mut channels = self.channel_list(g)?;
        let mut id = [0; 16];
        for _ in 0..100 {
            getrandom::fill(&mut id).map_err(|e| e.to_string())?;
            if id != proto::GENERAL_CHANNEL && !channels.iter().any(|c| c.id == id) {
                break;
            }
        }
        if id == proto::GENERAL_CHANNEL || channels.iter().any(|c| c.id == id) {
            return Err("could not pick a channel id".into());
        }
        channels.push(proto::Channel {
            id,
            name: name.to_owned(),
        });
        self.set_group_channels(g, channels)?;
        Ok(id)
    }

    pub fn rename_group_channel(
        &mut self,
        g: usize,
        channel: [u8; 16],
        name: &str,
    ) -> Result<(), String> {
        let mut channels = self.channel_list(g)?;
        let Some(row) = channels.iter_mut().find(|c| c.id == channel) else {
            return Err("no such channel".into());
        };
        row.name = name.to_owned();
        self.set_group_channels(g, channels)
    }

    pub fn remove_group_channel(&mut self, g: usize, channel: [u8; 16]) -> Result<(), String> {
        let mut channels = self.channel_list(g)?;
        let before = channels.len();
        channels.retain(|c| c.id != channel);
        if channels.len() == before || channel == proto::GENERAL_CHANNEL {
            return Err("no such channel".into());
        }
        self.set_group_channels(g, channels)
    }

    /// Moves `channel` to zero-based `position` among the custom channels.
    pub fn move_group_channel(
        &mut self,
        g: usize,
        channel: [u8; 16],
        position: usize,
    ) -> Result<(), String> {
        let mut channels = self.channel_list(g)?;
        let Some(from) = channels.iter().position(|c| c.id == channel) else {
            return Err("no such channel".into());
        };
        let row = channels.remove(from);
        channels.insert(position.min(channels.len()), row);
        self.set_group_channels(g, channels)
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
        self.after_channels_shown(g);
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
    use crate::engine::group::{
        EARLY_LARGE_BYTES, MAX_EARLY_BYTES, MAX_EARLY_FRAMES, MAX_EARLY_LARGE, early_fits,
    };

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

    fn text_body(id: u64, reply_to: Option<proto::Ref>, text: &str) -> Body {
        Body::Message {
            id,
            sent_at: now(),
            expires_in: None,
            reply_to,
            text: text.into(),
        }
    }

    fn poll_body(id: u64, question: &str) -> Body {
        Body::Poll {
            id,
            sent_at: now(),
            expires_in: None,
            question: question.into(),
            options: vec!["yes".into(), "no".into()],
            multi: false,
        }
    }

    fn event_body(id: u64, starts_at: u64) -> Body {
        Body::Event {
            id,
            sent_at: now(),
            expires_in: None,
            title: "meet".into(),
            starts_at,
            duration: Some(3600),
            place: None,
        }
    }

    fn file_body(id: u32, size: u32, index: u16, bytes: usize) -> Body {
        Body::File {
            id,
            name: format!("f{id}.bin"),
            size,
            index,
            expires_in: None,
            data: vec![index as u8; bytes],
        }
    }

    fn hear_channels(
        e: &mut Engine,
        g: usize,
        main: Ed25519Key,
        seq: u64,
        channels: Vec<proto::Channel>,
    ) {
        let gid = e.data.groups[g].id;
        e.group_body(g, main, write_body(gid, seq, main, channels));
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

    /// Access and a connected-looking group link whose socket never answers:
    /// enough for the send state machine, with no network in the assertion.
    fn fake_group_link(e: &mut Engine, g: usize) -> Link {
        let url = "ws://127.0.0.1:9/";
        let gid = e.data.groups[g].id;
        {
            let group = &mut e.data.groups[g];
            group.relay_url = url.into();
            group.send_id = [9; 16];
            group.reader = Some(proto::ReaderGrant {
                recv_id: [8; 16],
                send_id: [9; 16],
                token: [7; 32],
            });
        }
        e.group_read.insert(gid);
        e.core().group_start(gid, now()).unwrap();
        let (relay, _events) = Relay::connect(url, Dial::Direct).unwrap();
        let link = Link {
            who: crate::engine::group::link_who(&gid),
            relay: url.into(),
        };
        e.links.insert(
            link.clone(),
            Live {
                relay,
                connected: true,
                creating: Vec::new(),
                refused: Vec::new(),
                create_due: None,
                create_wait: Duration::ZERO,
                subscribing: Vec::new(),
                heartbeats: BTreeMap::new(),
                version: None,
                tor: false,
                forward: tokio::spawn(async {}).abort_handle(),
            },
        );
        link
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

        // After handover the new first admin key writes the register; the old
        // main admin's next write is only history now.
        e.data.groups[g].admins.push(proto::AdminList {
            group: gid,
            no: 2,
            signer: helper,
            admins: vec![helper],
            resign: None,
            signature: [0; 64],
        });
        e.group_body(g, main, write_body(gid, 3, main, channels.clone()));
        assert_eq!(e.data.groups[g].channels.as_ref().map(|w| w.seq), Some(2));
        e.group_body(g, helper, write_body(gid, 3, helper, channels.clone()));
        assert_eq!(e.data.groups[g].channels.as_ref().map(|w| w.seq), Some(3));

        e.data.groups[g].left = true;
        e.group_body(g, helper, write_body(gid, 4, helper, channels.clone()));
        assert_eq!(e.data.groups[g].channels.as_ref().map(|w| w.seq), Some(3));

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
    async fn a_senior_group_write_logs_even_when_a_newer_copy_is_shown() {
        let (mut e, dir) = offline("copy-log-order");
        let (g, main, ..) = channel_group(&mut e);
        let gid = e.data.groups[g].id;
        let linked = [9; 32];
        add_linked_device(&mut e, g, main, linked);
        let newer_copy = write_body(gid, 7, linked, vec![channel(2, "ops")]);
        e.take_channels(g, main, newer_copy, false);
        assert_eq!(e.data.groups[g].channels.as_ref().map(|w| w.seq), Some(7));
        assert!(e.data.groups[g].channels_heard.is_none());

        // The seq 6 broadcast is senior to the empty journal base, so it is
        // logged and becomes that base. It still does not undo the newer copy
        // already shown; its own echo seq 7 confirms that copy and logs once.
        e.group_body(
            g,
            linked,
            write_body(gid, 6, linked, vec![channel(1, "dev")]),
        );
        assert_eq!(
            e.data.groups[g].channels_heard.as_ref().map(|w| w.seq),
            Some(6)
        );
        assert_eq!(e.data.groups[g].channels.as_ref().map(|w| w.seq), Some(7));
        assert!(!e.data.groups[g].channels.as_ref().unwrap().broadcast);
        assert_eq!(e.data.groups[g].modlog.len(), 1);

        e.group_body(
            g,
            linked,
            write_body(gid, 7, linked, vec![channel(2, "ops")]),
        );
        assert_eq!(
            e.data.groups[g].channels_heard.as_ref().map(|w| w.seq),
            Some(7)
        );
        assert!(e.data.groups[g].channels.as_ref().unwrap().broadcast);
        assert_eq!(e.data.groups[g].modlog.len(), 3);
        e.group_body(
            g,
            linked,
            write_body(gid, 6, linked, vec![channel(1, "dev")]),
        );
        assert_eq!(
            e.data.groups[g].modlog.len(),
            3,
            "a repeat older than the base adds nothing"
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

        // A failed save keeps the previous register and queue recoverable.
        let before = e.data.groups[g].clone();
        e.broken_disk = true;
        assert!(
            e.set_group_channels(g, vec![channel(4, "unsaved")])
                .is_err()
        );
        e.broken_disk = false;
        assert_eq!(
            serde_json::to_string(&e.data.groups[g].channels).unwrap(),
            serde_json::to_string(&before.channels).unwrap()
        );
        assert_eq!(
            serde_json::to_string(&e.data.groups[g].channels_undo).unwrap(),
            serde_json::to_string(&before.channels_undo).unwrap()
        );
        assert!(
            !e.data.groups[g]
                .outbox
                .iter()
                .any(|b| matches!(b, Body::GroupChannels { channels, .. } if channels.iter().any(|c| c.name == "unsaved")))
        );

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
        let old_data =
            data::Data::from_json(r#"{"groups":[{"unread":3,"draft":"old draft"}]}"#).unwrap();
        assert_eq!(
            old_data.groups[0].channel_unread,
            vec![(proto::GENERAL_CHANNEL, 3)]
        );
        assert_eq!(
            old_data.groups[0].channel_draft(&proto::GENERAL_CHANNEL),
            "old draft"
        );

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

    #[tokio::test]
    async fn channel_tags_match_exact_target_and_dropped_content_consumes() {
        let (mut e, dir) = offline("tags");
        let (g, main, ..) = channel_group(&mut e);
        let dev = [1; 16];
        let ops = [2; 16];
        hear_channels(
            &mut e,
            g,
            main,
            1,
            vec![channel(1, "dev"), channel(2, "ops")],
        );
        let linked = [9; 32];
        add_linked_device(&mut e, g, main, linked);
        let tag = |channel, target| Body::ChannelOf { channel, target };

        // The first tag wins over a conflicting repeat, then pairs by kind.
        e.group_body(g, main, tag(dev, proto::ChannelTarget::Message(10)));
        e.group_body(g, main, tag(ops, proto::ChannelTarget::Message(10)));
        e.group_body(g, main, text_body(10, None, "first"));
        assert_eq!(e.data.groups[g].messages[0].channel, dev);
        assert!(e.data.groups[g].pending_channel_tags.is_empty());

        e.group_body(g, main, tag(dev, proto::ChannelTarget::Poll(11)));
        e.group_body(g, main, text_body(11, None, "not a poll"));
        let text = e.data.groups[g]
            .messages
            .iter()
            .find(|m| m.id == Some(11))
            .unwrap();
        assert_eq!(text.channel, proto::GENERAL_CHANNEL);
        assert_eq!(e.data.groups[g].pending_channel_tags.len(), 1);
        e.group_body(g, main, tag(dev, proto::ChannelTarget::Poll(12)));
        e.group_body(g, main, poll_body(12, "lunch?"));
        let poll = e.data.groups[g]
            .messages
            .iter()
            .find(|m| m.poll.is_some())
            .unwrap();
        assert_eq!(poll.channel, dev);
        assert_eq!(e.data.groups[g].pending_channel_tags.len(), 1);
        e.data.groups[g].pending_channel_tags.clear();

        // Even content dropped by its own rules consumes the first matching tag.
        e.group_body(g, main, tag(ops, proto::ChannelTarget::Event(13)));
        e.group_body(g, main, event_body(13, now().saturating_sub(2 * 86_400)));
        assert!(e.data.groups[g].pending_channel_tags.is_empty());
        assert!(!e.data.groups[g].messages.iter().any(|m| m.id == Some(13)));
        e.group_body(g, main, event_body(13, now() + 3600));
        let event = e.data.groups[g]
            .messages
            .iter()
            .find(|m| m.id == Some(13))
            .unwrap();
        assert_eq!(event.channel, proto::GENERAL_CHANNEL);

        // Another device of the same member is not the tag's writer. Its repeat
        // still consumes the tag before the duplicate itself is dropped.
        e.group_body(g, linked, tag(ops, proto::ChannelTarget::Message(14)));
        e.group_body(g, main, text_body(14, None, "wrong device"));
        let wrong = e.data.groups[g]
            .messages
            .iter()
            .find(|m| m.id == Some(14))
            .unwrap();
        assert_eq!(wrong.channel, proto::GENERAL_CHANNEL);
        assert_eq!(e.data.groups[g].pending_channel_tags.len(), 1);
        e.group_body(g, linked, text_body(14, None, "wrong device"));
        assert!(e.data.groups[g].pending_channel_tags.is_empty());
        assert_eq!(
            e.data.groups[g]
                .messages
                .iter()
                .filter(|m| m.id == Some(14))
                .count(),
            1
        );

        // A tag after its row exists is late and never rewrites the row.
        e.group_body(g, main, tag(ops, proto::ChannelTarget::Message(14)));
        assert!(e.data.groups[g].pending_channel_tags.is_empty());

        // A file whose first save failed is neither queued nor sent.
        e.data.groups[g].mutes.clear();
        e.broken_disk = true;
        assert!(
            e.send_group_file_in_channel(g, dev, "unsaved.bin", vec![1])
                .is_err()
        );
        e.broken_disk = false;
        assert!(
            !e.data.groups[g]
                .messages
                .iter()
                .any(|m| m.file.as_ref().is_some_and(|f| f.name == "unsaved.bin"))
        );
        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Audit 2026-12-12, finding 13: an alert says whether its message
    /// landed in the feed open now, so another channel still alerts.
    #[tokio::test]
    async fn an_alert_knows_whether_its_channel_is_open() {
        let (mut e, dir) = offline("alert-in-view");
        let (g, main, ..) = channel_group(&mut e);
        let dev = [1; 16];
        hear_channels(&mut e, g, main, 1, vec![channel(1, "dev")]);
        e.open_group_feed(g, GroupFeed::Channel(dev)).unwrap();
        let in_view = |e: &mut Engine| {
            let seen: Vec<bool> = std::mem::take(&mut e.happened)
                .into_iter()
                .filter_map(|h| match h {
                    Happened::GroupAlert { in_view, .. } => Some(in_view),
                    _ => None,
                })
                .collect();
            seen
        };
        e.happened.clear();
        e.group_body(g, main, text_body(40, None, "in general"));
        assert_eq!(in_view(&mut e), vec![false]);
        e.group_body(
            g,
            main,
            Body::ChannelOf {
                channel: dev,
                target: proto::ChannelTarget::Message(41),
            },
        );
        e.group_body(g, main, text_body(41, None, "in dev"));
        assert_eq!(in_view(&mut e), vec![true]);
        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn replies_inherit_only_the_found_parents_channel() {
        let (mut e, dir) = offline("reply-channels");
        let (g, main, helper, ..) = channel_group(&mut e);
        let dev = [1; 16];
        let ops = [2; 16];
        hear_channels(
            &mut e,
            g,
            main,
            1,
            vec![channel(1, "dev"), channel(2, "ops")],
        );
        e.group_body(
            g,
            main,
            Body::ChannelOf {
                channel: dev,
                target: proto::ChannelTarget::Message(30),
            },
        );
        e.group_body(g, main, text_body(30, None, "root"));
        let reference = proto::Ref {
            id: 30,
            theirs: true,
        };

        e.group_body(g, helper, text_body(31, Some(reference), "answer"));
        let answer = e.data.groups[g]
            .messages
            .iter()
            .find(|m| m.id == Some(31))
            .unwrap();
        assert_eq!(answer.channel, dev);
        assert!(answer.reply_author.is_some());

        e.group_body(
            g,
            helper,
            Body::ChannelOf {
                channel: ops,
                target: proto::ChannelTarget::Message(32),
            },
        );
        e.group_body(g, helper, text_body(32, Some(reference), "conflicting"));
        let conflicting = e.data.groups[g]
            .messages
            .iter()
            .find(|m| m.id == Some(32))
            .unwrap();
        assert_eq!(conflicting.channel, ops);
        assert_eq!(conflicting.reply_to, None);
        assert_eq!(conflicting.reply_author, None);

        // A second author may reuse the id. From then on an untagged answer
        // has no one found target and starts in `#general`, unbound.
        e.group_body(g, helper, text_body(30, None, "same id"));
        e.group_body(g, main, text_body(33, Some(reference), "ambiguous"));
        let ambiguous = e.data.groups[g]
            .messages
            .iter()
            .find(|m| m.id == Some(33))
            .unwrap();
        assert_eq!(ambiguous.channel, proto::GENERAL_CHANNEL);
        assert_eq!(ambiguous.reply_author, None);

        // The same unresolved and conflicting quotes survive a real restart
        // as unresolved and conflicting; loading never rebuilds them later.
        assert!(e.persist());
        drop(e);
        let Unlocked::Open(e) =
            Engine::unlock(&dir.join("state"), b"correct horse battery staple violin").unwrap()
        else {
            panic!("state must unlock");
        };
        let restored_conflict = e.data.groups[g]
            .messages
            .iter()
            .find(|m| m.id == Some(32))
            .unwrap();
        assert_eq!(restored_conflict.reply_to, None);
        assert_eq!(restored_conflict.reply_author, None);
        let restored_ambiguous = e.data.groups[g]
            .messages
            .iter()
            .find(|m| m.id == Some(33))
            .unwrap();
        assert_eq!(restored_ambiguous.reply_author, None);

        let threads = e.group_threads(g).unwrap();
        let root = e.data.groups[g]
            .messages
            .iter()
            .position(|m| m.id == Some(30) && m.channel == dev)
            .unwrap();
        let in_thread = e.data.groups[g]
            .messages
            .iter()
            .position(|m| m.id == Some(31))
            .unwrap();
        assert_eq!(threads.root(in_thread), Some(root));
        let cross = e.data.groups[g]
            .messages
            .iter()
            .position(|m| m.id == Some(33))
            .unwrap();
        assert_eq!(threads.root(cross), None);
        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn stored_id_collisions_have_no_ambiguous_reactions_after_load() {
        let (mut e, dir) = offline("stored-collisions");
        let (g, _main, helper, moderator, ..) = channel_group(&mut e);
        for (author, text) in [(helper, "first"), (moderator, "second")] {
            let mut row = Msg::default();
            row.id = Some(90);
            row.author = Some(author);
            row.text = text.into();
            row.status = Status::Received;
            e.data.groups[g].messages.push(row);
        }
        e.data.groups[g].reactions.push((90, helper, 1));
        let json = serde_json::to_string(&e.data).unwrap();
        let loaded = crate::data::Data::from_json(&json).unwrap();
        assert!(loaded.groups[g].reactions.is_empty());
        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn ambiguous_reactions_are_cleared_and_never_move_rows() {
        let (mut e, dir) = offline("reactions");
        let (g, main, helper, ..) = channel_group(&mut e);
        e.group_body(g, main, text_body(40, None, "one"));
        e.data.groups[g].set_reaction(40, helper, Some(1));
        assert_eq!(e.data.groups[g].reactions.len(), 1);
        e.group_body(g, helper, text_body(40, None, "two"));
        assert!(e.data.groups[g].reactions.is_empty());
        e.group_body(
            g,
            main,
            Body::React {
                target: proto::Ref {
                    id: 40,
                    theirs: true,
                },
                reaction: Some(2),
            },
        );
        assert!(e.data.groups[g].reactions.is_empty());
        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn tagged_files_assemble_in_their_channel_up_to_the_limit() {
        let (mut e, dir) = offline("files");
        let (g, main, ..) = channel_group(&mut e);
        let dev = [1; 16];
        hear_channels(&mut e, g, main, 1, vec![channel(1, "dev")]);
        e.group_body(
            g,
            main,
            Body::ChannelOf {
                channel: dev,
                target: proto::ChannelTarget::File(99),
            },
        );
        e.group_body(g, main, file_body(99, 5, 0, 5));
        let file = e.data.groups[g]
            .messages
            .iter()
            .find(|m| m.file.is_some())
            .unwrap();
        assert_eq!(file.channel, dev);
        assert!(file.file.as_ref().unwrap().complete());
        assert!(e.data.groups[g].pending_channel_tags.is_empty());

        // A broken transfer reports in the incomplete file's channel.
        e.group_body(
            g,
            main,
            Body::ChannelOf {
                channel: dev,
                target: proto::ChannelTarget::File(100),
            },
        );
        e.group_body(g, main, file_body(100, 32_000, 0, proto::FILE_CHUNK));
        e.group_body(g, main, file_body(100, 32_000, 2, 5));
        assert!(e.data.groups[g].messages.iter().any(|m| {
            m.status == Status::System
                && m.channel == dev
                && m.text.contains("did not arrive whole")
        }));

        // The largest small-file document assembles chunk by chunk in the channel.
        e.group_body(
            g,
            main,
            Body::ChannelOf {
                channel: dev,
                target: proto::ChannelTarget::File(101),
            },
        );
        let chunks = (proto::MAX_FILE_BYTES as usize).div_ceil(proto::FILE_CHUNK);
        for index in 0..chunks {
            let start = index * proto::FILE_CHUNK;
            let len = (proto::MAX_FILE_BYTES as usize - start).min(proto::FILE_CHUNK);
            e.group_body(
                g,
                main,
                file_body(101, proto::MAX_FILE_BYTES, index as u16, len),
            );
        }
        let max = e.data.groups[g]
            .messages
            .iter()
            .find(|m| m.file.as_ref().is_some_and(|f| f.id == 101))
            .unwrap();
        assert_eq!(max.channel, dev);
        assert!(max.file.as_ref().unwrap().complete());
        assert_eq!(
            e.data.groups[g]
                .messages
                .iter()
                .filter(|m| m.file.as_ref().is_some_and(|f| f.id == 101))
                .count(),
            1,
            "the maximum file assembled exactly once"
        );
        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn unread_mute_and_former_opening_are_per_channel() {
        let (mut e, dir) = offline("unread");
        let (g, main, helper, ..) = channel_group(&mut e);
        let dev = [1; 16];
        let ops = [2; 16];
        hear_channels(
            &mut e,
            g,
            main,
            1,
            vec![channel(1, "dev"), channel(2, "ops")],
        );
        e.group_body(
            g,
            main,
            Body::ChannelOf {
                channel: dev,
                target: proto::ChannelTarget::Message(50),
            },
        );
        e.group_body(g, main, text_body(50, None, "dev one"));
        e.group_body(g, helper, text_body(51, None, "general one"));
        assert_eq!(e.data.groups[g].unread, 2);
        assert_eq!(e.data.groups[g].channel_unread(&dev), 1);
        assert_eq!(e.data.groups[g].channel_unread(&proto::GENERAL_CHANNEL), 1);

        e.open_group_feed(g, GroupFeed::Channel(dev)).unwrap();
        assert_eq!(e.data.groups[g].unread, 1);
        assert_eq!(e.data.groups[g].channel_unread(&dev), 0);
        assert_eq!(e.data.groups[g].channel_unread(&proto::GENERAL_CHANNEL), 1);

        e.close_group_feed();
        e.happened.drain(..).for_each(drop);
        e.set_channel_mute(g, dev, Some(u64::MAX)).unwrap();
        e.group_body(
            g,
            main,
            Body::ChannelOf {
                channel: dev,
                target: proto::ChannelTarget::Message(52),
            },
        );
        e.group_body(g, main, text_body(52, None, "quiet dev"));
        assert_eq!(e.data.groups[g].channel_unread(&dev), 1);
        assert!(
            e.happened.is_empty(),
            "a muted channel counts but does not alert"
        );

        e.group_body(
            g,
            helper,
            Body::ChannelOf {
                channel: ops,
                target: proto::ChannelTarget::Message(53),
            },
        );
        e.group_body(g, helper, text_body(53, None, "ops one"));
        e.group_body(
            g,
            helper,
            Body::ChannelOf {
                channel: ops,
                target: proto::ChannelTarget::Message(60),
            },
        );
        e.open_group_feed(g, GroupFeed::Channel(ops)).unwrap();
        assert_eq!(e.data.groups[g].channel_unread(&ops), 0);

        // Removal closes the open channel. A pair whose tag arrived before the
        // removal still finishes into former history, not into `#general`.
        hear_channels(&mut e, g, main, 2, vec![channel(1, "dev")]);
        assert_eq!(e.open_group, None);
        assert_eq!(e.open_channel, GroupFeed::Channel(proto::GENERAL_CHANNEL));
        e.group_body(g, helper, text_body(60, None, "started ops"));
        let former_row = e.data.groups[g]
            .messages
            .iter()
            .find(|m| m.id == Some(60))
            .unwrap();
        assert_eq!(former_row.channel, ops);
        assert_eq!(e.data.groups[g].channel_unread(&ops), 1);
        let former = e.former_channel_infos(g).unwrap();
        assert_eq!(former.len(), 1);
        assert_eq!(former[0].id, ops);
        assert_eq!(former[0].name, "ops");
        assert_eq!(former[0].unread, 1);

        let before = e.data.groups[g].unread;
        e.open_group_feed(g, GroupFeed::Former).unwrap();
        assert_eq!(e.data.groups[g].channel_unread(&ops), 0);
        assert_eq!(e.data.groups[g].unread, before - 1);
        assert_eq!(e.data.groups[g].channel_unread(&dev), 1);
        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn channel_removal_stops_only_unstarted_sends_and_holds_later() {
        let (mut e, dir) = offline("removal");
        let (g, main, helper, ..) = channel_group(&mut e);
        let ops = [2; 16];
        hear_channels(
            &mut e,
            g,
            main,
            1,
            vec![channel(1, "dev"), channel(2, "ops")],
        );
        e.group_body(g, helper, text_body(70, None, "former row"));
        let mut queued_row = Msg::default();
        queued_row.mine = true;
        queued_row.text = "queued".into();
        queued_row.at = now();
        queued_row.status = Status::Queued;
        queued_row.id = Some(71);
        queued_row.channel = ops;
        e.data.groups[g].messages.push(queued_row);
        e.send_group_file_in_channel(g, ops, "unstarted.bin", vec![2; 5])
            .unwrap();
        let mut file = FileMsg::new("started.bin", 5, Some(vec![1; 5]), None).unwrap();
        file.done = 1;
        let mut file_row = Msg::outgoing_file(file, None);
        file_row.channel = ops;
        file_row.status = Status::Queued;
        e.data.groups[g].messages.push(file_row);
        e.send_group_later_in_channel(g, ops, "later", now() + 3600)
            .unwrap();
        e.set_channel_mute(g, ops, Some(u64::MAX)).unwrap();
        e.data.groups[g].set_channel_draft(ops, "draft".into());
        e.open_group_feed(g, GroupFeed::Channel(ops)).unwrap();

        hear_channels(&mut e, g, main, 2, vec![channel(1, "dev")]);
        assert_eq!(e.open_group, None);
        let queued = e.data.groups[g]
            .messages
            .iter()
            .find(|m| m.id == Some(71))
            .unwrap();
        assert!(
            matches!(&queued.status, Status::Failed(why) if why == "the channel is no longer available")
        );
        let unstarted = e.data.groups[g]
            .messages
            .iter()
            .find(|m| m.file.as_ref().is_some_and(|f| f.name == "unstarted.bin"))
            .unwrap();
        assert!(
            matches!(&unstarted.status, Status::Failed(why) if why == "the channel is no longer available")
        );
        let file = e.data.groups[g]
            .messages
            .iter()
            .find(|m| m.file.as_ref().is_some_and(|f| f.name == "started.bin"))
            .unwrap();
        assert_eq!(file.status, Status::Queued, "a started file may finish");
        let started_row = e.data.groups[g]
            .messages
            .iter()
            .position(|m| m.file.as_ref().is_some_and(|f| f.name == "started.bin"))
            .unwrap();
        e.data.groups[g].messages.remove(started_row);
        assert!(
            e.send_group_file_in_channel(g, [1; 16], "next.bin", vec![3; 5])
                .is_ok(),
            "a failed unstarted file does not block the next file"
        );
        assert_eq!(e.data.groups[g].later.len(), 1);
        assert_eq!(e.data.groups[g].channel_draft(&ops), "draft");
        assert!(e.data.groups[g].channel_muted(&ops));

        // Due channel text does not fall back to `#general`; it waits to be
        // taken back or cancelled explicitly.
        e.data.groups[g].later[0].at = now().saturating_sub(1);
        let rows = e.data.groups[g].messages.len();
        e.send_due();
        assert_eq!(e.data.groups[g].later.len(), 1);
        assert_eq!(e.data.groups[g].messages.len(), rows);
        assert!(
            !e.data.groups[g]
                .messages
                .iter()
                .any(|m| { m.text == "later" && m.channel == proto::GENERAL_CHANNEL })
        );

        // Leaving the group does not turn that held entry into a permanent
        // timer loop: the ordinary no-access refusal drops it once.
        e.leave_group(g).unwrap();
        e.send_due();
        assert!(e.data.groups[g].later.is_empty());
        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn channel_tag_memory_ttl_and_device_pruning_are_bounded() {
        let (mut e, dir) = offline("tag-memory");
        let (g, main, ..) = channel_group(&mut e);
        let dev = [1; 16];
        for id in 0..60 {
            e.remember_channel_tag(g, main, main, dev, proto::ChannelTarget::Message(id));
        }
        let kept = e.data.groups[g]
            .pending_channel_tags
            .iter()
            .filter(|tag| tag.device == main)
            .count();
        assert_eq!(kept, MAX_PENDING_CHANNEL_TAGS);
        for id in 0..10 {
            assert!(!e.data.groups[g].pending_channel_tags.iter().any(|tag| {
                tag.device == main && tag.target == proto::ChannelTarget::Message(id)
            }));
        }
        assert!(
            e.data.groups[g].pending_channel_tags.iter().any(|tag| {
                tag.device == main && tag.target == proto::ChannelTarget::Message(10)
            })
        );

        for tag in &mut e.data.groups[g].pending_channel_tags {
            tag.at = now().saturating_sub(CHANNEL_TAG_TTL + 1);
        }
        assert_eq!(
            e.take_channel_tag(g, main, proto::ChannelTarget::Message(59)),
            None
        );
        assert!(e.data.groups[g].pending_channel_tags.is_empty());

        // A full group can burst at 32 sending devices without either device
        // passing its own cap; the total stays bounded by 32 * 50 small tags.
        for device_n in 0..32u8 {
            let device = [100 + device_n; 32];
            for id in 0..55 {
                e.remember_channel_tag(
                    g,
                    device,
                    main,
                    dev,
                    proto::ChannelTarget::Message(u64::from(device_n) * 100 + id),
                );
            }
        }
        assert_eq!(e.data.groups[g].pending_channel_tags.len(), 32 * 50);
        for device_n in 0..32u8 {
            let device = [100 + device_n; 32];
            assert_eq!(
                e.data.groups[g]
                    .pending_channel_tags
                    .iter()
                    .filter(|tag| tag.device == device)
                    .count(),
                50
            );
        }
        e.data.groups[g].pending_channel_tags.clear();

        let linked = [9; 32];
        add_linked_device(&mut e, g, main, linked);
        e.remember_channel_tag(g, linked, main, dev, proto::ChannelTarget::Message(90));
        e.remember_channel_tag(g, main, main, dev, proto::ChannelTarget::Message(91));
        e.data.groups[g].member_devices.clear();
        e.prune_channel_tag_devices(g);
        assert!(
            !e.data.groups[g]
                .pending_channel_tags
                .iter()
                .any(|tag| { tag.target == proto::ChannelTarget::Message(90) })
        );
        assert!(
            e.data.groups[g]
                .pending_channel_tags
                .iter()
                .any(|tag| { tag.target == proto::ChannelTarget::Message(91) })
        );
        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn tag_acceptance_never_confirms_content_and_failures_keep_it_queued() {
        let (mut e, dir) = offline("pairing");
        let (g, ..) = channel_group(&mut e);
        let dev = [1; 16];
        let mut paired = Msg::default();
        paired.mine = true;
        paired.text = "paired".into();
        paired.at = now();
        paired.status = Status::Queued;
        paired.id = Some(80);
        paired.channel = dev;
        e.data.groups[g].messages.push(paired);
        let row = 0;
        e.on_group_frame(g, ServerFrame::Accepted { client_id: 999 });
        assert_eq!(e.data.groups[g].messages[row].status, Status::Queued);

        e.data.groups[g].messages[row].channel_tag_waiting = Some(77);
        e.on_group_frame(g, ServerFrame::Accepted { client_id: 77 });
        assert_eq!(e.data.groups[g].messages[row].channel_tag_waiting, None);
        assert_eq!(
            e.data.groups[g].messages[row].status,
            Status::Queued,
            "the tag's acceptance is not the content's acceptance"
        );

        e.data.groups[g].messages[row].channel_tag_waiting = Some(78);
        e.on_group_frame(
            g,
            ServerFrame::Error {
                client_id: Some(78),
                code: proto::ErrorCode::RateLimited,
            },
        );
        assert_eq!(
            e.data.groups[g].messages[row].channel_tag_waiting,
            Some(78),
            "a transport-retried refusal is still the same attempt"
        );
        e.on_group_frame(
            g,
            ServerFrame::Error {
                client_id: Some(78),
                code: proto::ErrorCode::UnknownQueue,
            },
        );
        assert_eq!(e.data.groups[g].messages[row].channel_tag_waiting, None);
        assert_eq!(e.data.groups[g].messages[row].status, Status::Queued);

        // A duplicate or late tag confirmation changes nothing once that
        // attempt is over; a confirmation the disk did not take is not used.
        e.data.groups[g].messages[row].channel_tag_waiting = Some(78);
        e.on_group_frame(g, ServerFrame::Accepted { client_id: 78 });
        assert!(e.data.groups[g].messages[row].channel_tag_ready);
        e.on_group_frame(g, ServerFrame::Accepted { client_id: 78 });
        assert_eq!(e.data.groups[g].messages[row].status, Status::Queued);
        e.data.groups[g].messages[row].channel_tag_ready = false;
        e.data.groups[g].messages[row].channel_tag_waiting = Some(79);
        e.broken_disk = true;
        e.on_group_frame(g, ServerFrame::Accepted { client_id: 79 });
        e.broken_disk = false;
        assert!(!e.data.groups[g].messages[row].channel_tag_ready);
        assert_eq!(e.data.groups[g].messages[row].status, Status::Queued);

        e.data.groups[g].messages[row].status = Status::Sending(88);
        e.on_group_frame(g, ServerFrame::Accepted { client_id: 88 });
        assert_eq!(e.data.groups[g].messages[row].status, Status::Sent);

        e.data.groups[g].messages[row].status = Status::Sending(89);
        let mut general = Msg::default();
        general.mine = true;
        general.text = "general".into();
        general.at = now();
        general.status = Status::Sending(90);
        general.id = Some(81);
        general.channel = proto::GENERAL_CHANNEL;
        e.data.groups[g].messages.push(general);
        e.stop_group_writes(g, false);
        assert!(matches!(
            e.data.groups[g].messages[row].status,
            Status::Failed(_)
        ));
        assert!(matches!(
            e.data.groups[g].messages[1].status,
            Status::Failed(_)
        ));

        let mut waiting = Msg::default();
        waiting.channel_tag_waiting = Some(91);
        waiting.channel_tag_ready = true;
        let json = serde_json::to_string(&waiting).unwrap();
        waiting = serde_json::from_str(&json).unwrap();
        assert_eq!(waiting.channel_tag_waiting, None);
        assert!(!waiting.channel_tag_ready);
        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_started_file_repeat_tags_before_the_next_chunk_after_a_move() {
        let (mut e, dir) = offline("file-move-tag");
        let (g, main, ..) = channel_group(&mut e);
        let dev = [1; 16];
        hear_channels(&mut e, g, main, 1, vec![channel(1, "dev")]);
        let link = fake_group_link(&mut e, g);
        let bytes = vec![7; proto::FILE_CHUNK * 2];
        e.send_group_file_in_channel(g, dev, "two.bin", bytes)
            .unwrap();
        let row = 0;
        let first_tag = e.data.groups[g].messages[row].channel_tag_waiting.unwrap();
        assert_eq!(
            e.data.groups[g].messages[row].file.as_ref().unwrap().done,
            0
        );

        e.chunk_budget.0 = 1.0;
        e.on_group_frame(
            g,
            ServerFrame::Accepted {
                client_id: first_tag,
            },
        );
        {
            let msg = &e.data.groups[g].messages[row];
            let file = msg.file.as_ref().unwrap();
            assert_eq!(file.done, 1, "the budget stops the file mid-transfer");
            assert_eq!(msg.status, Status::Queued);
            assert!(
                msg.channel_tag_ready,
                "one accepted tag covers the whole file in this queue"
            );
        }

        e.stop_group_writes(g, false);
        assert!(!e.data.groups[g].messages[row].channel_tag_ready);
        e.data.groups[g].messages[row].channel_tag_ready = true;
        e.data.groups[g].messages[row].channel_tag_waiting = Some(first_tag + 10);
        e.on_relay((link.clone(), Event::Disconnected));
        assert!(!e.data.groups[g].messages[row].channel_tag_ready);
        assert_eq!(e.data.groups[g].messages[row].channel_tag_waiting, None);
        e.on_relay((link, Event::Connected));
        e.on_group_frame(
            g,
            ServerFrame::KeyCount {
                recv_id: [8; 16],
                one_time_left: u32::MAX,
                fallback_used: false,
            },
        );
        assert!(e.group_access(g));
        e.send_group_chunks();
        {
            let msg = &e.data.groups[g].messages[row];
            let file = msg.file.as_ref().unwrap();
            assert_eq!(
                file.done, 1,
                "the next chunk waits for a fresh tag in the new queue"
            );
            assert!(msg.channel_tag_waiting.is_some());
            assert!(!msg.channel_tag_ready);
        }

        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn early_group_frames_follow_the_channel_pair_bounds() {
        let mut early = Vec::new();
        for _ in 0..MAX_EARLY_FRAMES {
            assert!(early_fits(&early, 512));
            early.push(vec![0; 512]);
        }
        assert!(!early_fits(&early, 1), "100 frames are the hard cap");
        // 100 small frames of 512 bytes are exactly the 50 KiB byte cap; in
        // pairs, twice the 25 pairs the old 50-frame buffer could hold.
        assert_eq!(early.iter().map(Vec::len).sum::<usize>(), MAX_EARLY_BYTES);

        let mut large = Vec::new();
        // 49 smallest possible large frames already leave less than 1 KiB of
        // the hard byte total; the separate count of 50 can never be exceeded.
        for _ in 0..(MAX_EARLY_LARGE - 1) {
            assert!(early_fits(&large, EARLY_LARGE_BYTES + 1));
            large.push(vec![0; EARLY_LARGE_BYTES + 1]);
        }
        assert!(!early_fits(&large, EARLY_LARGE_BYTES + 1));
        assert!(
            early_fits(&large, 1),
            "the large-frame total does not block small ones"
        );

        let packed = vec![vec![0; EARLY_LARGE_BYTES]; MAX_EARLY_BYTES / EARLY_LARGE_BYTES];
        assert!(!early_fits(&packed, 1), "the byte total is a hard cap");
    }

    #[tokio::test]
    async fn a_write_ban_spends_an_already_heard_tag_but_takes_no_new_one() {
        let (mut e, dir) = offline("muted-tags");
        let (g, main, helper, ..) = channel_group(&mut e);
        let dev = [1; 16];
        hear_channels(&mut e, g, main, 1, vec![channel(1, "dev")]);
        e.group_body(
            g,
            helper,
            Body::ChannelOf {
                channel: dev,
                target: proto::ChannelTarget::Message(95),
            },
        );
        assert_eq!(e.data.groups[g].pending_channel_tags.len(), 1);
        e.data.groups[g].mutes.push(data::MuteWrite {
            member: helper,
            by: main,
            list_no: 1,
            at: now(),
            until: Some(now() + 600),
        });
        e.group_body(g, helper, text_body(95, None, "hidden"));
        assert!(e.data.groups[g].pending_channel_tags.is_empty());
        assert!(!e.data.groups[g].messages.iter().any(|m| m.id == Some(95)));

        // The ban is member-wide on send too: a linked device cannot escape
        // it with its own device key, in a channel or in `#general`.
        let own_primary = [77; 32];
        e.data.primary = Some(proto::Identity {
            ed25519: own_primary,
            curve25519: own_primary,
            signature: [0; 64],
        });
        e.data.groups[g].mutes.push(data::MuteWrite {
            member: own_primary,
            by: main,
            list_no: 1,
            at: now(),
            until: Some(now() + 600),
        });
        assert!(e.group_own_muted_until(g).is_some());
        assert!(e.send_group_in_channel(g, dev, "blocked").is_err());
        assert!(e.send_group(g, "blocked").is_err());
        assert!(
            e.send_group_file_in_channel(g, dev, "blocked.bin", vec![1])
                .is_err()
        );

        e.group_body(
            g,
            helper,
            Body::ChannelOf {
                channel: dev,
                target: proto::ChannelTarget::Message(96),
            },
        );
        assert!(e.data.groups[g].pending_channel_tags.is_empty());
        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_write_ban_stops_chunks_of_an_already_started_file() {
        let (mut e, dir) = offline("muted-file");
        let (g, main, ..) = channel_group(&mut e);
        let dev = [1; 16];
        hear_channels(&mut e, g, main, 1, vec![channel(1, "dev")]);
        fake_group_link(&mut e, g);
        let bytes = vec![7; proto::FILE_CHUNK * 2];
        e.send_group_file_in_channel(g, dev, "two.bin", bytes)
            .unwrap();
        let row = 0;
        let tag = e.data.groups[g].messages[row].channel_tag_waiting.unwrap();
        e.chunk_budget.0 = 1.0;
        e.on_group_frame(g, ServerFrame::Accepted { client_id: tag });
        assert_eq!(
            e.data.groups[g].messages[row].file.as_ref().unwrap().done,
            1
        );

        let me = e.me();
        e.data.groups[g].mutes.push(data::MuteWrite {
            member: me,
            by: main,
            list_no: 1,
            at: now(),
            until: Some(now() + 600),
        });
        e.chunk_budget.0 = 10.0;
        e.send_group_chunks();
        let msg = &e.data.groups[g].messages[row];
        assert_eq!(msg.file.as_ref().unwrap().done, 1);
        assert_eq!(msg.status, Status::Queued);
        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn tombstones_and_pins_follow_the_rows_channel_without_moving_it() {
        let (mut e, dir) = offline("tombstone-pin");
        let (g, main, _helper, moderator, ordinary) = channel_group(&mut e);
        let dev = [1; 16];
        hear_channels(&mut e, g, main, 1, vec![channel(1, "dev")]);

        // A verified removal before its target: the late pair still spends its
        // tag, enters wiped in that channel, and stays unread and silent.
        e.group_body(
            g,
            ordinary,
            Body::ChannelOf {
                channel: dev,
                target: proto::ChannelTarget::Message(97),
            },
        );
        e.group_body(
            g,
            moderator,
            Body::ModDelete {
                target: proto::Ref {
                    id: 97,
                    theirs: true,
                },
                author: ordinary,
                list_no: 1,
            },
        );
        e.happened.clear();
        e.group_body(g, ordinary, text_body(97, None, "late"));
        let late = e.data.groups[g]
            .messages
            .iter()
            .find(|m| m.id == Some(97))
            .unwrap();
        assert_eq!(late.channel, dev);
        assert!(late.deleted && late.text.is_empty());
        assert_eq!(late.removed_by, Some(moderator));
        assert_eq!(e.data.groups[g].unread, 0);
        assert!(e.happened.is_empty());
        assert!(e.data.groups[g].pending_channel_tags.is_empty());

        // The one group pin resolves its stable target and carries that row's
        // channel for the jump; deletion removes the jump, never another row.
        e.group_body(
            g,
            main,
            Body::ChannelOf {
                channel: dev,
                target: proto::ChannelTarget::Message(98),
            },
        );
        e.group_body(g, main, text_body(98, None, "pin me"));
        e.group_body(
            g,
            main,
            Body::Pin {
                target: Some(proto::Ref {
                    id: 98,
                    theirs: false,
                }),
                author: Some(main),
                at: now(),
            },
        );
        let pin = e.data.groups[g].pin.unwrap();
        let row = crate::data::pinned_row(&e.data.groups[g].messages, &pin).unwrap();
        assert_eq!(e.data.groups[g].messages[row].channel, dev);
        e.group_body(g, main, Body::Delete { id: 98 });
        assert!(crate::data::pinned_row(&e.data.groups[g].messages, &pin).is_none());
        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn expiry_clearing_and_backup_keep_the_channel_boundaries() {
        let (mut e, dir) = offline("storage");
        let (g, main, helper, ..) = channel_group(&mut e);
        let dev = [1; 16];
        let ops = [2; 16];
        hear_channels(
            &mut e,
            g,
            main,
            1,
            vec![channel(1, "dev"), channel(2, "ops")],
        );
        e.set_channel_mute(g, dev, Some(u64::MAX)).unwrap();
        e.set_channel_mute(g, ops, Some(u64::MAX)).unwrap();
        e.data.groups[g].set_channel_draft(dev, "dev draft".into());
        e.data.groups[g].set_channel_draft(ops, "ops draft".into());
        e.group_body(
            g,
            helper,
            Body::ChannelOf {
                channel: ops,
                target: proto::ChannelTarget::Message(110),
            },
        );
        e.group_body(g, helper, text_body(110, None, "ops history"));
        assert_eq!(e.data.groups[g].channel_unread(&ops), 1);

        // Removal keeps the former draft and mute locally, but a backup keeps
        // mute only for channels active in the confirmed register.
        hear_channels(&mut e, g, main, 2, vec![channel(1, "dev")]);
        assert!(e.data.groups[g].channel_muted(&ops));
        assert_eq!(e.data.groups[g].channel_draft(&ops), "ops draft");
        assert_eq!(e.former_channel_infos(g).unwrap()[0].name, "ops");

        // A disappearing row in a former channel goes with the same timer
        // rules as every other row; reactions tied to it go too.
        e.data.groups[g].set_reaction(110, main, Some(1));
        let row = e.data.groups[g]
            .messages
            .iter()
            .position(|m| m.id == Some(110))
            .unwrap();
        e.data.groups[g].messages[row].expires_at = Some(now());
        e.tick();
        assert!(!e.data.groups[g].messages.iter().any(|m| m.id == Some(110)));
        assert!(e.data.groups[g].reactions.is_empty());
        assert_eq!(e.data.groups[g].channel_unread(&ops), 0);
        assert_eq!(e.data.groups[g].unread, 0);

        // Local clear wipes counters, pending tags and the journal across all
        // channels, while the active register, drafts and unfinished sends stay.
        e.group_body(
            g,
            helper,
            Body::ChannelOf {
                channel: dev,
                target: proto::ChannelTarget::Message(111),
            },
        );
        let mut queued = Msg::default();
        queued.mine = true;
        queued.status = Status::Queued;
        queued.channel = dev;
        queued.text = "unfinished".into();
        e.data.groups[g].messages.push(queued);
        e.clear_group_history(g).unwrap();
        assert_eq!(e.data.groups[g].unread, 0);
        assert!(e.data.groups[g].channel_unread.is_empty());
        assert!(e.data.groups[g].pending_channel_tags.is_empty());
        assert!(e.data.groups[g].modlog.is_empty());
        assert!(e.data.groups[g].channels.is_some());
        assert_eq!(e.data.groups[g].channel_draft(&dev), "dev draft");
        assert!(
            e.data.groups[g]
                .messages
                .iter()
                .any(|m| m.text == "unfinished")
        );

        // A backup rolls back an unconfirmed local write, keeps the confirmed
        // register and active mute, and strips rows, drafts, counters, tags,
        // send marks and the journal.
        e.data.groups[g].channels_sent.push(main);
        e.remember_channel_tag(g, helper, helper, dev, proto::ChannelTarget::Message(112));
        let me = e.me();
        e.data.groups[g].admins[0].admins = vec![me];
        e.set_group_channels(g, vec![channel(1, "dev"), channel(3, "local")])
            .unwrap();
        assert!(e.data.groups[g].channel_known(&[3; 16]));
        let mut backup = e.data.clone();
        backup.strip_conversations();
        let backup_group = &backup.groups[g];
        assert!(backup_group.channels.is_some());
        assert!(backup_group.channels_heard.is_some());
        assert!(!backup_group.channel_known(&[3; 16]));
        assert!(backup_group.channel_known(&dev));
        assert!(backup_group.channels_undo.is_none());
        assert!(backup_group.outbox.is_empty());
        assert!(backup_group.messages.is_empty());
        assert!(backup_group.channel_unread.is_empty());
        assert!(backup_group.channel_drafts.is_empty());
        assert!(backup_group.later.is_empty());
        assert!(backup_group.pending_channel_tags.is_empty());
        assert!(backup_group.channels_sent.is_empty());
        assert!(backup_group.modlog.is_empty());
        assert!(backup_group.channel_muted(&dev));
        assert!(!backup_group.channel_mutes.iter().any(|m| m.channel == ops));
        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn former_channels_without_a_known_name_use_a_short_id() {
        let (mut e, dir) = offline("former-name");
        let (g, ..) = channel_group(&mut e);
        let unknown = [9; 16];
        let mut row = Msg::default();
        row.channel = unknown;
        row.status = Status::Received;
        e.data.groups[g].messages.push(row);
        let former = e.former_channel_infos(g).unwrap();
        assert_eq!(former.len(), 1);
        assert_eq!(former[0].name, "09090909");
        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn channel_and_group_mute_combine_but_mentions_keep_their_exception() {
        let (mut e, dir) = offline("mute-mentions");
        let (g, main, helper, _moderator, ordinary) = channel_group(&mut e);
        let dev = [1; 16];
        hear_channels(&mut e, g, main, 1, vec![channel(1, "dev")]);
        e.set_channel_mute(g, dev, Some(u64::MAX)).unwrap();
        e.broken_disk = true;
        assert!(e.set_channel_mute(g, dev, None).is_err());
        e.broken_disk = false;
        assert!(e.data.groups[g].channel_muted(&dev));
        let tagged = |id| Body::ChannelOf {
            channel: dev,
            target: proto::ChannelTarget::Message(id),
        };
        e.happened.clear();
        e.group_body(g, helper, tagged(120));
        e.group_body(g, helper, text_body(120, None, "quiet"));
        assert!(e.happened.is_empty());
        e.group_body(g, helper, tagged(121));
        e.group_body(g, helper, text_body(121, None, "@me wake"));
        assert_eq!(
            e.happened.len(),
            1,
            "a personal mention passes channel mute"
        );
        e.data.groups[g].muted_until = Some(u64::MAX);
        e.happened.clear();
        e.group_body(g, helper, tagged(122));
        e.group_body(g, helper, text_body(122, None, "quiet again"));
        assert!(e.happened.is_empty());
        e.group_body(g, helper, tagged(123));
        e.group_body(g, helper, text_body(123, None, "@me again"));
        assert_eq!(e.happened.len(), 1, "a personal mention passes both mutes");

        // `@all` keeps its role rule inside a channel too: an admin wakes the
        // group through both mutes, an ordinary member does not.
        e.happened.clear();
        e.group_body(g, main, tagged(124));
        e.group_body(g, main, text_body(124, None, "@all admin"));
        assert_eq!(e.happened.len(), 1);
        e.happened.clear();
        e.group_body(g, ordinary, tagged(125));
        e.group_body(g, ordinary, text_body(125, None, "@all ordinary"));
        assert!(e.happened.is_empty());

        // Do not disturb beats even a personal mention in the channel; the
        // row still becomes unread exactly once.
        e.set_status_enabled(true);
        e.set_my_status(true, None, Some(now() + 60)).unwrap();
        e.happened.clear();
        e.group_body(g, helper, tagged(126));
        e.group_body(g, helper, text_body(126, None, "@me quiet mention"));
        e.quiet_muted(0);
        assert!(e.happened.is_empty());
        e.clear_my_status().unwrap();
        assert_eq!(e.data.groups[g].channel_unread(&dev), 7);
        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn reused_names_do_not_join_former_rows_and_leaving_erases_channel_state() {
        let (mut e, dir) = offline("reuse-leave");
        let (g, main, helper, ..) = channel_group(&mut e);
        let old = [2; 16];
        let new = [3; 16];
        hear_channels(&mut e, g, main, 1, vec![channel(2, "ops")]);
        e.group_body(
            g,
            helper,
            Body::ChannelOf {
                channel: old,
                target: proto::ChannelTarget::Message(140),
            },
        );
        e.group_body(g, helper, text_body(140, None, "old ops"));
        e.data.groups[g].set_channel_draft(old, "old draft".into());
        e.set_channel_mute(g, old, Some(u64::MAX)).unwrap();
        let mut queued = Msg::default();
        queued.mine = true;
        queued.status = Status::Queued;
        queued.id = Some(141);
        queued.channel = old;
        queued.text = "unfinished".into();
        e.data.groups[g].messages.push(queued);

        hear_channels(&mut e, g, main, 2, vec![]);
        assert!(matches!(
            e.data.groups[g]
                .messages
                .iter()
                .find(|m| m.id == Some(141))
                .unwrap()
                .status,
            Status::Failed(_)
        ));

        // A winning list with the same id restores exactly that channel; the
        // rows never copied or renamed themselves.
        hear_channels(&mut e, g, main, 3, vec![channel(2, "ops")]);
        assert!(e.data.groups[g].channel_known(&old));
        assert!(e.former_channel_infos(g).unwrap().is_empty());
        assert_eq!(e.data.groups[g].channel_unread(&old), 1);
        hear_channels(&mut e, g, main, 4, vec![]);

        hear_channels(&mut e, g, main, 5, vec![channel(3, "ops")]);
        assert!(e.data.groups[g].channel_known(&new));
        assert!(!e.data.groups[g].channel_known(&old));
        assert_eq!(e.data.groups[g].channel_draft(&old), "old draft");
        let former = e.former_channel_infos(g).unwrap();
        assert_eq!(former.len(), 1);
        assert_eq!(former[0].id, old);
        assert_eq!(former[0].name, "ops");
        assert_eq!(former[0].unread, 1);
        assert_eq!(
            e.data.groups[g]
                .messages
                .iter()
                .find(|m| m.id == Some(140))
                .unwrap()
                .channel,
            old,
            "the reused name does not move old rows to the new id"
        );

        e.remember_channel_tag(g, helper, helper, new, proto::ChannelTarget::Message(142));
        e.set_channel_mute(g, new, Some(u64::MAX)).unwrap();
        e.leave_group(g).unwrap();
        let group = &e.data.groups[g];
        assert!(group.left);
        assert!(group.channels.is_none() && group.channels_heard.is_none());
        assert!(group.pending_channel_tags.is_empty());
        assert!(group.channel_mutes.is_empty());
        assert_eq!(
            group
                .messages
                .iter()
                .find(|m| m.id == Some(140))
                .unwrap()
                .channel,
            old,
            "read-only history keeps the row's channel id"
        );

        // WIPE leaves no channel state or history behind to restore.
        e.finish_wipe("");
        assert!(!dir.join("state").exists());
        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn poll_event_updates_and_reminders_follow_their_rows_channel() {
        let (mut e, dir) = offline("updates");
        let (g, main, helper, ..) = channel_group(&mut e);
        let dev = [1; 16];
        hear_channels(&mut e, g, main, 1, vec![channel(1, "dev")]);
        let own = e.me();

        // A vote on our poll and an answer to our event notify only when the
        // target row's channel is not muted.
        let mut poll = Msg::default();
        poll.mine = true;
        poll.status = Status::Sent;
        poll.id = Some(150);
        poll.channel = dev;
        poll.text = "lunch?".into();
        poll.poll = Some(data::Poll::new(
            vec!["yes".into(), "no".into()],
            false,
            None,
        ));
        let mut event = Msg::default();
        event.mine = true;
        event.status = Status::Sent;
        event.id = Some(151);
        event.channel = dev;
        event.text = "meet".into();
        event.event = Some(data::Event {
            starts_at: now() + 3600,
            duration: Some(600),
            expires_in: None,
            ..Default::default()
        });
        e.data.groups[g].messages.extend([poll, event]);
        e.set_channel_mute(g, dev, Some(u64::MAX)).unwrap();
        e.happened.clear();
        e.group_body(
            g,
            helper,
            Body::Vote {
                target: proto::Ref {
                    id: 150,
                    theirs: true,
                },
                author: own,
                choices: vec![0],
                seq: 1,
            },
        );
        e.group_body(
            g,
            helper,
            Body::Rsvp {
                target: proto::Ref {
                    id: 151,
                    theirs: true,
                },
                author: own,
                answer: proto::RSVP_GOING,
                seq: 1,
            },
        );
        assert!(e.happened.is_empty());
        e.set_channel_mute(g, dev, None).unwrap();
        e.group_body(
            g,
            helper,
            Body::Vote {
                target: proto::Ref {
                    id: 150,
                    theirs: true,
                },
                author: own,
                choices: vec![1],
                seq: 2,
            },
        );
        e.group_body(
            g,
            helper,
            Body::Rsvp {
                target: proto::Ref {
                    id: 151,
                    theirs: true,
                },
                author: own,
                answer: proto::RSVP_MAYBE,
                seq: 2,
            },
        );
        assert_eq!(e.happened.len(), 2);

        // Someone else's tagged event keeps its channel through a time change;
        // its reminder follows the author's stable target, not a row number.
        e.group_body(
            g,
            helper,
            Body::ChannelOf {
                channel: dev,
                target: proto::ChannelTarget::Event(152),
            },
        );
        e.group_body(g, helper, event_body(152, now() + 3600));
        let row = e.data.groups[g]
            .messages
            .iter()
            .position(|m| m.id == Some(152))
            .unwrap();
        assert_eq!(e.data.groups[g].messages[row].channel, dev);
        e.remind_event(g, row, 900).unwrap();
        let before = e.data.groups[g].later[0].at;
        e.group_body(
            g,
            helper,
            Body::EventChange {
                id: 152,
                seq: 1,
                change: proto::EventUpdate::Time {
                    starts_at: now() + 7200,
                    duration: Some(600),
                },
            },
        );
        assert_eq!(e.data.groups[g].messages[row].channel, dev);
        assert_eq!(e.data.groups[g].later[0].at, before + 3600);
        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn early_channel_pairs_stay_bounded_and_survive_rotation_between_frames() {
        let (mut e, dir) = offline("early-pairs");
        let (g, main, ..) = channel_group(&mut e);
        let gid = e.data.groups[g].id;
        let dev = [1; 16];
        let me = e.me();

        // A full group: us, the main admin's sending device and thirty more
        // sending devices. The first of them is also the admin who wrote the
        // register; no test device exceeds the group size of 32.
        let mut senders: Vec<Client> = (0..31).map(|_| Client::default()).collect();
        let admin = senders[0].identity();
        {
            let group = &mut e.data.groups[g];
            let roster = group.roster.as_mut().unwrap();
            roster
                .members
                .retain(|m| m.ed25519 == main || m.ed25519 == me);
            for member in &mut roster.members {
                if member.ed25519 == main {
                    member.ed25519 = admin.ed25519;
                    member.curve25519 = admin.curve25519;
                }
            }
            roster.admin = admin.ed25519;
            group.admins[0].signer = admin.ed25519;
            for key in &mut group.admins[0].admins {
                if *key == main {
                    *key = admin.ed25519;
                }
            }
            group.moderators[0].signer = admin.ed25519;
            for (n, sender) in senders.iter().enumerate().skip(1) {
                let identity = sender.identity();
                roster.members.push(proto::RosterMember {
                    ed25519: identity.ed25519,
                    curve25519: identity.curve25519,
                    nickname: format!("sender{n}"),
                    reader: [(n + 1) as u8; 16],
                });
            }
            assert_eq!(roster.members.len(), 32);
        }
        hear_channels(&mut e, g, admin.ed25519, 1, vec![channel(1, "dev")]);
        e.core().group_start(gid, now()).unwrap();

        for sender in &mut senders {
            sender.group_start(gid, now()).unwrap();
        }
        let sender_ids: Vec<_> = senders.iter().map(|s| s.identity().ed25519).collect();
        let keys1: Vec<Vec<u8>> = senders
            .iter_mut()
            .map(|sender| sender.group_key(&gid).unwrap().to_vec())
            .collect();
        let tag = |id| Body::ChannelOf {
            channel: dev,
            target: proto::ChannelTarget::Message(id),
        };
        let text = |id| Body::Message {
            id,
            sent_at: now(),
            expires_in: None,
            reply_to: None,
            text: if id == 1 {
                "@me pair 1".into()
            } else {
                format!("pair {id}")
            },
        };
        let sender_count = senders.len();
        let sender_of = |id: u64| {
            if id == 39 {
                0
            } else {
                (id as usize - 1) % sender_count
            }
        };
        let mut wire = Vec::new();
        // Fifty pairs spread over the full group. Pair 39 rotates its sender's
        // session between the tag and the content. Ids repeat across members,
        // as they may; the pair key still includes the sending device.
        let mut key2 = None;
        for id in 1..=50u64 {
            let sender = sender_of(id);
            wire.push(senders[sender].group_encrypt(gid, tag(id)).unwrap());
            if id == 39 {
                key2 = Some(senders[0].group_start(gid, now()).unwrap().to_vec());
            }
            wire.push(senders[sender].group_encrypt(gid, text(id)).unwrap());
        }
        let key2 = key2.unwrap();
        assert_eq!(wire.len(), 100);
        assert!(wire.iter().all(|frame| frame.len() == wire[0].len()));
        let generated_bytes: usize = wire.iter().map(Vec::len).sum();

        let mut early = Vec::new();
        for frame in wire {
            if early_fits(&early, frame.len()) {
                early.push(frame);
            }
        }
        let bytes: usize = early.iter().map(Vec::len).sum();
        assert!(bytes <= MAX_EARLY_BYTES);
        assert_eq!(early.len(), 78, "the byte cap admits 39 smallest pairs");
        e.data.groups[g].early = early;

        // The mixed batch is quiet row by row in a muted channel; only the
        // one personal mention may alert, while every row counts unread once.
        e.set_channel_mute(g, dev, Some(u64::MAX)).unwrap();
        e.happened.clear();

        // Keys arriving one device at a time repeatedly re-scan what is still
        // early. Measure that worst ordering without making wall time a gate.
        let replay_started = Instant::now();
        for (sender, key) in sender_ids.iter().zip(keys1.iter()).rev() {
            e.group_key_from(
                *sender,
                Body::GroupKey {
                    group: gid,
                    key: proto::SecretBytes(key.clone()),
                },
            );
        }
        e.group_key_from(
            sender_ids[0],
            Body::GroupKey {
                group: gid,
                key: proto::SecretBytes(key2),
            },
        );
        let replay = replay_started.elapsed();
        eprintln!(
            "32-device channel burst: {generated_bytes} bytes in 100 generated frames, \
             {bytes} bytes in 78 bounded early frames, key replay in {replay:?}"
        );

        assert_eq!(e.data.groups[g].early.len(), 0);
        assert!(e.data.groups[g].pending_channel_tags.is_empty());
        for id in 1..=39u64 {
            let author = sender_ids[sender_of(id)];
            let row = e.data.groups[g]
                .messages
                .iter()
                .find(|m| m.id == Some(id) && m.author == Some(author))
                .unwrap();
            assert_eq!(row.channel, dev);
        }
        for id in 40..=50u64 {
            let author = sender_ids[sender_of(id)];
            assert!(
                !e.data.groups[g]
                    .messages
                    .iter()
                    .any(|m| m.id == Some(id) && m.author == Some(author))
            );
        }
        let authors: std::collections::BTreeSet<_> = e.data.groups[g]
            .messages
            .iter()
            .filter(|m| m.channel == dev && m.id.is_some())
            .filter_map(|m| m.author)
            .collect();
        assert_eq!(
            authors.len(),
            31,
            "the burst really came across the full group"
        );
        assert_eq!(
            e.data.groups[g]
                .messages
                .iter()
                .filter(|m| m.channel == dev && m.id.is_some())
                .count(),
            39,
            "memory stays bounded instead of promising the whole 50-pair burst"
        );
        assert_eq!(e.data.groups[g].channel_unread(&dev), 39);
        let gid = e.data.groups[g].id;
        assert_eq!(
            e.happened
                .iter()
                .filter(|h| matches!(h, Happened::GroupAlert { group, .. } if *group == gid))
                .count(),
            1,
            "only the one mention in the muted pre-key batch alerts"
        );
        drop(e);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[tokio::test]
    async fn a_held_later_send_stays_on_disk() {
        let (mut e, dir) = offline("audit-held");
        let (g, main, ..) = channel_group(&mut e);
        hear_channels(&mut e, g, main, 1, vec![channel(1, "dev")]);
        e.send_group_later_in_channel(g, [1; 16], "keep me", now() + 3600)
            .unwrap();
        e.send_group_later(g, "send me", now() + 3700).unwrap();
        hear_channels(&mut e, g, main, 2, vec![]);
        e.data.groups[g].later[0].at = now() - 2;
        e.data.groups[g].later[1].at = now() - 1;
        assert!(e.persist());
        e.send_due();
        assert_eq!(e.data.groups[g].later[0].text, "keep me");
        assert!(
            e.data.groups[g]
                .messages
                .iter()
                .any(|m| m.text == "send me")
        );
        let Unlocked::Open(reloaded) =
            Engine::unlock(&dir.join("state"), b"correct horse battery staple violin").unwrap()
        else {
            panic!()
        };
        assert_eq!(
            reloaded.data.groups[g].later.len(),
            1,
            "held text missing from disk"
        );
    }
    #[tokio::test]
    async fn a_failed_save_does_not_skip_a_file_chunk() {
        let (mut e, _) = offline("audit-file");
        let (g, ..) = channel_group(&mut e);
        e.send_group_file(g, "one.bin", vec![3; 2 * proto::FILE_CHUNK])
            .unwrap();
        let link = fake_group_link(&mut e, g);
        e.chunk_budget.0 = 1.0;
        e.broken_disk = true;
        e.send_group_chunks();
        e.broken_disk = false;
        assert_eq!(e.links[&link].relay.unanswered(), 0);
        let m = &e.data.groups[g].messages[0];
        assert_eq!(m.file.as_ref().unwrap().done, 0, "nothing went out");
        assert_eq!(m.status, Status::Queued);
        e.chunk_budget.0 = 1.0;
        e.send_group_chunks();
        let m = &e.data.groups[g].messages[0];
        if let Status::Sending(client_id) = m.status {
            e.on_group_frame(g, ServerFrame::Accepted { client_id });
        }
        assert_ne!(
            e.data.groups[g].messages[0].status,
            Status::Sent,
            "two chunks required"
        );
    }
    #[tokio::test]
    async fn channel_tags_wait_for_their_content() {
        let (mut e, _) = offline("audit-batch");
        let (g, main, helper, ..) = channel_group(&mut e);
        hear_channels(&mut e, g, main, 1, vec![channel(1, "dev")]);
        e.memory_only = true;
        let ids: Vec<_> = (0..51)
            .map(|_| {
                e.send_group_with_channel(g, "sample", None, [1; 16])
                    .unwrap()
            })
            .collect();
        let link = fake_group_link(&mut e, g);
        e.flush_group(g);
        let tags = e.data.groups[g]
            .messages
            .iter()
            .filter_map(|m| m.channel_tag_waiting)
            .collect::<Vec<_>>();
        assert_eq!(e.links[&link].relay.unanswered(), tags.len());
        let (mut dst, _) = offline("audit-dst");
        let (j, ..) = channel_group(&mut dst);
        hear_channels(&mut dst, j, main, 1, vec![channel(1, "dev")]);
        for id in ids.iter().take(tags.len()) {
            dst.group_body(
                j,
                helper,
                Body::ChannelOf {
                    channel: [1; 16],
                    target: proto::ChannelTarget::Message(*id),
                },
            );
        }
        e.on_group_frame(g, ServerFrame::Accepted { client_id: tags[0] });
        let Status::Sending(content) = e.data.groups[g].messages[0].status else {
            panic!()
        };
        assert!(content > *tags.last().unwrap());
        dst.group_body(j, helper, text_body(ids[0], None, "sample"));
        assert_eq!(
            dst.data.groups[j].messages[0].channel, [1; 16],
            "first message lost channel"
        );
    }
    #[tokio::test]
    async fn held_messages_go_when_the_own_mute_ends() {
        let (mut e, _) = offline("audit-unmute");
        let (g, main, ..) = channel_group(&mut e);
        e.send_group(g, "queued before mute").unwrap();
        let link = fake_group_link(&mut e, g);
        let member = e.identity_key();
        e.data.groups[g].mutes.push(data::MuteWrite {
            member,
            by: main,
            list_no: 1,
            at: now() - 3598,
            until: Some(now() + 2),
        });
        e.flush_group(g);
        assert_eq!(e.links[&link].relay.unanswered(), 0);
        e.data.groups[g].mutes[0].until = Some(now() - 1);
        for _ in 0..3 {
            e.tick();
        }
        assert_eq!(e.group_own_muted_until(g), None);
        let after = e.data.groups[g].messages[0].status.clone();
        e.flush_group(g);
        assert!(matches!(
            e.data.groups[g].messages[0].status,
            Status::Sending(_)
        ));
        assert_ne!(after, Status::Queued, "timers alone left the message stuck");
    }
}
