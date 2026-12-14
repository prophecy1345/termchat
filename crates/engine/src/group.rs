//! Small private groups (ADR-027): the group queue and its readers on the
//! admin's relay, Megolm sessions shared over Olm, a roster the admin signs.
//! A child of `engine`, for its private state.

use super::*;
use crate::data::{
    Ballot, Event as EventData, EventAnswer, EventView, FileMsg, Group, GroupInvite, GroupMoving,
    ModLogEvent, ModLogRow, ModTombstone, MuteWrite, Poll, PollOption, PollView, Rsvp, Unconfirmed,
};
use std::sync::atomic::Ordering;
use termchat_core::proto::{
    AdminList, Envelope, EventUpdate, GroupId, ModeratorList, OLM_TYPE_MEGOLM, ReaderGrant, Ref,
    Roster, RosterMember, SecretBytes,
};
use termchat_core::{check_admin_change, verify_moderators};
use zeroize::Zeroizing;

/// Group messages kept while their sender's key is on its way.
const MAX_EARLY: usize = 50;
/// Keys from members a roster has not named yet; a group has at most 32.
const MAX_PENDING_KEYS: usize = 32;
/// ADR-073: one key share per device and group after a restart, an hour apart.
const RESHARE_EVERY: Duration = Duration::from_secs(3600);
/// The `Understands` level that knows groups (ADR-027).
const GROUPS_LEVEL: u16 = 2;
const MOVE_RETRY: Duration = Duration::from_secs(30);
/// ADR-042, amendment 3: the longest an old queue outlives a move, seconds.
const RETIRE_AFTER: u64 = 24 * 3600;

const GROUP_ACCESS_LOST: &str = "this device is not in the group";
const TOO_MANY_DEVICES: &str = "a group holds at most 32 devices; one could not join";
const RELAY_BUSY: &str =
    "the relay is busy and could not add them to the group; invite them again later";
const ON_ITS_WAY: &str = "the last change to the group is on its way; try again in a moment";
pub(super) const FULL: &str = "a group holds at most 32 devices, linked ones included";
/// ADR-078: a goodbye can still arrive while the old queue lives (a day,
/// ADR-042 amendment 3); an hour past that the wait is pointless.
pub(super) const EVICT_WINDOW: u64 = 25 * 3600;
const CUT_OFF: &str = "the relay no longer knows your place in this group: an admin may have cut you off; ask the main admin";
const GROUP_SAVE_FAILED: &str = "could not save the group message before sending";
const GROUP_ENCRYPT_FAILED: &str = "could not encrypt the group message";
const CHANNEL_UNAVAILABLE: &str = "the channel is no longer available";

/// ADR-065: the rows one settled roster adds, role rows first. The caller
/// has already verified the roster and every list; this function only diffs
/// state and never trusts names or message ids.
fn settled_modlog_events(
    before: &Roster,
    before_admins: &[Ed25519Key],
    after: &Roster,
    lists: &[AdminList],
) -> Vec<ModLogEvent> {
    let mut events = Vec::new();
    let mut covered_departures = Vec::new();
    let mut old = before_admins.to_vec();
    let mut chain: Vec<AdminList> = lists
        .iter()
        .filter(|l| l.no > before.no && l.no <= after.no)
        .cloned()
        .collect();
    chain.sort_by_key(|l| l.no);
    for list in chain {
        let new = list.admins.clone();
        if old == new {
            continue;
        }
        let handed = old.first() != new.first();
        // Gone from `after` proves a goodbye at this list only when `after` is
        // this list's roster; an older one may be followed by a removal we
        // skipped (audit 2026-12-07, finding 6).
        let gone_here =
            |k: &Ed25519Key| list.no == after.no && !after.members.iter().any(|m| m.ed25519 == *k);
        if handed {
            match (old.first(), new.first()) {
                (Some(was), Some(main)) if *was == list.signer => {
                    let left_group = gone_here(was);
                    events.push(ModLogEvent::AdminHandedOver {
                        by: *was,
                        successor: *main,
                        left_group,
                        roster: list.no,
                    });
                    if left_group {
                        covered_departures.push(*was);
                    }
                }
                (Some(was), Some(main)) if list.resign.is_some() => {
                    events.push(ModLogEvent::MainAdminSucceeded {
                        previous: *was,
                        successor: *main,
                        roster: list.no,
                    });
                    if gone_here(was) {
                        covered_departures.push(*was);
                    }
                }
                _ => {}
            }
        }
        let mut removed: Vec<Ed25519Key> =
            old.iter().filter(|k| !new.contains(k)).copied().collect();
        removed.sort_unstable();
        for key in removed {
            if handed && old.first() == Some(&key) {
                continue;
            }
            if key == list.signer {
                events.push(ModLogEvent::AdminSteppedDown {
                    member: key,
                    roster: list.no,
                });
            } else if old.first() != Some(&key) {
                events.push(ModLogEvent::AdminRemoved {
                    by: list.signer,
                    member: key,
                    roster: list.no,
                });
            }
        }
        for key in new.iter().skip(1).filter(|k| !old.contains(k)) {
            events.push(ModLogEvent::AdminMade {
                by: list.signer,
                member: *key,
                roster: list.no,
            });
        }
        old = new;
    }

    let gap = after.no > before.no.saturating_add(1);
    let actor = (!gap).then_some(after.admin);
    let mut removed: Vec<Ed25519Key> = before
        .members
        .iter()
        .map(|m| m.ed25519)
        .filter(|k| !after.members.iter().any(|m| m.ed25519 == *k))
        .collect();
    removed.sort_unstable();
    for member in removed {
        if covered_departures.contains(&member) {
            continue;
        }
        if member == after.admin {
            events.push(ModLogEvent::Left {
                member,
                roster: Some(after.no),
            });
        } else {
            events.push(ModLogEvent::Removed {
                by: actor,
                member,
                roster: Some(after.no),
            });
        }
    }
    let mut added: Vec<Ed25519Key> = after
        .members
        .iter()
        .map(|m| m.ed25519)
        .filter(|k| !before.members.iter().any(|m| m.ed25519 == *k))
        .collect();
    added.sort_unstable();
    for member in added {
        events.push(ModLogEvent::Added {
            by: actor,
            member,
            roster: after.no,
        });
    }
    events
}

fn poll_open(msg: &Msg, at: u64) -> bool {
    msg.poll.as_ref().is_some_and(|poll| !poll.closed)
        && matches!(msg.status, Status::Sent | Status::Received)
        && msg.expires_at.is_none_or(|expiry| at < expiry)
}

fn event_open(msg: &Msg, at: u64) -> bool {
    msg.event.as_ref().is_some_and(|event| !event.cancelled)
        && matches!(msg.status, Status::Sent | Status::Received)
        && msg.expires_at.is_none_or(|expiry| at < expiry)
}

fn event_time_ok(starts_at: u64, at: u64) -> bool {
    starts_at.saturating_add(proto::EVENT_MAX_PAST_SECS) >= at
        && starts_at <= at.saturating_add(proto::EVENT_MAX_AHEAD_SECS)
}

fn later_matches_event(
    l: &crate::data::Later,
    id: u64,
    mine: bool,
    author: Option<Ed25519Key>,
) -> bool {
    l.remind
        && l.event_offset.is_some()
        && l.of == Some(id)
        && if l.author_mine {
            mine
        } else {
            l.author == author
        }
}

fn event_reminder_target(messages: &[Msg], l: &crate::data::Later, at: u64) -> bool {
    let Some(id) = l.of else {
        return false;
    };
    messages.iter().any(|m| {
        m.id == Some(id)
            && !m.deleted
            && later_matches_event(l, id, m.mine, m.author)
            && m.expires_at.is_none_or(|expiry| at < expiry)
            && m.event.as_ref().is_some_and(|event| !event.cancelled)
    })
}

pub(crate) fn prune_event_reminders(group: &mut Group, at: u64) {
    let messages = &group.messages;
    group
        .later
        .retain(|l| l.event_offset.is_none() || l.rung || event_reminder_target(messages, l, at));
}

impl Group {
    /// After rows went (expiry, delete here, clear history): what pointed at
    /// them goes too, reactions, channel unread, votes and event reminders.
    pub(crate) fn prune_dropped(&mut self, own: Ed25519Key, now: u64) {
        let ids: BTreeSet<u64> = self.messages.iter().filter_map(|m| m.id).collect();
        self.reactions.retain(|(id, _, _)| ids.contains(id));
        self.prune_unknown_channel_unread();
        self.prune_poll_outbox(own, now);
        prune_event_reminders(self, now);
    }
}

#[derive(Debug)]
pub enum GroupScriptError {
    State(String),
    Refused(String),
}

impl GroupScriptError {
    pub(crate) fn message(self) -> String {
        match self {
            Self::State(why) | Self::Refused(why) => why,
        }
    }
}

/// The link that carries a group's queue: its own, like a contact's.
pub(super) fn link_who(id: &GroupId) -> Ed25519Key {
    let mut who = [0xff; 32];
    who[..16].copy_from_slice(id);
    who
}

impl Engine {
    pub fn group_index(&self, id: &GroupId) -> Option<usize> {
        self.data.groups.iter().position(|g| g.id == *id)
    }

    /// A locally accepted reader grant and membership of this identity.
    pub fn group_access(&self, g: usize) -> bool {
        let Some(group) = self.data.groups.get(g) else {
            return false;
        };
        self.group_locally_joined(g)
            && (self.is_primary() || self.lists(&self.me()))
            && group.reader.is_some()
            && group
                .members()
                .iter()
                .any(|m| m.ed25519 == self.identity_key())
    }

    /// Readers group `g` can still take: the relay holds 32, one per device
    /// (ADR-028, point 6), counting those invited and asked for.
    pub(super) fn reader_room(&self, g: usize) -> usize {
        let group = &self.data.groups[g];
        let used = group.devices().len() + group.invited.len() + group.asking.len();
        proto::MAX_GROUP_MEMBERS.saturating_sub(used)
    }

    fn group_locally_joined(&self, g: usize) -> bool {
        !self.gone && !self.removed() && !self.data.groups[g].left
    }

    pub(super) fn group_moving(&self, g: usize) -> bool {
        let group = &self.data.groups[g];
        group.moving.is_some() || group.waiting_for_move
    }

    pub(super) fn stop_group_writes(&mut self, g: usize, leaving: bool) {
        let group = &mut self.data.groups[g];
        group.poll_outbox_id = None;
        if let Some(session) = self.group_writes.remove(&group.id) {
            session.store(false, Ordering::Release);
        }
        for m in &mut group.messages {
            if matches!(m.status, Status::Sending(_)) || (leaving && m.status == Status::Queued) {
                m.status = Status::Failed(
                    if leaving {
                        GROUP_ACCESS_LOST
                    } else {
                        "the group moved before confirmation"
                    }
                    .into(),
                );
            }
        }
        if leaving {
            group.outbox.clear();
        }
    }

    fn wait_for_group_move(&mut self, g: usize) {
        self.stop_group_writes(g, false);
        self.data.groups[g].waiting_for_move = true;
    }

    fn retry_group_move_later(&mut self, g: usize) {
        self.group_move_retries
            .entry(self.data.groups[g].id)
            .or_insert_with(|| Instant::now() + MOVE_RETRY);
    }

    pub(super) fn retry_group_moves(&mut self) {
        let now = Instant::now();
        let mut due = Vec::new();
        self.group_move_retries.retain(|id, at| {
            if *at > now {
                return true;
            }
            due.push(*id);
            false
        });
        for id in due {
            if let Some(g) = self.group_index(&id)
                && self.group_locally_joined(g)
                && self.data.groups[g].moving.is_some()
            {
                self.group_connected(g);
            }
        }
    }

    pub(super) fn group_of_link(&self, link: &Link) -> Option<usize> {
        self.data
            .groups
            .iter()
            .position(|g| link_who(&g.id) == link.who && same_url(&g.relay_url, &link.relay))
    }

    /// The links groups need, for `start_links`.
    pub(super) fn group_links(&self) -> Vec<(Link, Option<String>)> {
        if self.removed() {
            return Vec::new();
        }
        self.data
            .groups
            .iter()
            // A group we left keeps its link until its goodbye is out.
            .filter(|g| !g.left || !g.outbox.is_empty())
            .map(|g| {
                let link = Link {
                    who: link_who(&g.id),
                    relay: g.relay_url.clone(),
                };
                (link, g.onion_url.clone())
            })
            .collect()
    }

    pub(super) fn group_send(&self, g: usize, frame: ClientFrame) -> bool {
        self.group_send_scoped(g, frame, None)
    }

    fn group_send_scoped(
        &self,
        g: usize,
        frame: ClientFrame,
        session: Option<Arc<AtomicBool>>,
    ) -> bool {
        let group = &self.data.groups[g];
        let link = Link {
            who: link_who(&group.id),
            relay: group.relay_url.clone(),
        };
        match self.links.get(&link) {
            Some(l) if l.connected => l.relay.send_scoped(frame, session).is_ok(),
            _ => false,
        }
    }

    fn group_send_ciphertext(&mut self, g: usize, frame: ClientFrame) -> bool {
        let id = self.data.groups[g].id;
        let session = self
            .group_writes
            .entry(id)
            .or_insert_with(|| Arc::new(AtomicBool::new(true)))
            .clone();
        self.group_send_scoped(g, frame, Some(session))
    }

    /// Reads our reader of group `g`, and asks the relay to wake us for it
    /// when a push endpoint is set (ADR-012): a reader is a queue like any.
    fn subscribe_group(&mut self, g: usize) {
        let group = &self.data.groups[g];
        let Some(r) = group.reader.clone() else {
            return;
        };
        // Until the relay's key count says the backlog is out.
        self.group_read.remove(&group.id);
        self.group_subscribing.insert(group.id);
        let group = &self.data.groups[g];
        let push = group.push.clone();
        self.group_send(
            g,
            ClientFrame::Subscribe {
                recv_id: r.recv_id,
                token: r.token,
            },
        );
        if push.is_some() {
            self.group_send(
                g,
                ClientFrame::SetPush {
                    recv_id: r.recv_id,
                    token: r.token,
                    endpoint: push,
                },
            );
        }
    }

    /// The UnifiedPush endpoint for group `id`'s reader, or none (ADR-012).
    pub fn set_group_push(&mut self, id: &GroupId, endpoint: Option<String>) {
        let Some(g) = self.data.groups.iter().position(|g| g.id == *id) else {
            return;
        };
        self.data.groups[g].push = endpoint.clone();
        self.persist();
        if let Some(r) = self.data.groups[g].reader.clone() {
            self.group_send(
                g,
                ClientFrame::SetPush {
                    recv_id: r.recv_id,
                    token: r.token,
                    endpoint,
                },
            );
        }
    }

    /// A push for group `id`: its link checks itself.
    pub fn woken_group(&self, id: &GroupId) {
        let Some(group) = self.data.groups.iter().find(|g| g.id == *id) else {
            return;
        };
        let link = Link {
            who: link_who(&group.id),
            relay: group.relay_url.clone(),
        };
        if let Some(l) = self.links.get(&link) {
            l.relay.check();
            if self.data.hurry_open {
                l.relay.hurry();
            }
        }
    }

    /// Group `g`'s link, if it runs.
    pub(super) fn group_live(&self, g: usize) -> Option<&super::Live> {
        let group = &self.data.groups[g];
        self.links.get(&Link {
            who: link_who(&group.id),
            relay: group.relay_url.clone(),
        })
    }

    /// ADR-038: group `g`'s link has not reached the relay yet.
    pub fn group_connecting(&self, g: usize) -> bool {
        self.group_live(g).is_some_and(|l| !l.connected)
    }

    /// A new group with us as its admin and only member, on our relay.
    pub fn create_group(&mut self, name: &str) -> Result<usize, String> {
        // ADR-028: the admin's token lives on the main device.
        if !self.is_primary() {
            return Err("create groups on your main device".into());
        }
        let name = name.trim();
        proto::check_group_name(name)
            .map_err(|_| "a group name is 1 to 64 bytes, no control characters")?;
        let mut id = [0; 16];
        getrandom::fill(&mut id).map_err(|e| e.to_string())?;
        let me = self.me();
        self.core()
            .group_start(id, now())
            .map_err(|e| e.to_string())?;
        self.data.groups.push(Group {
            id,
            roster: Some(Roster {
                group: id,
                no: 0,
                admin: me,
                name: name.to_string(),
                members: Vec::new(),
                expires_in: None,
                signature: [0; 64],
            }),
            relay_url: self.home(),
            onion_url: self.data.onion_url.clone(),
            asking: vec![me],
            next_client_id: getrandom::u64().unwrap_or(0) >> 2,
            ..Default::default()
        });
        self.persist();
        self.sync_links()?;
        Ok(self.data.groups.len() - 1)
    }

    /// The admin asks contact `i` into group `g` (ADR-027): a reader first,
    /// the invite once the relay made it.
    /// Contacts the admin of group `g` could invite: main identity, accepted,
    /// not in the group yet. Older apps stay listed; inviting says why not.
    pub fn invitable(&self, g: usize) -> Vec<usize> {
        let Some(group) = self.data.groups.get(g) else {
            return Vec::new();
        };
        (0..self.data.contacts.len())
            .filter(|&i| {
                let c = &self.data.contacts[i];
                // Our own devices join by themselves (ADR-028), never by invite.
                !c.own
                    && !c.notes
                    && !c.ai
                    && c.profile.is_none()
                    && !c.left
                    && !c.blocked
                    && !self.is_request(&c.key)
                    && !group.members().iter().any(|m| m.ed25519 == c.key)
            })
            .collect()
    }

    pub fn invite_to_group(&mut self, g: usize, i: usize) -> Result<(), String> {
        if self.data.contacts.get(i).is_some_and(|c| c.own) {
            return Err("your own devices join your groups by themselves".into());
        }
        if self.data.contacts.get(i).is_some_and(|c| c.notes || c.ai) {
            return Err("not a person".into());
        }
        let c = self.writable(i)?;
        if c.profile.is_some() {
            return Err("groups use your main identity; this contact knows another".into());
        }
        // 0: nothing heard yet, as from someone whose request we just took;
        // their level comes with their first answer.
        let unheard = c.understands == 0;
        if !unheard && c.understands < GROUPS_LEVEL {
            return Err("their app is older; groups come after they update".into());
        }
        let key = c.key;
        let level = c.understands;
        let group = &self.data.groups[g];
        if !group.is_admin() {
            return Err("only the group's admins add members".into());
        }
        // ADR-042, section 7: a group with helpers takes only apps that read them.
        if !unheard && !group.admins.is_empty() && level < proto::ADMINS_LEVEL {
            return Err("their app is older; this group comes after they update".into());
        }
        if group.moving.is_some() {
            return Err("the group is moving to a new queue; try again in a moment".into());
        }
        if group.members().iter().any(|m| m.ed25519 == key) || group.asking.contains(&key) {
            return Err("already in the group or invited".into());
        }
        if self.reader_room(g) == 0 {
            return Err(FULL.into());
        }
        if unheard {
            // shortcut: an app too old to say its level at all keeps this waiting
            // for good; such apps predate 0.9 and must update anyway.
            if !self.data.groups[g].awaiting.contains(&key) {
                self.data.groups[g].awaiting.push(key);
            }
            self.persist();
            return Ok(());
        }
        self.data.groups[g].awaiting.retain(|k| *k != key);
        // ADR-028: a reader for each of their devices, primary first.
        let welcome =
            self.devices_welcome(g) && self.data.contacts[i].understands >= proto::DEVICES_LEVEL;
        let devices: Vec<Ed25519Key> = self.data.contacts[i]
            .their_devices
            .iter()
            .filter(|_| welcome)
            .flat_map(|d| d.devices.iter().map(|x| x.ed25519))
            .filter(|k| *k != key)
            .collect();
        if self.reader_room(g) < 1 + devices.len() {
            return Err(FULL.into());
        }
        self.data.groups[g].asking.push(key);
        self.data.groups[g].asking.extend(&devices);
        self.persist();
        if let Some((group_id, token)) = self.data.groups[g].admin {
            for _ in 0..=devices.len() {
                self.group_send(g, ClientFrame::AddReader { group_id, token });
            }
        }
        Ok(())
    }

    /// Drops invite `n` unanswered; the admin is not told.
    /// Contact `i` said what their app reads: invites waiting for that go.
    pub(super) fn invite_awaiting(&mut self, i: usize) {
        let key = self.data.contacts[i].key;
        for g in 0..self.data.groups.len() {
            if self.data.groups[g].awaiting.contains(&key) {
                self.data.groups[g].awaiting.retain(|k| *k != key);
                if let Err(e) = self.invite_to_group(g, i) {
                    self.note(e);
                }
            }
        }
    }

    pub fn decline_group(&mut self, n: usize) {
        if n < self.data.group_invites.len() {
            self.data.group_invites.remove(n);
            self.persist();
        }
    }

    /// Takes invite `n`: we join the group, share our key, tell the admin.
    pub fn accept_group(&mut self, n: usize) -> Result<usize, String> {
        self.take_group_invite(n, true)
    }

    /// Takes invite `n`. `announce`: our person chose it here, so the admin
    /// hears it and our other devices take theirs (ADR-028); a device that
    /// follows another of ours says nothing.
    pub(super) fn take_group_invite(&mut self, n: usize, announce: bool) -> Result<usize, String> {
        let inv = self
            .data
            .group_invites
            .get(n)
            .cloned()
            .ok_or("no such invite")?;
        verify_roster(&inv.roster).map_err(|_| "the invite's roster is not signed by its admin")?;
        // ADR-042: with admin lists, the inviter and the roster's signer are
        // admins on the last one, and every admin is a member. The inviter
        // is trusted with the list as with the roster.
        let list = inv.admins.last();
        let ok = match list {
            None => inv.roster.admin == inv.from,
            Some(l) => {
                termchat_core::verify_admins(l).is_ok()
                    && l.group == inv.roster.group
                    && l.no <= inv.roster.no
                    && l.admins.contains(&inv.from)
                    && l.admins.contains(&inv.roster.admin)
                    && l.admins
                        .iter()
                        .all(|a| inv.roster.members.iter().any(|m| m.ed25519 == *a))
            }
        };
        if !ok {
            return Err("the invite does not come from the group's admin".into());
        }
        let admins: Vec<AdminList> = list.cloned().into_iter().collect();
        self.data.group_invites.remove(n);
        let id = inv.roster.group;
        if self.data.groups.iter().any(|g| g.id == id && !g.left) {
            return Err("already in this group".into());
        }
        // Invited back after leaving: the old read-only copy goes, one entry per group.
        self.data.groups.retain(|g| g.id != id);
        self.core()
            .group_start(id, now())
            .map_err(|e| e.to_string())?;
        self.data.groups.push(Group {
            id,
            roster: Some(inv.roster),
            relay_url: inv.relay_url,
            onion_url: inv.onion_url,
            send_id: inv.send_id,
            reader: Some(inv.reader),
            next_client_id: getrandom::u64().unwrap_or(0) >> 2,
            admins,
            unconfirmed: Some(Unconfirmed {
                before: None,
                at: 0,
                admins_before: Vec::new(),
                log_before: None,
            }),
            ..Default::default()
        });
        let g = self.data.groups.len() - 1;
        self.group_system(
            g,
            "you joined: messages from before are not shared with new members".into(),
        );
        self.know_members(g);
        if announce {
            if let Err(e) = self.transmit(&inv.from, Body::GroupJoin { group: id }) {
                self.note(e);
            }
            self.tell_own(Body::OwnGroupJoin { group: id });
        }
        self.data.pending_group_joins.retain(|x| *x != id);
        self.persist();
        self.sync_links()?;
        self.share_key(g);
        Ok(g)
    }

    /// Writes `text` to group `g`'s `#general` channel.
    pub fn send_group(&mut self, g: usize, text: &str) -> Result<(), String> {
        self.send_group_with(g, text, None)
            .map(|_| ())
            .map_err(GroupScriptError::message)
    }

    /// Writes `text` to one channel of group `g` (ADR-074).
    pub fn send_group_in_channel(
        &mut self,
        g: usize,
        channel: [u8; 16],
        text: &str,
    ) -> Result<(), String> {
        self.send_group_with_channel(g, text, None, channel)
            .map(|_| ())
            .map_err(GroupScriptError::message)
    }

    pub fn send_group_text(&mut self, g: usize, text: &str) -> Result<u64, GroupScriptError> {
        if !self.group_access(g) {
            return Err(GroupScriptError::Refused(GROUP_ACCESS_LOST.into()));
        }
        self.send_group_with(g, text, None)
    }

    pub fn group_text_accepted(
        &self,
        group: &GroupId,
        id: u64,
    ) -> Result<Option<Instant>, GroupScriptError> {
        use GroupScriptError::{Refused, State};
        let g = self
            .group_index(group)
            .ok_or_else(|| State("group disappeared".into()))?;
        if !self.group_access(g) {
            return Err(Refused(GROUP_ACCESS_LOST.into()));
        }
        let message = self.data.groups[g]
            .messages
            .iter()
            .find(|m| m.group_local && m.id == Some(id) && !m.deleted);
        match message.map(|m| (&m.status, m.group_accepted_at)) {
            Some((Status::Sent, Some(at))) => Ok(Some(at)),
            Some((Status::Queued | Status::Sending(_), _)) => Ok(None),
            Some((Status::Failed(why), _))
                if matches!(why.as_str(), GROUP_SAVE_FAILED | GROUP_ENCRYPT_FAILED) =>
            {
                Err(State(why.clone()))
            }
            Some((Status::Failed(why), _)) => Err(Refused(why.clone())),
            _ => Err(State(
                "group message disappeared before confirmation".into(),
            )),
        }
    }

    /// Takes authenticated group texts once, committing the markers before handoff.
    pub fn take_group_texts(
        &mut self,
        g: usize,
        limit: usize,
    ) -> Result<(Vec<Msg>, bool), GroupScriptError> {
        if !self.group_access(g) {
            return Err(GroupScriptError::Refused(GROUP_ACCESS_LOST.into()));
        }
        let at = now();
        let mut taken = Vec::new();
        let mut fresh = Vec::new();
        let mut more = false;
        for (i, m) in self.data.groups[g].messages.iter_mut().enumerate() {
            if !m.group_unfetched {
                continue;
            }
            let visible = !m.mine
                && !m.deleted
                && m.file.is_none()
                && m.author.is_some()
                && m.id.is_some()
                && m.status == Status::Received
                && m.expires_at.is_none_or(|expiry| expiry > at);
            if visible && fresh.len() == limit {
                more = true;
                break;
            }
            m.group_unfetched = false;
            taken.push(i);
            if visible {
                fresh.push(m.clone());
            }
        }
        if !taken.is_empty() && !self.persist() {
            for i in taken {
                self.data.groups[g].messages[i].group_unfetched = true;
            }
            // A directory sync can fail after the atomic rename.
            self.persist();
            return Err(GroupScriptError::State(
                "could not save group read markers".into(),
            ));
        }
        Ok((fresh, more))
    }

    pub(crate) fn send_group_with(
        &mut self,
        g: usize,
        text: &str,
        reply_to: Option<Ref>,
    ) -> Result<u64, GroupScriptError> {
        self.send_group_with_channel(g, text, reply_to, proto::GENERAL_CHANNEL)
    }

    pub(crate) fn send_group_with_channel(
        &mut self,
        g: usize,
        text: &str,
        reply_to: Option<Ref>,
        channel: [u8; 16],
    ) -> Result<u64, GroupScriptError> {
        if text.len() > proto::MAX_TEXT_BYTES {
            return Err(GroupScriptError::Refused("message too long".into()));
        }
        self.queue_group_message(g, text, reply_to, None, None, channel)
    }

    /// ADR-064: we may pin in group `g` while we are its main admin; any
    /// device of ours may, the role needs no token or signature.
    pub fn can_pin_group(&self, g: usize) -> bool {
        self.data
            .groups
            .get(g)
            .is_some_and(|group| group.main_admin() == Some(self.identity_key()))
            && self.group_locally_joined(g)
    }

    /// Pins message `m` of group `g` for everyone (ADR-064).
    pub fn pin_group_message(&mut self, g: usize, m: usize) -> Result<(), String> {
        if !self.can_pin_group(g) {
            return Err("only the group's main admin does this".into());
        }
        let target = self.group_target(g, m)?;
        let own = self.identity_key();
        let msg = &self.data.groups[g].messages[m];
        let author = msg.author.unwrap_or(own);
        self.queue_group_pin(g, Some((target, author)))
    }

    /// Takes the pin of group `g` off (ADR-064).
    pub fn unpin_group(&mut self, g: usize) -> Result<(), String> {
        if !self.can_pin_group(g) {
            return Err("only the group's main admin does this".into());
        }
        if self.data.groups[g].pin.and_then(|p| p.target).is_none() {
            return Err("nothing is pinned".into());
        }
        self.queue_group_pin(g, None)
    }

    /// The pin write is applied here when queued and goes to the group; the
    /// undo for it is the register before the oldest pin still waiting, so a
    /// roster taking the role from us can put it back (ADR-064, section 4).
    fn queue_group_pin(
        &mut self,
        g: usize,
        target: Option<(Ref, Ed25519Key)>,
    ) -> Result<(), String> {
        let own = self.identity_key();
        let group = &mut self.data.groups[g];
        let last = group.pin.map_or(0, |p| p.at);
        let at = now().max(last.checked_add(1).ok_or("the pin ordering is exhausted")?);
        if !group.outbox.iter().any(|b| matches!(b, Body::Pin { .. })) {
            group.pin_undo = Some(group.pin);
        }
        let new = crate::data::Pin {
            at,
            by: crate::data::QuoteAuthor::Mine,
            target: target.map(|(r, author)| {
                (
                    r.id,
                    if author == own {
                        crate::data::QuoteAuthor::Mine
                    } else {
                        crate::data::QuoteAuthor::Member(author)
                    },
                )
            }),
        };
        crate::data::apply_pin(&mut group.pin, new, &own);
        group.outbox.push(Body::Pin {
            target: target.map(|(r, _)| r),
            author: target.map(|(_, author)| author),
            at,
        });
        self.persist();
        self.flush_group(g);
        Ok(())
    }

    /// The pinned message of group `g`, while it is here and not deleted.
    pub fn group_pin_view(&self, g: usize) -> Option<crate::data::MsgKey> {
        let group = self.data.groups.get(g)?;
        let row = crate::data::pinned_row(&group.messages, group.pin.as_ref()?)?;
        Some(crate::data::MsgKey::of(&group.messages[row]))
    }

    /// The pin's target in group `g` even when the bar hides: for "Unpin".
    pub fn group_has_pin(&self, g: usize) -> bool {
        self.data
            .groups
            .get(g)
            .is_some_and(|group| group.pin.and_then(|p| p.target).is_some())
    }

    /// The write an incoming or queued group pin carries, in register terms.
    fn pin_write(
        sender: Ed25519Key,
        target: Option<(Ref, Ed25519Key)>,
        at: u64,
        own: &Ed25519Key,
    ) -> crate::data::Pin {
        let part = |key: Ed25519Key| match key == *own {
            true => crate::data::QuoteAuthor::Mine,
            false => crate::data::QuoteAuthor::Member(key),
        };
        crate::data::Pin {
            at,
            by: part(sender),
            target: target.map(|(r, author)| (r.id, part(author))),
        }
    }

    /// ADR-064, section 4: a roster we accepted took the main admin's role
    /// from us, so pins of ours still unsent go nowhere. Drop them; the
    /// register goes back only if it still is the newest of them.
    pub(crate) fn drop_pins_if_not_main(&mut self, g: usize) {
        self.drop_pack_if_not_main(g);
        if !self.can_edit_register(g) {
            self.data.groups[g].rollback_registers();
        }
        let own = self.identity_key();
        let group = &mut self.data.groups[g];
        if group.main_admin() == Some(own) {
            return;
        }
        let mut newest = None;
        let mut kept = Vec::with_capacity(group.outbox.len());
        for body in std::mem::take(&mut group.outbox) {
            match body {
                Body::Pin { target, author, at } => {
                    newest = Some(Self::pin_write(own, target.zip(author), at, &own));
                }
                body => kept.push(body),
            }
        }
        if newest.is_none() {
            group.outbox = kept;
            return;
        }
        group.outbox = kept;
        if group.pin == newest {
            group.pin = group.pin_undo.flatten();
        }
        group.pin_undo = None;
    }

    pub fn poll(
        &mut self,
        g: usize,
        question: &str,
        options: Vec<String>,
        multi: bool,
    ) -> Result<u64, String> {
        self.poll_in_channel(g, proto::GENERAL_CHANNEL, question, options, multi)
    }

    /// A poll in one channel of group `g` (ADR-074).
    pub fn poll_in_channel(
        &mut self,
        g: usize,
        channel: [u8; 16],
        question: &str,
        options: Vec<String>,
        multi: bool,
    ) -> Result<u64, String> {
        proto::check_poll(question, &options).map_err(|e| e.to_string())?;
        self.queue_group_message(
            g,
            question,
            None,
            Some(Poll::new(options, multi, None)),
            None,
            channel,
        )
        .map_err(GroupScriptError::message)
    }

    fn queue_group_message(
        &mut self,
        g: usize,
        text: &str,
        reply_to: Option<Ref>,
        mut poll: Option<Poll>,
        mut event: Option<EventData>,
        channel: [u8; 16],
    ) -> Result<u64, GroupScriptError> {
        use GroupScriptError::{Refused, State};
        let group = self
            .data
            .groups
            .get(g)
            .ok_or_else(|| State("no such group".into()))?;
        if !self.group_locally_joined(g) {
            return Err(Refused(GROUP_ACCESS_LOST.into()));
        }
        if Self::member_muted(group, &self.identity_key(), now()) {
            return Err(Refused("you are muted in this group".into()));
        }
        // ADR-074: a reply goes to its root's channel, even when the input
        // was opened elsewhere. Without one found root the chosen place stands.
        let channel = reply_to
            .and_then(|r| crate::data::quote_row(&group.messages, r.id))
            .map_or(channel, |row| group.messages[row].channel);
        self.check_channel_action(g, channel, reply_to)
            .map_err(Refused)?;
        self.check_slow(g, channel).map_err(Refused)?;
        let thread_only = self.group_replies_only(g, channel);
        let id = getrandom::u64().map_err(|e| State(e.to_string()))?;
        if group.messages.iter().any(|m| m.mine && m.id == Some(id)) {
            return Err(State("group message ID collision".into()));
        }
        let at = now();
        let expires_in = group.timer();
        if let Some(poll) = &mut poll {
            poll.expires_in = expires_in;
        }
        if let Some(event) = &mut event {
            event.expires_in = expires_in;
        }
        let group_local = poll.is_none() && event.is_none();
        let reply_author = reply_to.and_then(|r| crate::data::bind_quote(&group.messages, r.id));
        let reactions_before = self.data.groups[g].reactions.clone();
        self.data.groups[g].messages.push(Msg {
            mine: true,
            text: text.to_string(),
            at,
            expires_at: expires_in.map(|s| at + u64::from(s)),
            status: Status::Queued,
            file: None,
            poll,
            event,
            id: Some(id),
            channel,
            reply_to,
            reply_author,
            thread_only,
            group_local,
            once: None,
            ..Default::default()
        });
        self.data.groups[g].clear_ambiguous_reactions(id);
        if !self.persist() {
            self.data.groups[g].messages.pop();
            self.data.groups[g].reactions = reactions_before;
            self.persist();
            return Err(State(GROUP_SAVE_FAILED.into()));
        }
        self.flush_group(g);
        Ok(id)
    }

    pub fn event(
        &mut self,
        g: usize,
        title: &str,
        starts_at: u64,
        duration: Option<u32>,
        place: Option<String>,
    ) -> Result<u64, String> {
        self.event_in_channel(g, proto::GENERAL_CHANNEL, title, starts_at, duration, place)
    }

    /// An event in one channel of group `g` (ADR-074).
    pub fn event_in_channel(
        &mut self,
        g: usize,
        channel: [u8; 16],
        title: &str,
        starts_at: u64,
        duration: Option<u32>,
        place: Option<String>,
    ) -> Result<u64, String> {
        proto::check_event(title, duration, place.as_deref()).map_err(|e| e.to_string())?;
        if !event_time_ok(starts_at, now()) {
            return Err("pick a time no more than a day past and a year ahead".into());
        }
        self.queue_group_message(
            g,
            title,
            None,
            None,
            Some(EventData::new(starts_at, duration, place, None)),
            channel,
        )
        .map_err(GroupScriptError::message)
    }

    pub fn group_event(&self, g: usize, m: usize) -> Option<EventView> {
        let group = self.data.groups.get(g)?;
        let msg = group.messages.get(m)?;
        let event = msg.event.as_ref()?;
        let own = self.identity_key();
        let mut going = Vec::new();
        let mut maybe = Vec::new();
        let mut cant_go = Vec::new();
        let mut own_answer = proto::RSVP_WITHDRAW;
        for r in &event.rsvps {
            if r.member == own {
                own_answer = r.answer;
            }
            let row = EventAnswer {
                name: group
                    .display_name_of(&r.member)
                    .unwrap_or_else(|| "someone".into()),
                key: r.member,
            };
            match r.answer {
                proto::RSVP_GOING => going.push(row),
                proto::RSVP_MAYBE => maybe.push(row),
                proto::RSVP_CANT_GO => cant_go.push(row),
                _ => {}
            }
        }
        let reminder = msg.id.and_then(|id| {
            group
                .later
                .iter()
                .find(|l| !l.rung && later_matches_event(l, id, msg.mine, msg.author))
                .and_then(|l| l.event_offset)
        });
        Some(EventView {
            starts_at: event.starts_at,
            duration: event.duration,
            place: event.place.as_deref().map(clean),
            changed: event.changed,
            cancelled: event.cancelled,
            active: self.group_locally_joined(g) && event_open(msg, now()),
            going,
            maybe,
            cant_go,
            own_answer,
            reminder,
        })
    }

    pub fn answer_event(&mut self, g: usize, m: usize, answer: u8) -> Result<(), String> {
        proto::check_rsvp(answer).map_err(|e| e.to_string())?;
        let target = self.group_target(g, m)?;
        let own = self.identity_key();
        let msg = &self.data.groups[g].messages[m];
        if !self.group_locally_joined(g) || !event_open(msg, now()) {
            return Err("this event is cancelled or not yet sent".into());
        }
        let mut event = msg.event.clone().ok_or("no such event")?;
        let seq = event
            .rsvps
            .iter()
            .find(|r| r.member == own)
            .map_or(0, |r| r.seq)
            .checked_add(1)
            .ok_or("answer number exhausted")?;
        event
            .set_rsvp(Rsvp {
                member: own,
                device: self.me(),
                seq,
                answer,
            })
            .map_err(|e| e.to_string())?;
        let author = msg.author.unwrap_or(own);
        self.queue_event_update(
            g,
            m,
            event,
            Body::Rsvp {
                target,
                author,
                answer,
                seq,
            },
        )
    }

    pub fn change_event(
        &mut self,
        g: usize,
        m: usize,
        starts_at: u64,
        duration: Option<u32>,
    ) -> Result<(), String> {
        proto::check_event_duration(duration).map_err(|e| e.to_string())?;
        if !event_time_ok(starts_at, now()) {
            return Err("pick a time no more than a day past and a year ahead".into());
        }
        self.write_event(
            g,
            m,
            EventUpdate::Time {
                starts_at,
                duration,
            },
        )
    }

    pub fn cancel_event(&mut self, g: usize, m: usize) -> Result<(), String> {
        self.write_event(g, m, EventUpdate::Cancel)
    }

    fn write_event(&mut self, g: usize, m: usize, change: EventUpdate) -> Result<(), String> {
        let target = self.group_target(g, m)?;
        let msg = &self.data.groups[g].messages[m];
        if !msg.mine {
            return Err("only the author can change this event".into());
        }
        if !self.group_locally_joined(g)
            || !matches!(msg.status, Status::Sent | Status::Received)
            || msg.expires_at.is_some_and(|expiry| now() >= expiry)
        {
            return Err("this event is not available".into());
        }
        let mut event = msg.event.clone().ok_or("no such event")?;
        let seq = event
            .change_seq
            .checked_add(1)
            .ok_or("event change number exhausted")?;
        event.apply_change(self.me(), seq, &change);
        self.queue_event_update(
            g,
            m,
            event,
            Body::EventChange {
                id: target.id,
                seq,
                change,
            },
        )?;
        let author = self.data.groups[g].messages[m].author;
        self.sync_event_reminders(g, target.id, author);
        self.persist();
        Ok(())
    }

    fn queue_event_update(
        &mut self,
        g: usize,
        m: usize,
        event: EventData,
        update: Body,
    ) -> Result<(), String> {
        let group = &mut self.data.groups[g];
        let previous = group.messages[m].event.replace(event);
        group.outbox.push(update);
        if !self.persist() {
            let group = &mut self.data.groups[g];
            group.messages[m].event = previous;
            group.outbox.pop();
            self.persist();
            return Err(GROUP_SAVE_FAILED.into());
        }
        self.flush_group(g);
        Ok(())
    }

    /// Recomputes active event reminders after a time write, removes them after
    /// cancellation or deletion, and never lets one outlive its event row.
    /// `author`: `None` for our own event. ADR-062: another author's event may
    /// carry the same id (audit 2026-12-08, finding 4).
    fn sync_event_reminders(&mut self, g: usize, id: u64, author: Option<Ed25519Key>) {
        let group = &mut self.data.groups[g];
        prune_event_reminders(group, now());
        let Some(msg) = group
            .messages
            .iter()
            .find(|m| m.id == Some(id) && m.author == author && m.event.is_some())
        else {
            return;
        };
        let (mine, author, deleted, expiry) = (msg.mine, msg.author, msg.deleted, msg.expires_at);
        let Some(event) = msg.event.clone() else {
            return;
        };
        group.later.retain_mut(|l| {
            if l.rung || !later_matches_event(l, id, mine, author) {
                return true;
            }
            if deleted || event.cancelled || expiry.is_some_and(|expiry| now() >= expiry) {
                return false;
            }
            let Some(at) = event.starts_at.checked_sub(l.event_offset.unwrap_or(0)) else {
                return false;
            };
            let valid = at > now() && expiry.is_none_or(|expiry| at < expiry);
            if valid {
                l.at = at;
            }
            valid
        });
        group.later.sort_by_key(|l| l.at);
    }

    pub fn remind_event(&mut self, g: usize, m: usize, offset: u64) -> Result<(), String> {
        if !matches!(offset, 0 | 900 | 3600) {
            return Err("pick a reminder time offered for events".into());
        }
        let group = self.data.groups.get(g).ok_or("no such group")?;
        let msg = group.messages.get(m).ok_or("no such message")?;
        let event = msg.event.as_ref().ok_or("no such event")?;
        if !self.group_locally_joined(g) || !event_open(msg, now()) {
            return Err("this event keeps no reminder yet".into());
        }
        let at = event
            .starts_at
            .checked_sub(offset)
            .ok_or("this reminder time is not available")?;
        if at <= now() || msg.expires_at.is_some_and(|expiry| at >= expiry) {
            return Err("pick a reminder time from now on".into());
        }
        let id = msg.id.ok_or("this event cannot be pointed at")?;
        let own = self.identity_key();
        let (msg_mine, msg_author) = (msg.mine, msg.author);
        let group = &mut self.data.groups[g];
        let before = group.later.clone();
        let same = |l: &data::Later| {
            !l.rung
                && later_matches_event(l, id, msg_mine, msg_author)
                && l.event_offset == Some(offset)
        };
        // The chosen reminder pressed again takes it away, like an answer.
        let again = group.later.iter().any(same);
        group
            .later
            .retain(|l| l.rung || !later_matches_event(l, id, msg_mine, msg_author));
        if again {
            if self.persist() {
                return Ok(());
            }
            self.data.groups[g].later = before;
            self.persist();
            return Err("cannot save: the reminder stays".into());
        }
        queue(
            &mut group.later,
            data::Later {
                at,
                remind: true,
                of: Some(id),
                author: Some(msg_author.unwrap_or(own)),
                author_mine: msg_mine,
                event_offset: Some(offset),
                ..Default::default()
            },
        );
        if self.persist() {
            return Ok(());
        }
        self.data.groups[g].later = before;
        self.persist();
        Err("cannot save: nothing was planned".into())
    }

    pub fn group_poll(&self, g: usize, m: usize) -> Option<PollView> {
        let group = self.data.groups.get(g)?;
        let msg = group.messages.get(m)?;
        let poll = msg.poll.as_ref()?;
        let own = self.identity_key();
        let mut options: Vec<_> = poll
            .options
            .iter()
            .map(|text| PollOption {
                text: clean_text(text),
                voters: Vec::new(),
                keys: Vec::new(),
                selected: false,
            })
            .collect();
        let mut voters = 0;
        for ballot in &poll.ballots {
            if ballot.choices.is_empty() {
                continue;
            }
            voters += 1;
            let name = group
                .display_name_of(&ballot.member)
                .unwrap_or_else(|| "someone".into());
            for choice in &ballot.choices {
                if let Some(option) = options.get_mut(usize::from(*choice)) {
                    option.voters.push(name.clone());
                    option.keys.push(ballot.member);
                    option.selected |= ballot.member == own;
                }
            }
        }
        Some(PollView {
            options,
            voters,
            multi: poll.multi,
            closed: poll.closed,
            active: self.group_locally_joined(g) && poll_open(msg, now()),
        })
    }

    pub fn toggle_poll_option(&mut self, g: usize, m: usize, choice: u8) -> Result<(), String> {
        let group = self.data.groups.get(g).ok_or("no such group")?;
        let poll = group
            .messages
            .get(m)
            .and_then(|msg| msg.poll.as_ref())
            .ok_or("no such poll")?;
        let own = self.identity_key();
        let mut choices = poll
            .ballots
            .iter()
            .find(|b| b.member == own)
            .map_or_else(Vec::new, |b| b.choices.clone());
        if let Some(i) = choices.iter().position(|&x| x == choice) {
            choices.remove(i);
        } else {
            if !poll.multi {
                choices.clear();
            }
            choices.push(choice);
        }
        self.vote(g, m, choices)
    }

    pub fn vote(&mut self, g: usize, m: usize, choices: Vec<u8>) -> Result<(), String> {
        let target = self.group_target(g, m)?;
        let own = self.identity_key();
        let msg = &self.data.groups[g].messages[m];
        if !self.group_locally_joined(g) || !poll_open(msg, now()) {
            return Err("this poll is closed or not yet sent".into());
        }
        let mut poll = msg.poll.clone().ok_or("no such poll")?;
        let seq = poll
            .ballots
            .iter()
            .find(|b| b.member == own)
            .map_or(0, |b| b.seq)
            .checked_add(1)
            .ok_or("vote number exhausted")?;
        poll.set_ballot(Ballot {
            member: own,
            device: self.me(),
            seq,
            choices: choices.clone(),
        })
        .map_err(|e| e.to_string())?;
        let author = msg.author.unwrap_or(own);
        self.queue_poll_update(
            g,
            m,
            poll,
            Body::Vote {
                target,
                author,
                choices,
                seq,
            },
        )
    }

    pub fn close_poll(&mut self, g: usize, m: usize) -> Result<(), String> {
        let target = self.group_target(g, m)?;
        let msg = &self.data.groups[g].messages[m];
        if !msg.mine {
            return Err("only the author can close this poll".into());
        }
        if !self.group_locally_joined(g) || !poll_open(msg, now()) {
            return Err("this poll is closed or not yet sent".into());
        }
        let mut poll = msg.poll.clone().ok_or("no such poll")?;
        poll.closed = true;
        self.queue_poll_update(g, m, poll, Body::PollClose { id: target.id })
    }

    fn queue_poll_update(
        &mut self,
        g: usize,
        m: usize,
        poll: Poll,
        update: Body,
    ) -> Result<(), String> {
        let group = &mut self.data.groups[g];
        let previous = group.messages[m].poll.replace(poll);
        group.outbox.push(update);
        if !self.persist() {
            let group = &mut self.data.groups[g];
            group.messages[m].poll = previous;
            group.outbox.pop();
            self.persist();
            return Err(GROUP_SAVE_FAILED.into());
        }
        self.flush_group(g);
        Ok(())
    }

    /// A document of up to 1 MiB into group `g`'s `#general` channel
    /// (ADR-027 amendment): sent in chunks at the chat pace, one at a time.
    pub fn send_group_file(&mut self, g: usize, name: &str, bytes: Vec<u8>) -> Result<(), String> {
        self.send_group_file_in_channel(g, proto::GENERAL_CHANNEL, name, bytes)
    }

    /// As `send_group_file`, into one channel (ADR-074).
    pub fn send_group_file_in_channel(
        &mut self,
        g: usize,
        channel: [u8; 16],
        name: &str,
        bytes: Vec<u8>,
    ) -> Result<(), String> {
        let group = self.data.groups.get(g).ok_or("no such group")?;
        if !self.group_locally_joined(g) {
            return Err(GROUP_ACCESS_LOST.into());
        }
        if Self::member_muted(group, &self.identity_key(), now()) {
            return Err("you are muted in this group".into());
        }
        self.check_group_channel_write(g, channel)?;
        self.check_slow(g, channel)?;
        let name = name.trim();
        proto::check_file_name(name).map_err(|_| "this file name cannot be sent")?;
        if bytes.is_empty() {
            return Err("the file is empty".into());
        }
        let size = match u32::try_from(bytes.len()) {
            Ok(n) if n <= proto::MAX_FILE_BYTES => n,
            _ => return Err("files are limited to 1 MiB".into()),
        };
        let busy = |m: &Msg| {
            m.mine
                && matches!(m.status, Status::Queued | Status::Sending(_))
                && m.file.as_ref().is_some_and(|f| f.data.is_some())
        };
        if group.messages.iter().any(busy) {
            return Err("wait until the previous file is sent".into());
        }
        let file = FileMsg::new(name, size, Some(bytes), None)?;
        let mut msg = Msg::outgoing_file(file, group.timer());
        msg.channel = channel;
        self.data.groups[g].messages.push(msg);
        if !self.persist() {
            self.data.groups[g].messages.pop();
            self.persist();
            return Err(GROUP_SAVE_FAILED.into());
        }
        self.send_chunks();
        Ok(())
    }

    /// Chunks of our documents in groups, from the shared budget: `true`
    /// if one went out.
    pub(super) fn send_group_chunks(&mut self) -> bool {
        let mut sent = false;
        // One save for every chunk encrypted here, before any goes out.
        let mut out = Vec::new();
        // Audit 2026-12-12, finding 2: what a failed save must undo.
        let mut undo = Vec::new();
        for g in 0..self.data.groups.len() {
            let group = &self.data.groups[g];
            let queued = |m: &Msg| m.mine && m.status == Status::Queued && m.file.is_some();
            let Some(m) = group.messages.iter().position(queued) else {
                continue;
            };
            if !self.group_access(g)
                || self.group_moving(g)
                || !self.group_link_up(g)
                || Self::member_muted(group, &self.identity_key(), now())
            {
                continue;
            }
            let (channel, started) = {
                let msg = &self.data.groups[g].messages[m];
                (msg.channel, msg.file.as_ref().is_some_and(|f| f.done > 0))
            };
            // Only chunk zero names the channel; later chunks join its row.
            if channel != proto::GENERAL_CHANNEL && !started {
                if !self.data.groups[g].channel_known(&channel) {
                    let msg = &mut self.data.groups[g].messages[m];
                    msg.status = Status::Failed(CHANNEL_UNAVAILABLE.into());
                    continue;
                }
                if !self.group_edit_allowed(g, m) {
                    self.data.groups[g].messages[m].status =
                        Status::Failed("Only admins can post".into());
                    continue;
                }
                if !self.data.groups[g].channel_write_open(&channel) {
                    continue;
                }
            }
            let (gid, expires_in) = (group.id, group.timer());
            if let Some(f) = self.data.groups[g].messages[m].file.as_ref() {
                undo.push((g, m, f.done, None));
            }
            while self.chunk_budget.0 >= 1.0 {
                let Some(f) = self.data.groups[g].messages[m].file.as_mut() else {
                    break;
                };
                let Some(body) = f.next_chunk(expires_in) else {
                    break;
                };
                let body = match body {
                    Body::File { index: 0, .. } => Self::in_channel(channel, body),
                    body => Ok(body),
                };
                let Ok(bytes) = body.and_then(|body| self.core().group_encrypt(gid, body)) else {
                    break;
                };
                // Counted before the send, so a restart never repeats a chunk.
                let group = &mut self.data.groups[g];
                let last = {
                    let Some(f) = group.messages[m].file.as_mut() else {
                        break;
                    };
                    f.done += 1;
                    f.complete()
                };
                let client_id = group.next_client_id;
                group.next_client_id += 1;
                self.chunk_budget.0 -= 1.0;
                sent = true;
                let frame = ClientFrame::Send {
                    client_id,
                    send_id: self.data.groups[g].send_id,
                    envelope: Envelope {
                        version: proto::VERSION,
                        olm_type: OLM_TYPE_MEGOLM,
                        body: bytes,
                    },
                };
                out.push((g, frame));
                if last {
                    let msg = &mut self.data.groups[g].messages[m];
                    msg.status = Status::Sending(client_id);
                    // The bytes go before the save; a failed save puts them back.
                    if let (Some(f), Some(u)) = (msg.file.as_mut(), undo.last_mut()) {
                        u.3 = f.data.take();
                    }
                    break;
                }
            }
        }
        if !sent {
            return false;
        }
        if !self.persist() {
            // Nothing went out: the chunks are made again on the next try.
            for (g, m, done, data) in undo {
                let msg = &mut self.data.groups[g].messages[m];
                msg.status = Status::Queued;
                if let Some(f) = msg.file.as_mut() {
                    f.done = done;
                    if data.is_some() {
                        f.data = data;
                    }
                }
            }
            return false;
        }
        for (g, frame) in out {
            self.group_send_ciphertext(g, frame);
        }
        true
    }

    /// Name and bytes of received document `m` of group `g`, whole and not
    /// yet saved or discarded.
    pub fn group_file_bytes(&self, g: usize, m: usize) -> Option<(String, Vec<u8>)> {
        let msg = self.data.groups.get(g)?.messages.get(m)?;
        let f = msg.file.as_ref().filter(|f| !msg.mine && f.complete())?;
        Some((f.name.clone(), f.data.clone()?))
    }

    /// ADR-044: the bytes of received image `m` of group `g`, to decode.
    pub fn group_image_bytes(&self, g: usize, m: usize) -> Result<Vec<u8>, String> {
        let msg = self.data.groups.get(g).and_then(|g| g.messages.get(m));
        if !msg.is_some_and(|msg| !msg.mine && msg.file.as_ref().is_some_and(FileMsg::viewable)) {
            return Err("no image to show".into());
        }
        Ok(self.group_file_bytes(g, m).ok_or("no image to show")?.1)
    }

    /// The newest received document of group `g` that waits to be saved.
    pub fn unsaved_group_file(&self, g: usize) -> Option<usize> {
        let group = self.data.groups.get(g)?;
        group.messages.iter().rposition(|m| {
            !m.mine
                && m.file
                    .as_ref()
                    .is_some_and(|f| f.complete() && f.data.is_some())
        })
    }

    /// Forgets the bytes of received document `m`; the line stays.
    pub fn discard_group_file(&mut self, g: usize, m: usize) {
        let msg = self
            .data
            .groups
            .get_mut(g)
            .and_then(|x| x.messages.get_mut(m));
        if let Some(f) = msg.filter(|m| !m.mine).and_then(|m| m.file.as_mut()) {
            f.data = None;
            self.persist();
        }
    }

    /// Writes received document `m` of group `g` into `dir`, mode 0600,
    /// under a name not taken yet, then forgets its bytes (ADR-017).
    pub fn save_group_file(&mut self, g: usize, m: usize, dir: &Path) -> Result<PathBuf, String> {
        let (name, bytes) = self.group_file_bytes(g, m).ok_or("no file to save")?;
        let path = data::save_new(dir, &safe_name(&name), &bytes)
            .map_err(|e| format!("cannot save: {e}"))?;
        self.discard_group_file(g, m);
        Ok(path)
    }

    /// `text` in group `g` as an answer to message `m`.
    pub fn reply_group(&mut self, g: usize, m: usize, text: &str) -> Result<(), String> {
        let target = self.group_target(g, m)?;
        let channel = self.data.groups[g].messages[m].channel;
        self.send_group_with_channel(g, text, Some(target), channel)
            .map(|_| ())
            .map_err(GroupScriptError::message)
    }

    pub fn group_threads(&self, g: usize) -> Option<crate::engine::ThreadIndex> {
        let group = self.data.groups.get(g)?;
        Some(crate::engine::threads(&group.messages))
    }

    pub fn reply_group_in_thread(&mut self, g: usize, m: usize, text: &str) -> Result<(), String> {
        let group = self.data.groups.get(g).ok_or("no such group")?;
        if group.left {
            return Err("you are not in this group any more".into());
        }
        let index = crate::engine::threads(&group.messages);
        let root = *index
            .rows(m, &group.messages)
            .first()
            .ok_or("no thread here")?;
        let root_msg = group.messages.get(root).ok_or("no thread here")?;
        let id = root_msg.id.ok_or("no thread here")?;
        let target = Ref {
            id,
            theirs: !root_msg.mine,
        };
        self.send_group_with_channel(g, text, Some(target), root_msg.channel)
            .map(|_| ())
            .map_err(GroupScriptError::message)
    }

    /// Message `m` of group `g` as something to point at.
    fn group_target(&self, g: usize, m: usize) -> Result<Ref, String> {
        let group = self.data.groups.get(g).ok_or("no such group")?;
        if group.left {
            return Err("you are not in this group any more".into());
        }
        let msg = group.messages.get(m).ok_or("no such message")?;
        match msg.id {
            Some(id) if !msg.deleted && msg.status != Status::System => Ok(Ref {
                id,
                theirs: !msg.mine,
            }),
            _ => Err("this message cannot be pointed at".into()),
        }
    }

    /// New text for our message `m` of group `g`.
    pub fn edit_group_message(&mut self, g: usize, m: usize, text: &str) -> Result<(), String> {
        if text.trim().is_empty() || text.len() > proto::MAX_TEXT_BYTES {
            return Err("an edit is 1 to 16 000 bytes".into());
        }
        let target = self.group_target(g, m)?;
        if !self.group_edit_allowed(g, m) {
            return Err("Only admins can edit posts here".into());
        }
        let msg = &mut self.data.groups[g].messages[m];
        if msg.poll.is_some() || msg.event.is_some() {
            return Err("a poll or event cannot be edited".into());
        }
        if !msg.mine {
            return Err("only your own messages can be changed".into());
        }
        let was = self.data.groups[g].clone();
        if self.data.groups[g].messages[m].status != Status::Queued {
            self.data.groups[g].outbox.push(Body::Edit {
                id: target.id,
                text: text.to_string(),
            });
        }
        let restricted = self.group_replies_only(g, self.data.groups[g].messages[m].channel);
        let msg = &mut self.data.groups[g].messages[m];
        msg.thread_only |= restricted;
        msg.edited = msg.status != Status::Queued;
        msg.replace_text(text.to_string());
        self.save_group_or_restore(g, was)?;
        self.flush_group(g);
        Ok(())
    }

    /// Audit 2026-12-13, finding 4: as `save_or_restore`, for a group.
    pub(super) fn save_group_or_restore(&mut self, g: usize, was: Group) -> Result<(), String> {
        if self.persist() {
            return Ok(());
        }
        self.data.groups[g] = was;
        Err(self.take_note())
    }

    /// Deletes our message `m` of group `g` for everyone.
    pub fn delete_group_message(&mut self, g: usize, m: usize) -> Result<(), String> {
        let target = self.group_target(g, m)?;
        let own = self.identity_key();
        if !self.data.groups[g].messages[m].mine {
            return Err("only your own messages can be changed".into());
        }
        let was = self.data.groups[g].clone();
        let messages = &mut self.data.groups[g].messages;
        match messages[m].status {
            Status::Queued => drop(messages.remove(m)),
            _ => {
                messages[m].wipe();
                let group = &mut self.data.groups[g];
                group.reactions.retain(|(id, _, _)| *id != target.id);
                group.outbox.push(Body::Delete { id: target.id });
            }
        }
        self.data.groups[g].prune_poll_outbox(own, now());
        // Audit 2026-12-08, finding 3: its reminders go in the same save.
        prune_event_reminders(&mut self.data.groups[g], now());
        self.save_group_or_restore(g, was)?;
        self.flush_group(g);
        Ok(())
    }

    /// The invite for `who`, with the reader made for it.
    fn send_invite(&mut self, g: usize, who: Ed25519Key, grant: ReaderGrant) {
        let group = &self.data.groups[g];
        let body = Body::GroupInvite {
            roster: group
                .roster
                .clone()
                .unwrap_or_else(|| empty_roster(group.id)),
            relay_url: group.relay_url.clone(),
            onion_url: group.onion_url.clone(),
            send_id: group.send_id,
            reader: grant,
        };
        // ADR-042: the admin lists go just before the invite.
        let group = &self.data.groups[g];
        let gid = group.id;
        let moderators = group.moderator_list().cloned();
        if !group.admins.is_empty() {
            let lists = Body::GroupAdmins {
                group: gid,
                chain: group.admins.clone(),
            };
            self.group_tell(&who, lists);
            if let Some(list) = moderators {
                self.group_tell(&who, Body::GroupModerators { group: gid, list });
            }
        }
        // A linked device of a contact gets its invite alone (ADR-028).
        match self.index(&who) {
            Some(o) => {
                // Our own device: we are in the group, so it joins.
                if self.data.contacts[o].own {
                    let gid = self.data.groups[g].id;
                    self.data.contacts[o]
                        .outbox
                        .push(Body::OwnGroupJoin { group: gid });
                    self.deliver(o);
                }
                if let Err(e) = self.transmit(&who, body) {
                    self.note(e);
                }
            }
            None => {
                if let Some(c) = self.owner_of_device(&who) {
                    let key = self.data.contacts[c].key;
                    self.transmit_device(&key, who, body);
                } else if let Some(owner) = self.code_owner(&who) {
                    // ADR-078, amendment 1: through the joiner's primary.
                    self.send_device_grant(g, owner, who, body);
                }
            }
        }
        // A device of someone in the group already: everyone hears.
        let owner = self.person(&who);
        if owner != who
            && self.data.groups[g]
                .members()
                .iter()
                .any(|m| m.ed25519 == owner)
        {
            self.publish_devices(g, owner);
        }
    }

    /// Whom a reader is for: the contact a linked device belongs to, us for
    /// our own devices, else the key itself.
    fn person(&self, k: &Ed25519Key) -> Ed25519Key {
        match self.owner_of_device(k) {
            Some(c) => self.data.contacts[c].key,
            None if self.lists(k) => self.identity_key(),
            None => self.code_owner(k).unwrap_or(*k),
        }
    }

    /// A reader for `person` still waits for the relay's answer.
    fn asking_for(&self, g: usize, person: Ed25519Key) -> bool {
        self.data.groups[g]
            .asking
            .iter()
            .any(|k| self.person(k) == person)
    }

    /// The held readers of `person`, with their grants, out of `held`.
    fn take_held(&mut self, g: usize, person: Ed25519Key) -> Vec<(Ed25519Key, ReaderGrant)> {
        let held = std::mem::take(&mut self.data.groups[g].held);
        let (theirs, rest): (Vec<_>, Vec<_>) =
            held.into_iter().partition(|k| self.person(k) == person);
        self.data.groups[g].held = rest;
        let group = &self.data.groups[g];
        theirs
            .into_iter()
            .filter_map(|k| group.invited.iter().rev().find(|(x, _)| *x == k).cloned())
            .collect()
    }

    pub(super) fn remove_reader(&self, g: usize, recv_id: QueueId) {
        if let Some((group_id, token)) = self.data.groups[g].admin {
            self.group_send(
                g,
                ClientFrame::RemoveReader {
                    group_id,
                    token,
                    recv_id,
                },
            );
        }
    }

    /// The relay refused the first reader waiting: one device refused is
    /// all of that person's refused.
    fn refuse_first(&mut self, g: usize, why: &str) {
        let who = self.data.groups[g].asking.remove(0);
        let person = self.person(&who);
        if !self.data.groups[g].refused.contains(&person) {
            self.data.groups[g].refused.push(person);
            self.note(why);
        }
        self.settle_refused(g, person);
        self.persist();
    }

    /// Once no answer for `person` is due, the readers made for them go,
    /// and so does the refusal.
    fn settle_refused(&mut self, g: usize, person: Ed25519Key) {
        if self.asking_for(g, person) {
            return;
        }
        for (k, grant) in self.take_held(g, person) {
            let group = &mut self.data.groups[g];
            group
                .invited
                .retain(|(x, r)| !(*x == k && r.recv_id == grant.recv_id));
            group.readers.retain(|(x, _)| *x != k);
            self.remove_reader(g, grant.recv_id);
        }
        self.data.groups[g].refused.retain(|x| *x != person);
    }

    /// Our reaction to message `m` of group `g`, or none.
    pub fn react_group(&mut self, g: usize, m: usize, reaction: Option<u8>) -> Result<(), String> {
        if reaction.is_some_and(|r| r >= proto::REACTIONS) {
            return Err("no such reaction".into());
        }
        let target = self.group_target(g, m)?;
        let me = self.me();
        self.data.groups[g].set_reaction(target.id, me, reaction);
        self.data.groups[g]
            .outbox
            .push(Body::React { target, reaction });
        self.persist();
        self.flush_group(g);
        Ok(())
    }

    /// Audit 2026-12-12, finding 8: when our own mute runs out, what it held
    /// goes, as it does when an admin lifts the mute.
    pub(super) fn send_after_mute(&mut self) {
        let (own, at) = (self.identity_key(), now());
        for g in 0..self.data.groups.len() {
            let group = &self.data.groups[g];
            let ended = group
                .mute_of(&own)
                .and_then(|m| m.until)
                .is_some_and(|until| until <= at);
            if !ended || group.left {
                continue;
            }
            let held = group
                .messages
                .iter()
                .any(|m| m.mine && m.status == Status::Queued && m.file.is_none());
            if held && self.group_link_up(g) {
                self.flush_group(g);
            }
        }
    }

    /// Sends what waits in group `g`, when its link is up.
    pub(super) fn flush_group(&mut self, g: usize) {
        let gid = self.data.groups[g].id;
        if self.data.groups[g].left {
            // Only the goodbye is left to send; then the keys go.
            while self.group_link_up(g)
                && let Some(body) = self.data.groups[g].outbox.first().cloned()
            {
                if self.try_send_group_body(g, body).is_err() {
                    break;
                }
                self.data.groups[g].outbox.remove(0);
            }
            if self.data.groups[g].outbox.is_empty() {
                self.core().group_forget(&gid);
            }
            self.persist();
            return;
        }
        if !self.group_access(g) || self.group_moving(g) || !self.group_link_up(g) {
            return;
        }
        let (due, lost) = {
            let core = self.core();
            (
                core.group_due(&gid, now()),
                core.group_index(&gid).is_none(),
            )
        };
        if due || lost {
            // A joined group without our session can never send again: start
            // one as a rotation would, and retry what failed for that reason.
            self.start_group_session(g);
            self.share_key(g);
            if lost {
                for m in &mut self.data.groups[g].messages {
                    if m.mine
                        && matches!(&m.status, Status::Failed(why) if why == GROUP_ENCRYPT_FAILED)
                    {
                        m.status = Status::Queued;
                    }
                }
            }
        }
        let expires_in = self.data.groups[g].timer();
        let own_key = self.identity_key();
        let own_muted = Self::member_muted(&self.data.groups[g], &own_key, now());
        for m in 0..self.data.groups[g].messages.len() {
            {
                let msg = &self.data.groups[g].messages[m];
                // Documents go chunk by chunk, at their own pace (`send_chunks`).
                if !msg.mine
                    || own_muted
                    || msg.status != Status::Queued
                    || msg.file.is_some()
                    || msg.expires_at.is_some_and(|expiry| expiry <= now())
                {
                    continue;
                }
            }
            let channel = self.data.groups[g].messages[m].channel;
            if channel != proto::GENERAL_CHANNEL {
                if !self.data.groups[g].channel_known(&channel) {
                    self.data.groups[g].messages[m].status =
                        Status::Failed(CHANNEL_UNAVAILABLE.into());
                    continue;
                }
                if !self.group_edit_allowed(g, m) {
                    self.data.groups[g].messages[m].status =
                        Status::Failed("Only admins can post".into());
                    continue;
                }
                if !self.data.groups[g].channel_write_open(&channel) {
                    continue;
                }
            }
            let msg = &self.data.groups[g].messages[m];
            let body = msg.message_body(msg.id.unwrap_or(0), expires_in);
            let sealed = Self::in_channel(channel, body)
                .and_then(|body| self.core().group_encrypt(gid, body));
            let bytes = match sealed {
                Ok(b) => b,
                Err(e) => {
                    self.note(format!("group: {e}"));
                    self.data.groups[g].messages[m].status =
                        Status::Failed(GROUP_ENCRYPT_FAILED.into());
                    continue;
                }
            };
            // The ratchet moved: saved before anything goes out (as `transmit`).
            let client_id = self.data.groups[g].next_client_id;
            self.data.groups[g].next_client_id += 1;
            self.data.groups[g].messages[m].status = Status::Sending(client_id);
            if !self.persist() {
                self.data.groups[g].messages[m].status = Status::Failed(GROUP_SAVE_FAILED.into());
                return;
            }
            let frame = ClientFrame::Send {
                client_id,
                send_id: self.data.groups[g].send_id,
                envelope: Envelope {
                    version: proto::VERSION,
                    olm_type: OLM_TYPE_MEGOLM,
                    body: bytes,
                },
            };
            if !self.group_send_ciphertext(g, frame) {
                self.data.groups[g].messages[m].status = Status::Queued;
            }
        }
        let own = self.identity_key();
        self.data.groups[g].prune_poll_outbox(own, now());
        // Edits, deletes, reactions and poll updates, in the order they were made.
        let mut next = 0;
        while self.group_link_up(g)
            && let Some(body) = self.data.groups[g].outbox.get(next).cloned()
        {
            // ADR-042, amendment 5: a muted member's queued user content is
            // held, not transmitted or deleted, and does not hold back what
            // stays possible: deleting their own earlier messages.
            if let Body::Edit { id, .. } = &body {
                let group = &self.data.groups[g];
                let Some(target) = group
                    .messages
                    .iter()
                    .find(|m| m.mine && m.id == Some(*id) && !m.deleted)
                else {
                    // The target expired or was deleted while the edit waited.
                    self.data.groups[g].outbox.remove(next);
                    continue;
                };
                if !group.allows_row(target, own) {
                    next += 1;
                    continue;
                }
            }
            if own_muted
                && matches!(
                    body,
                    Body::Edit { .. }
                        | Body::React { .. }
                        | Body::Vote { .. }
                        | Body::PollClose { .. }
                        | Body::Rsvp { .. }
                        | Body::EventChange { .. }
                        | Body::ModDelete { .. }
                        | Body::ModMute { .. }
                        | Body::GroupProfile { .. }
                )
            {
                next += 1;
                continue;
            }
            if matches!(
                body,
                Body::Vote { .. }
                    | Body::PollClose { .. }
                    | Body::Rsvp { .. }
                    | Body::EventChange { .. }
            ) {
                if self.data.groups[g].poll_outbox_id.is_none() {
                    self.data.groups[g].poll_outbox_id = self.send_group_body(g, body);
                }
                break;
            }
            if self.try_send_group_body(g, body).is_err() {
                break;
            }
            self.data.groups[g].outbox.remove(next);
        }
        // ADR-064: pins still waiting keep their undo; once all are sent the
        // rollback case is gone with them.
        if self.data.groups[g].pin_undo.is_some()
            && !self.data.groups[g]
                .outbox
                .iter()
                .any(|b| matches!(b, Body::Pin { .. }))
        {
            self.data.groups[g].pin_undo = None;
        }
        Labels::forget_sent_undo(&mut self.data.groups[g]);
        Channels::forget_sent_undo(&mut self.data.groups[g]);
        if self.data.groups[g].pack_undo.is_some()
            && !self.data.groups[g]
                .outbox
                .iter()
                .any(|b| matches!(b, Body::GroupPack { .. }))
        {
            self.data.groups[g].pack_undo = None;
        }
        self.persist();
    }

    fn group_link_up(&self, g: usize) -> bool {
        let group = &self.data.groups[g];
        let link = Link {
            who: link_who(&group.id),
            relay: group.relay_url.clone(),
        };
        self.links.get(&link).is_some_and(|l| l.connected)
            && group.send_id != [0; 16]
            // A goodbye from a group we left does not wait: we read no more.
            && (group.reader.is_none() || group.left || self.group_read.contains(&group.id))
    }

    /// A new Megolm session for group `g`.
    fn start_group_session(&mut self, g: usize) {
        let gid = self.data.groups[g].id;
        if self.core().group_start(gid, now()).is_err() {
            return;
        }
        let group = &mut self.data.groups[g];
        group.shared.clear();
        // Everyone in the group now reads the new session from its start.
        group.since = group.devices().iter().map(|m| (m.ed25519, 0)).collect();
    }

    /// Our key for member `who`: from the message they joined at, so they
    /// read nothing from before (ADR-027).
    fn key_for(&mut self, g: usize, who: &Ed25519Key) -> Option<Zeroizing<Vec<u8>>> {
        let gid = self.data.groups[g].id;
        let since = self.data.groups[g]
            .since
            .iter()
            .find(|(k, _)| k == who)
            .map(|(_, i)| *i);
        let mut core = self.core();
        let at = since.or_else(|| core.group_index(&gid))?;
        core.group_key_at(&gid, at)
    }

    pub(super) fn send_to_member(
        &mut self,
        owner: Option<Ed25519Key>,
        who: Ed25519Key,
        body: Body,
    ) -> bool {
        if let Some(owner) = owner {
            self.transmit_device(&owner, who, body);
            true
        } else {
            self.transmit(&who, body).is_ok()
        }
    }

    fn copy_sent_list(body: &Body) -> fn(&mut Group) -> &mut Vec<Ed25519Key> {
        match body {
            Body::GroupLabels { .. } => |s| &mut s.labels_sent,
            Body::GroupChannels { .. } | Body::GroupChannelsV2 { .. } => |s| &mut s.channels_sent,
            Body::ChannelRules { .. } => |s| &mut s.rules_sent,
            Body::GroupPack { .. } => |s| &mut s.packs_sent,
            _ => |s| &mut s.profiles_sent,
        }
    }

    /// Hands our current key to each member who lacks it: over their chat if
    /// they are our contact, else through their reader, with a key claimed
    /// from it (the answer comes as `ClaimedKey`).
    pub(super) fn share_key(&mut self, g: usize) {
        // ADR-042, amendment 2: words for readers that still lack a key.
        let waiting: Vec<QueueId> = self.data.groups[g]
            .reader_outbox
            .iter()
            .map(|(_, _, at)| *at)
            .collect();
        for send_id in waiting {
            self.group_send(g, ClientFrame::ClaimKey { send_id });
        }
        if self.removed() || self.data.groups[g].left || self.group_moving(g) {
            return;
        }
        let me = self.me();
        let gid = self.data.groups[g].id;
        let members: Vec<RosterMember> = self.data.groups[g].devices();
        for m in members {
            if m.ed25519 == me || self.data.groups[g].shared.contains(&m.ed25519) {
                continue;
            }
            let contact = self.index(&m.ed25519).filter(|&i| {
                self.data.contacts[i].profile.is_none() && self.has_session(&m.ed25519)
            });
            // ADR-028: a contact's linked device, over the chat with them.
            let owner = self
                .owner_of_device(&m.ed25519)
                .map(|c| self.data.contacts[c].key);
            if contact.is_some() || owner.is_some() {
                let Some(key) = self.key_for(g, &m.ed25519) else {
                    return;
                };
                let body = Body::GroupKey {
                    group: gid,
                    key: SecretBytes(key.to_vec()),
                };
                // ADR-067, section 5: next to the first key share, one copy
                // of our current winning write, byte-for-byte. `profiles_sent`
                // survives rotations, so unchanged profiles never rebroadcast.
                let copies = [
                    self.profile_copy_for(g, &m.ed25519),
                    Labels::copy_for(self, g, &m.ed25519),
                    Channels::copy_for(self, g, &m.ed25519),
                    self.pack_copy_for(g, &m.ed25519),
                ];
                let rules = self.rules_copies(g, &m.ed25519);
                let owner = owner.filter(|_| contact.is_none());
                if self.send_to_member(owner, m.ed25519, body) {
                    for copy in copies.into_iter().flatten().chain(rules) {
                        let sent = Self::copy_sent_list(&copy);
                        if self.send_to_member(owner, m.ed25519, copy) {
                            let sent = sent(&mut self.data.groups[g]);
                            if !sent.contains(&m.ed25519) {
                                sent.push(m.ed25519);
                            }
                        }
                    }
                    self.data.groups[g].shared.push(m.ed25519);
                }
            } else {
                self.group_send(g, ClientFrame::ClaimKey { send_id: m.reader });
            }
        }
        self.persist();
    }

    /// ADR-067: our current winning write as a catch-up copy for device
    /// `who`, when it is non-default and no copy went to that device yet.
    fn profile_copy_for(&self, g: usize, who: &Ed25519Key) -> Option<Body> {
        let group = &self.data.groups[g];
        if group.profiles_sent.contains(who) {
            return None;
        }
        let own = self.identity_key();
        let w = group.profile_of(&own)?;
        if w.is_default() {
            return None;
        }
        Some(Body::GroupProfile {
            group: group.id,
            seq: w.seq,
            device: w.device,
            nickname: w.nickname.clone(),
            icon: w.icon,
        })
    }

    /// ADR-069, section 6: the main admin's current pack as a catch-up copy
    /// for device `who`, when it holds one and no copy went there yet. A
    /// contact known to be below the pack's level gets none.
    fn pack_copy_for(&self, g: usize, who: &Ed25519Key) -> Option<Body> {
        let group = &self.data.groups[g];
        if group.packs_sent.contains(who) || group.main_admin() != Some(self.identity_key()) {
            return None;
        }
        let write = group.pack.as_ref()?;
        let pack = write.pack.as_ref()?;
        let known = self.index(who).or_else(|| self.owner_of_device(who));
        if known.is_some_and(|i| {
            let level = self.data.contacts[i].understands;
            level != 0 && level < proto::GROUP_PACK_LEVEL
        }) {
            return None;
        }
        Some(Body::GroupPack {
            group: group.id,
            seq: write.seq,
            device: write.device,
            pack: Some(crate::emoji::canonical(pack)),
        })
    }

    /// Members we have never talked to become known to the crypto core by
    /// the keys the admin signed for.
    /// Remembers, for each member new to us, the message they joined at.
    fn know_members(&mut self, g: usize) {
        let me = self.me();
        let gid = self.data.groups[g].id;
        let members: Vec<RosterMember> = self.data.groups[g].devices();
        self.data.groups[g]
            .labels_sent
            .retain(|k| members.iter().any(|m| m.ed25519 == *k));
        self.data.groups[g]
            .channels_sent
            .retain(|k| members.iter().any(|m| m.ed25519 == *k));
        self.data.groups[g]
            .rules_sent
            .retain(|k| members.iter().any(|m| m.ed25519 == *k));
        let mut core = self.core();
        let at = core.group_index(&gid).unwrap_or(0);
        for m in members.iter().filter(|m| m.ed25519 != me) {
            // ADR-030: a roster never changes a key we hold; that member's
            // messages then do not read, which is safer than a planted key.
            let _ = core.add_member(m.ed25519, m.curve25519);
        }
        drop(core);
        let since = &mut self.data.groups[g].since;
        for m in members.iter().filter(|m| m.ed25519 != me) {
            if !since.iter().any(|(k, _)| *k == m.ed25519) {
                since.push((m.ed25519, at));
            }
        }
    }

    /// The link of group `g` is up: what the relay should know or do now.
    pub(super) fn group_connected(&mut self, g: usize) {
        if self.removed() {
            return;
        }
        // ADR-042, amendment 3, point 5: the link fell on `RemoveReaderAt`
        // and no answer came: the relay is too old; the old queue goes now.
        if self.data.groups[g]
            .retiring
            .as_ref()
            .is_some_and(|r| r.probe)
        {
            self.note(
                "this group's relay is older: members not in your contacts may need a new invite",
            );
            if let Some(r) = self.data.groups[g].retiring.as_mut() {
                r.probe = false;
                r.until = 0;
            }
        }
        self.retire_old_queues();
        if self.data.groups[g].left {
            return self.flush_group(g);
        }
        if self.data.groups[g].moving.is_some() {
            if !self.persist() {
                return self.retry_group_move_later(g);
            }
            let group = &self.data.groups[g];
            if group.asking.is_empty() && group.moving.as_ref().is_some_and(|m| m.old.is_some()) {
                return self.finish_move(g);
            }
        }
        let group = &self.data.groups[g];
        match (group.admin, group.moving.as_ref()) {
            (_, Some(m)) if m.old.is_none() => {
                self.group_send(g, ClientFrame::CreateGroup);
            }
            (None, None) if group.is_admin_to_be() => {
                self.group_send(g, ClientFrame::CreateGroup);
            }
            (Some((group_id, token)), _) => {
                for _ in 0..group.asking.len() {
                    self.group_send(g, ClientFrame::AddReader { group_id, token });
                }
            }
            _ => {}
        }
        self.subscribe_group(g);
        self.share_key(g);
        self.flush_group(g);
        self.take_joins(g);
    }

    pub(super) fn on_group_frame(&mut self, g: usize, frame: ServerFrame) {
        match frame {
            ServerFrame::GroupCreated {
                group_id,
                send_id,
                token,
            } => {
                let group = &mut self.data.groups[g];
                let creating = group.is_admin_to_be();
                match group.moving.as_mut() {
                    // The new queue of a move; the old one goes once all moved.
                    Some(m) if m.old.is_none() && group.admin.is_some() => {
                        m.old = group.admin.take();
                    }
                    None if creating => {}
                    _ => return,
                }
                group.admin = Some((group_id, token));
                group.admin_no = group.roster.as_ref().map_or(0, |r| r.no);
                group.send_id = send_id;
                if !self.persist() && self.data.groups[g].moving.is_some() {
                    return self.retry_group_move_later(g);
                }
                for _ in 0..self.data.groups[g].asking.len() {
                    self.group_send(g, ClientFrame::AddReader { group_id, token });
                }
            }
            ServerFrame::ReaderAdded {
                recv_id,
                send_id,
                token,
                group_id,
            } => {
                let group = &self.data.groups[g];
                if group.admin.is_none_or(|(id, _)| id != group_id)
                    || group.moving.as_ref().is_some_and(|m| m.old.is_none())
                {
                    return;
                }
                let grant = ReaderGrant {
                    recv_id,
                    send_id,
                    token,
                };
                if self.data.groups[g].asking.is_empty() {
                    return;
                }
                let who = self.data.groups[g].asking.remove(0);
                let readers = &mut self.data.groups[g].readers;
                readers.retain(|(k, _)| *k != who);
                readers.push((who, recv_id));
                if let Some(m) = self.data.groups[g].moving.as_mut() {
                    m.grants.push((who, grant));
                    if self.data.groups[g].asking.is_empty() {
                        self.finish_move(g);
                    }
                    return self.persist_unit();
                }
                if who == self.me() {
                    self.data.groups[g].reader = Some(grant.clone());
                    self.add_to_roster(g, who, grant.send_id);
                    self.subscribe_group(g);
                    self.persist();
                    self.flush_group(g);
                    // Our own linked devices join our new group (ADR-028).
                    self.group_devices_changed(who, &[]);
                } else {
                    // ADR-078: a code joiner is no contact; their answer is
                    // built from the roster instead, in advance_admissions.
                    if self
                        .data
                        .join_admissions
                        .iter()
                        .any(|a| a.applicant == who && a.grant.is_none())
                    {
                        self.admit_with_grant(who, grant);
                        return;
                    }
                    // A reader nobody waits for any more (a lapsed join, a
                    // since-removed invite): hand it back, tell nobody.
                    if self.index(&who).is_none()
                        && self.owner_of_device(&who).is_none()
                        && self.code_owner(&who).is_none()
                    {
                        self.data.groups[g].readers.retain(|(k, _)| *k != who);
                        self.remove_reader(g, recv_id);
                        return self.persist_unit();
                    }
                    let person = self.person(&who);
                    if self.data.groups[g].refused.contains(&person) {
                        // One of their devices was refused: so is this one.
                        self.data.groups[g].readers.retain(|(k, _)| *k != who);
                        self.remove_reader(g, recv_id);
                        self.settle_refused(g, person);
                        return self.persist_unit();
                    }
                    self.data.groups[g].invited.push((who, grant.clone()));
                    // Their invites wait for the last of their devices.
                    if self.asking_for(g, person) {
                        self.data.groups[g].held.push(who);
                        return self.persist_unit();
                    }
                    self.persist();
                    for (h, grant) in self.take_held(g, person) {
                        self.send_invite(g, h, grant);
                    }
                    self.send_invite(g, who, grant);
                }
            }
            ServerFrame::KeyCount {
                recv_id,
                one_time_left,
                ..
            } => {
                let Some(r) = self.data.groups[g].reader.clone() else {
                    return;
                };
                if r.recv_id != recv_id {
                    return;
                }
                // ADR-042, amendment 3: what waited for us is read; we write now.
                if self.group_read.insert(self.data.groups[g].id) {
                    self.flush_group(g);
                }
                if one_time_left >= CONTACT_KEYS {
                    return;
                }
                let one_time = self
                    .core()
                    .one_time_keys((CONTACT_KEYS - one_time_left) as usize);
                self.persist();
                self.group_send(
                    g,
                    ClientFrame::PublishKeys {
                        recv_id: r.recv_id,
                        token: r.token,
                        one_time,
                        fallback: None,
                    },
                );
            }
            ServerFrame::ClaimedKey { send_id, key } => {
                // ADR-042, amendment 2: a word for a reader, maybe in a queue
                // the group has left.
                let waiting = self.data.groups[g]
                    .reader_outbox
                    .iter()
                    .find(|(_, _, at)| *at == send_id)
                    .map(|(k, ..)| *k);
                if let Some(who) = waiting {
                    if self.has_session(&who) || self.core().start_session(&who, &key).is_ok() {
                        self.flush_reader_outbox(g, &who);
                    }
                    return;
                }
                if self.removed() || self.data.groups[g].left || self.group_moving(g) {
                    return;
                }
                let Some(m) = self.data.groups[g]
                    .devices()
                    .into_iter()
                    .find(|m| m.reader == send_id)
                else {
                    return;
                };
                let gid = self.data.groups[g].id;
                let Some(session_key) = self.key_for(g, &m.ed25519) else {
                    return;
                };
                let envelope = {
                    let mut core = self.core();
                    if core.start_session(&m.ed25519, &key).is_err() {
                        return;
                    }
                    core.encrypt(
                        &m.ed25519,
                        Body::GroupKey {
                            group: gid,
                            key: SecretBytes(session_key.to_vec()),
                        },
                    )
                };
                let Ok(envelope) = envelope else { return };
                if !self.persist() {
                    return;
                }
                let client_id = self.data.groups[g].next_client_id;
                self.data.groups[g].next_client_id += 1;
                if self.group_send_ciphertext(
                    g,
                    ClientFrame::Send {
                        client_id,
                        send_id,
                        envelope,
                    },
                ) {
                    self.data.groups[g].shared.push(m.ed25519);
                    self.persist();
                    // ADR-067, section 5: the catch-up copy rides the same
                    // one-to-one channel, right after the first key share.
                    let copies = [
                        self.profile_copy_for(g, &m.ed25519),
                        self.pack_copy_for(g, &m.ed25519),
                        Labels::copy_for(self, g, &m.ed25519),
                        Channels::copy_for(self, g, &m.ed25519),
                    ];
                    let rules = self.rules_copies(g, &m.ed25519);
                    for copy in copies.into_iter().flatten().chain(rules) {
                        let sent_list = Self::copy_sent_list(&copy);
                        let sealed = {
                            let mut core = self.core();
                            core.encrypt(&m.ed25519, copy).ok()
                        };
                        if let Some(copy) = sealed {
                            let client_id = self.data.groups[g].next_client_id;
                            self.data.groups[g].next_client_id += 1;
                            if !self.persist() {
                                return;
                            }
                            if self.group_send_ciphertext(
                                g,
                                ClientFrame::Send {
                                    client_id,
                                    send_id,
                                    envelope: copy,
                                },
                            ) {
                                let sent = sent_list(&mut self.data.groups[g]);
                                if !sent.contains(&m.ed25519) {
                                    sent.push(m.ed25519);
                                }
                                self.persist();
                            }
                        }
                    }
                }
            }
            ServerFrame::Deliver {
                recv_id,
                relay_id,
                envelope,
            } => {
                if self.data.groups[g]
                    .reader
                    .as_ref()
                    .is_none_or(|r| r.recv_id != recv_id)
                {
                    return;
                }
                // Audit 2026-11-25, finding 2: see `Engine::unsaved`.
                let unsaved = Unsaved::Group(self.data.groups[g].id, recv_id, relay_id);
                if self.unsaved.contains(&unsaved) {
                    return;
                }
                if !self.group_receive(g, &envelope) {
                    self.unsaved.push(unsaved);
                } else {
                    self.group_send(g, ClientFrame::Ack { recv_id, relay_id });
                }
            }
            ServerFrame::ReaderRemoved { .. } => {
                if let Some(r) = self.data.groups[g].retiring.as_mut() {
                    r.probe = false;
                    self.persist();
                }
            }
            ServerFrame::Accepted { client_id } => {
                let at = Instant::now();
                let group = &mut self.data.groups[g];
                let poll_sent = group.poll_outbox_id == Some(client_id);
                if poll_sent {
                    group.poll_outbox_id = None;
                    if let Some(i) = Group::poll_update_at(&group.outbox) {
                        group.outbox.remove(i);
                    }
                }
                for m in &mut group.messages {
                    if m.status == Status::Sending(client_id) {
                        m.status = Status::Sent;
                        m.group_accepted_at = Some(at);
                    }
                }
                if self.persist() && poll_sent {
                    self.flush_group(g);
                }
            }
            ServerFrame::Error {
                client_id: Some(client_id),
                code,
            } => {
                let group = &mut self.data.groups[g];
                let poll_refused = group.poll_outbox_id == Some(client_id);
                if poll_refused {
                    group.poll_outbox_id = None;
                    if let Some(i) = Group::poll_update_at(&group.outbox) {
                        group.outbox.remove(i);
                    }
                }
                for m in &mut group.messages {
                    if m.status == Status::Sending(client_id) {
                        m.status = Status::Failed(why(code));
                    }
                }
                if poll_refused {
                    self.note(format!("could not send poll update: {}", why(code)));
                }
                if self.persist() && poll_refused {
                    self.flush_group(g);
                }
            }
            ServerFrame::Error {
                client_id: None,
                code: ErrorCode::RateLimited | ErrorCode::Internal,
            } if self.data.groups[g].moving.is_some() => {
                self.retry_group_move_later(g);
            }
            // A reader refused (the relay's queue budget; on a group link only
            // CreateGroup and AddReader are refused so): answers come in order,
            // so it is the first waiting. Free them to be invited again; our
            // own reader is asked again on the next connect.
            ServerFrame::Error {
                client_id: None,
                code: ErrorCode::RateLimited,
            } if self.data.groups[g]
                .asking
                .first()
                .is_some_and(|k| *k != self.me()) =>
            {
                self.refuse_first(g, RELAY_BUSY);
            }
            // Review 2026-11-29c, F2: the relay holds 32 readers. Answers come
            // in the order asked, so the refused one is the first waiting; a
            // move goes on without it.
            ServerFrame::Error {
                client_id: None,
                code: ErrorCode::QueueFull,
            } if self.data.groups[g].moving.is_none()
                && self.data.groups[g]
                    .asking
                    .first()
                    .is_some_and(|k| *k != self.me()) =>
            {
                self.refuse_first(g, TOO_MANY_DEVICES);
            }
            ServerFrame::Error {
                client_id: None,
                code: ErrorCode::QueueFull,
            } if !self.data.groups[g].asking.is_empty() => {
                self.data.groups[g].asking.remove(0);
                self.note(TOO_MANY_DEVICES);
                let group = &self.data.groups[g];
                if group.asking.is_empty() && group.moving.as_ref().is_some_and(|m| m.old.is_some())
                {
                    self.finish_move(g);
                }
                self.persist();
            }
            // A member's reader has no key yet: try again shortly, as for a contact.
            ServerFrame::Error {
                code: ErrorCode::NoKeys,
                ..
            } => self.reclaim = Some(Instant::now() + RECLAIM_AFTER),
            // ADR-042, A1: our reader is refused: an admin may have cut us
            // off at the relay. shortcut: an earlier frame's unknown queue
            // that lands while the subscribe waits is taken for it too.
            ServerFrame::Error {
                client_id: None,
                code: ErrorCode::UnknownQueue,
            } if self.group_subscribing.remove(&self.data.groups[g].id)
                && !self.group_moving(g)
                && !self.data.groups[g].left =>
            {
                self.group_system(g, CUT_OFF.into());
                self.persist();
            }
            ServerFrame::Subscribed { .. } => {
                self.group_subscribing.remove(&self.data.groups[g].id);
            }
            ServerFrame::Error { code, .. } => self.note(format!("group: {}", why(code))),
            _ => {}
        }
    }

    /// One envelope from our reader; `true` once it is dealt with and saved.
    pub(super) fn group_receive(&mut self, g: usize, envelope: &Envelope) -> bool {
        if self.removed() || self.data.groups[g].left {
            return true;
        }
        let gid = self.data.groups[g].id;
        if envelope.olm_type == OLM_TYPE_MEGOLM {
            let got = self.core().group_decrypt(&gid, &envelope.body);
            match got {
                // ADR-047 amendment of 2026-11-28: a document chunk is saved
                // with the next ones, about once a second (`ack_saved`).
                Ok((sender, body @ Body::File { .. })) => {
                    self.group_body(g, sender, body);
                    self.group_gaps(g);
                    return false;
                }
                Ok((sender, body)) => {
                    self.group_body(g, sender, body);
                    self.group_gaps(g);
                }
                Err(termchat_core::Error::UnknownSender) => {
                    let early = &mut self.data.groups[g].early;
                    if early.len() < MAX_EARLY {
                        early.push(envelope.body.clone());
                    }
                }
                Err(_) => {}
            }
            // ADR-053: saved with what comes in the next second (`ack_saved`).
            return self.observing && self.persist();
        }
        // A session key from a member, or an admin's word to us alone, over Olm.
        let got = self.core().decrypt_on_reader(envelope);
        if let Ok(r) = got {
            let restart = self.restart_of(&r);
            match r.body {
                Body::GroupMemberDevices { group, list } => {
                    self.hear_member_devices(g, r.sender, group, list)
                }
                Body::GroupDeviceGrant {
                    group,
                    device,
                    invite,
                } => self.forward_device_grant(g, r.sender, group, device, *invite),
                body => self.group_from_reader(r.sender, body),
            }
            if let Some(device) = restart {
                self.reshare_after_restart(device);
            }
        }
        self.persist()
    }

    /// ADR-073: the device that started a new Olm session though we held
    /// one, as after restoring a backup. Not when the message only hands us
    /// again a key we hold: that answers our own restart, or a rotation sent
    /// through our reader, and answering it would bounce keys back and forth.
    pub(super) fn restart_of(&self, got: &termchat_core::Received) -> Option<Ed25519Key> {
        if !got.restarted {
            return None;
        }
        if let Body::GroupKey { group, key } = &got.body
            && self.core().group_has_member_key(group, &got.sender, &key.0)
        {
            return None;
        }
        Some(got.sender)
    }

    /// ADR-073: hands `device` our current key again in every joined group
    /// whose roster lists it, at most once an hour per group.
    /// shortcut: an answer to a rotation through a reader uses up the hour;
    /// a real restore within it waits for our next rotation. Track the two
    /// apart if it is ever reported.
    pub(super) fn reshare_after_restart(&mut self, device: Ed25519Key) {
        self.reshared
            .retain(|(_, _, at)| at.elapsed() < RESHARE_EVERY);
        for g in 0..self.data.groups.len() {
            let gid = self.data.groups[g].id;
            let listed = self.data.groups[g]
                .devices()
                .iter()
                .any(|m| m.ed25519 == device);
            let recent = self
                .reshared
                .iter()
                .any(|(k, id, _)| *k == device && *id == gid);
            if !listed || recent || !self.group_access(g) || self.group_moving(g) {
                continue;
            }
            let group = &mut self.data.groups[g];
            group.shared.retain(|k| *k != device);
            group.profiles_sent.retain(|k| *k != device);
            group.labels_sent.retain(|k| *k != device);
            group.channels_sent.retain(|k| *k != device);
            group.packs_sent.retain(|k| *k != device);
            self.reshared.push((device, gid, Instant::now()));
            self.share_key(g);
        }
    }

    /// A `GroupKey` from `sender`, over their chat or our reader.
    pub(super) fn group_key_from(&mut self, sender: Ed25519Key, body: Body) {
        let Body::GroupKey { group, key } = body else {
            return;
        };
        let Some(g) = self.data.groups.iter().position(|x| x.id == group) else {
            return;
        };
        if self.data.groups[g].owner(&sender).is_none() {
            // A newcomer's key before the roster that names them: keep it
            // until then (`take_roster`), the latest one per sender.
            let pending = &mut self.data.groups[g].pending_keys;
            pending.retain(|(k, _)| *k != sender);
            if pending.len() < MAX_PENDING_KEYS {
                pending.push((sender, key));
                self.persist();
            }
            return;
        }
        if self
            .core()
            .group_member_key(&group, sender, &key.0)
            .is_err()
        {
            return;
        }
        self.seen_on_new_queue(g, &sender);
        // What came before the key reads now.
        let early = std::mem::take(&mut self.data.groups[g].early);
        for bytes in early {
            let env = Envelope {
                version: proto::VERSION,
                olm_type: OLM_TYPE_MEGOLM,
                body: bytes,
            };
            self.group_receive(g, &env);
        }
        self.persist();
    }

    /// ADR-065: appends already verified rows with one local learning time.
    fn push_modlog_events(&mut self, g: usize, events: Vec<ModLogEvent>) {
        let at = now();
        for event in events {
            self.data.groups[g].modlog_push(at, event);
        }
    }

    /// ADR-065: one verified goodbye per membership epoch.
    fn modlog_left(&mut self, g: usize, member: Ed25519Key) {
        self.data.groups[g].modlog_left(now(), member);
    }

    fn modlog_target(
        target: Option<(u64, crate::data::QuoteAuthor)>,
        own: &Ed25519Key,
    ) -> Option<(u64, Ed25519Key)> {
        target.map(|(id, author)| (id, author.key(own)))
    }

    /// ADR-065: logs a pin write that became the effective register.
    /// `previous` is the target an unpin removed, when the register still knew it.
    fn modlog_pin(
        &mut self,
        g: usize,
        by: Ed25519Key,
        new: crate::data::Pin,
        previous: Option<(u64, crate::data::QuoteAuthor)>,
    ) {
        let own = self.identity_key();
        let event = match new.target {
            Some(_) => {
                Self::modlog_target(new.target, &own).map(|target| ModLogEvent::MessagePinned {
                    by,
                    target,
                    pin_at: new.at,
                })
            }
            None => Some(ModLogEvent::MessageUnpinned {
                by,
                target: Self::modlog_target(previous, &own),
                pin_at: new.at,
            }),
        };
        if let Some(event) = event {
            self.data.groups[g].modlog_push(now(), event);
        }
    }

    /// ADR-065: our pin counts once its echo shows where it landed in the
    /// queue. It was applied optimistically when queued, so equality with
    /// the register rather than another register change is the test here.
    fn own_pin_echo(
        &mut self,
        g: usize,
        device: Ed25519Key,
        target: Option<Ref>,
        author: Option<Ed25519Key>,
        at: u64,
    ) {
        let Some(sender) = self.data.groups[g].owner(&device) else {
            return;
        };
        let consistent = match (target, author) {
            (Some(r), Some(a)) => r.theirs == (a != sender),
            (None, None) => true,
            _ => false,
        };
        if !consistent
            || self.data.groups[g].main_admin() != Some(sender)
            || at.saturating_sub(now()) > crate::engine::PIN_CLOCK_AHEAD
        {
            return;
        }
        let own = self.identity_key();
        let new = Self::pin_write(sender, target.zip(author), at, &own);
        self.modlog_heard_pin(g, sender, new);
    }

    /// ADR-065: a verified pin write heard from the relay is logged when it
    /// wins the heard register; an unpin names what that register held.
    fn modlog_heard_pin(&mut self, g: usize, sender: Ed25519Key, new: crate::data::Pin) {
        let own = self.identity_key();
        let group = &mut self.data.groups[g];
        // Data from 0.62.0 has none yet: the first unpin then goes without
        // its target, as ADR-065 allows.
        let previous = group.pin_heard.and_then(|pin| pin.target);
        if crate::data::apply_pin(&mut group.pin_heard, new, &own) {
            self.modlog_pin(g, sender, new, previous);
        }
    }

    /// What a member wrote in group `g`.
    pub(super) fn group_body(&mut self, g: usize, device: Ed25519Key, body: Body) {
        // ADR-075: a channel post is read as its inner post, channel known.
        let (body, posted_in) = match body {
            Body::InChannel { channel, body } => match proto::channel_post(&channel, &body) {
                Ok(post) => (post, Some(channel)),
                Err(_) => return,
            },
            body => (body, None),
        };
        if matches!(
            body,
            Body::GroupChannels { .. }
                | Body::GroupChannelsV2 { .. }
                | Body::GroupLabels { .. }
                | Body::ChannelRules { .. }
        ) {
            if !self.removed() {
                self.take_register(g, device, body, true);
            }
            return;
        }
        if device == self.me() {
            match body {
                Body::GroupRoster { ref roster } => self.roster_echo(g, roster),
                Body::Pin { target, author, at } => {
                    self.own_pin_echo(g, device, target, author, at)
                }
                Body::GroupPack {
                    group,
                    seq,
                    device: writer,
                    pack,
                } if group == self.data.groups[g].id && writer == device => {
                    self.own_pack_echo(g, (seq, writer, pack))
                }
                _ => {}
            }
            return;
        }
        if self.removed() || self.data.groups[g].left {
            return;
        }
        // ADR-028: a device speaks for its member; ours for us.
        let Some(sender) = self.data.groups[g].owner(&device) else {
            return;
        };
        self.seen_on_new_queue(g, &device);
        let own = self.identity_key();
        let mine = sender == own;
        // The admin's roster and device lists still count from our primary.
        let change = matches!(
            body,
            Body::Edit { .. } | Body::React { .. } | Body::GroupLeave { .. }
        );
        if mine && change {
            // shortcut: edits, deletes and reactions from our other devices
            // are not mirrored in groups; mirror them if people miss them.
            return;
        }
        // ADR-078: a member blocked here writes nothing any more, the same
        // first-read rule as a mute. Keys, rosters and moderation pass.
        if self.data.group_blocked.contains(&sender)
            && matches!(
                body,
                Body::Message { .. }
                    | Body::Poll { .. }
                    | Body::Vote { .. }
                    | Body::PollClose { .. }
                    | Body::Event { .. }
                    | Body::Rsvp { .. }
                    | Body::EventChange { .. }
                    | Body::Edit { .. }
                    | Body::React { .. }
                    | Body::File { .. }
                    | Body::GroupProfile { .. }
            )
        {
            return;
        }
        // ADR-042, amendment 5: first-read time decides. Content of a muted
        // member never enters the visible history, while GroupLeave and the
        // author's own Delete still do. Expired writes naturally stop hiding.
        if Self::member_muted(&self.data.groups[g], &sender, now())
            && matches!(
                body,
                Body::Message { .. }
                    | Body::Poll { .. }
                    | Body::Vote { .. }
                    | Body::PollClose { .. }
                    | Body::Event { .. }
                    | Body::Rsvp { .. }
                    | Body::EventChange { .. }
                    | Body::Edit { .. }
                    | Body::React { .. }
                    | Body::File { .. }
                    | Body::ModDelete { .. }
                    | Body::ModMute { .. }
                    | Body::GroupProfile { .. }
            )
        {
            return;
        }
        if matches!(
            body,
            Body::Poll { .. } | Body::Event { .. } | Body::File { index: 0, .. }
        ) && posted_in.is_some_and(|id| self.data.groups[g].restricted(id, sender))
        {
            return;
        }
        match body {
            Body::Message {
                id,
                expires_in,
                reply_to,
                text,
                ..
            } => {
                let at = now();
                let group = &self.data.groups[g];
                if group
                    .messages
                    .iter()
                    .any(|m| m.id == Some(id) && (m.author == Some(sender) || (m.mine && mine)))
                {
                    return;
                }
                let parent = reply_to.and_then(|r| crate::data::quote_row(&group.messages, r.id));
                let parent_channel = parent.map(|row| group.messages[row].channel);
                let mut reply_to = reply_to;
                let mut reply_author =
                    reply_to.and_then(|r| crate::data::bind_quote(&group.messages, r.id));
                let channel = match posted_in {
                    Some(channel) => {
                        // ADR-074: the post's channel wins over the quote; a conflicting
                        // reply is text only and must never bind later.
                        if parent_channel.is_some_and(|parent| parent != channel) {
                            reply_to = None;
                            reply_author = None;
                        }
                        channel
                    }
                    None => parent_channel.unwrap_or(proto::GENERAL_CHANNEL),
                };
                let thread_only = group.restricted(channel, sender);
                if thread_only
                    && !reply_to.is_some_and(|r| {
                        super::threads::valid_reply(&group.messages, channel, r.id)
                    })
                {
                    return;
                }
                let mention = !mine && {
                    let ours: Vec<Ed25519Key> =
                        (0..self.cores.len()).map(|s| self.key_of(s)).collect();
                    group_mention_alert(
                        &self.data.groups[g],
                        &ours,
                        &self.data.nickname,
                        &sender,
                        &text,
                    )
                };
                let group = &mut self.data.groups[g];
                group.messages.push(Msg {
                    mine,
                    text,
                    at,
                    expires_at: expires_in.map(|s| at + u64::from(s)),
                    status: if mine { Status::Sent } else { Status::Received },
                    file: None,
                    poll: None,
                    event: None,
                    author: (!mine).then_some(sender),
                    id: Some(id),
                    channel,
                    reply_to,
                    reply_author,
                    thread_only,
                    unfetched: !mine,
                    group_unfetched: !mine,
                    once: None,
                    ..Default::default()
                });
                group.clear_ambiguous_reactions(id);
                if mine || self.apply_mod_tombstone(g, sender, id) {
                    return;
                }
                if !self.group_feed_open(g, channel) {
                    self.data.groups[g].add_channel_unread(channel);
                }
                if !self.group_channel_muted(g, &channel) || mention {
                    self.push_group_alert(g, Some(channel));
                }
            }
            Body::Poll {
                id,
                expires_in,
                question,
                options,
                multi,
                ..
            } => {
                let channel = posted_in.unwrap_or(proto::GENERAL_CHANNEL);
                let at = now();
                let group = &mut self.data.groups[g];
                if group
                    .messages
                    .iter()
                    .any(|m| m.id == Some(id) && (m.author == Some(sender) || (m.mine && mine)))
                {
                    return;
                }
                group.messages.push(Msg {
                    mine,
                    text: question,
                    at,
                    expires_at: expires_in.map(|s| at + u64::from(s)),
                    status: if mine { Status::Sent } else { Status::Received },
                    file: None,
                    author: (!mine).then_some(sender),
                    id: Some(id),
                    channel,
                    poll: Some(Poll::new(options, multi, expires_in)),
                    event: None,
                    once: None,
                    ..Default::default()
                });
                group.clear_ambiguous_reactions(id);
                if mine || self.apply_mod_tombstone(g, sender, id) {
                    return;
                }
                if !self.group_feed_open(g, channel) {
                    self.data.groups[g].add_channel_unread(channel);
                }
                if !self.group_channel_muted(g, &channel) {
                    self.push_group_alert(g, Some(channel));
                }
            }
            Body::Event {
                id,
                expires_in,
                title,
                starts_at,
                duration,
                place,
                ..
            } => {
                let channel = posted_in.unwrap_or(proto::GENERAL_CHANNEL);
                if !event_time_ok(starts_at, now()) {
                    return;
                }
                let at = now();
                let group = &mut self.data.groups[g];
                if group
                    .messages
                    .iter()
                    .any(|m| m.id == Some(id) && (m.author == Some(sender) || (m.mine && mine)))
                {
                    return;
                }
                group.messages.push(Msg {
                    mine,
                    text: title,
                    at,
                    expires_at: expires_in.map(|s| at + u64::from(s)),
                    status: if mine { Status::Sent } else { Status::Received },
                    file: None,
                    poll: None,
                    event: Some(EventData::new(starts_at, duration, place, expires_in)),
                    author: (!mine).then_some(sender),
                    id: Some(id),
                    channel,
                    once: None,
                    ..Default::default()
                });
                group.clear_ambiguous_reactions(id);
                if mine || self.apply_mod_tombstone(g, sender, id) {
                    return;
                }
                if !self.group_feed_open(g, channel) {
                    self.data.groups[g].add_channel_unread(channel);
                }
                if !self.group_channel_muted(g, &channel) {
                    self.push_group_alert(g, Some(channel));
                }
            }
            Body::Rsvp {
                target,
                author,
                answer,
                seq,
            } => {
                if target.theirs != (author != sender) {
                    return;
                }
                let group = &mut self.data.groups[g];
                let Some(row) = group.event_row(author, target.id, own, now()) else {
                    return;
                };
                let channel = group.messages[row].channel;
                let notify = author == own
                    && !mine
                    && answer != proto::RSVP_WITHDRAW
                    && !muted(group.muted_until)
                    && !group.channel_muted(&channel);
                let Some(event) = group.messages[row].event.as_mut() else {
                    return;
                };
                if event.set_rsvp(Rsvp {
                    member: sender,
                    device,
                    seq,
                    answer,
                }) == Ok(true)
                    && notify
                {
                    self.push_group_alert(g, Some(channel));
                }
            }
            Body::EventChange { id, seq, change } => {
                let valid = match &change {
                    EventUpdate::Time { starts_at, .. } => event_time_ok(*starts_at, now()),
                    EventUpdate::Cancel => true,
                };
                if !valid {
                    return;
                }
                let mut applied = false;
                let mut notify = false;
                let mut author = None;
                let mut changed_in = proto::GENERAL_CHANNEL;
                {
                    let group = &mut self.data.groups[g];
                    if let Some(row) = group.event_row(sender, id, own, now())
                        && let Some(event) = group.messages[row].event.as_mut()
                    {
                        applied = event.apply_change(device, seq, &change);
                        let channel = group.messages[row].channel;
                        changed_in = channel;
                        notify = applied
                            && !mine
                            && !muted(group.muted_until)
                            && !group.channel_muted(&channel);
                        author = group.messages[row].author;
                    }
                }
                if applied {
                    self.sync_event_reminders(g, id, author);
                    if notify {
                        self.push_group_alert(g, Some(changed_in));
                    }
                }
            }
            Body::Vote {
                target,
                author,
                choices,
                seq,
            } => {
                if target.theirs != (author != sender) {
                    return;
                }
                let group = &mut self.data.groups[g];
                let Some(row) = group.poll_row(author, target.id, own, now()) else {
                    return;
                };
                let channel = group.messages[row].channel;
                let notify = author == own
                    && !mine
                    && !choices.is_empty()
                    && !muted(group.muted_until)
                    && !group.channel_muted(&channel);
                let Some(poll) = group.messages[row].poll.as_mut() else {
                    return;
                };
                if poll.set_ballot(Ballot {
                    member: sender,
                    device,
                    seq,
                    choices,
                }) == Ok(true)
                    && notify
                {
                    self.push_group_alert(g, Some(channel));
                }
            }
            Body::PollClose { id } => {
                let group = &mut self.data.groups[g];
                if let Some(row) = group.poll_row(sender, id, own, now())
                    && let Some(poll) = &mut group.messages[row].poll
                {
                    poll.closed = true;
                }
            }
            // shortcut: a document sent from another device of ours does not
            // show here; mirror it as chats do (`own_copy`) if people miss it.
            body @ Body::File { .. } => {
                let file = match &body {
                    Body::File { id, .. } => *id,
                    _ => 0,
                };
                if mine {
                    return;
                }
                if self
                    .data
                    .take_group_chunk(g, sender, posted_in, body, now())
                {
                    let channel = self.data.groups[g]
                        .messages
                        .iter()
                        .rev()
                        .find(|m| {
                            m.author == Some(sender)
                                && m.file.as_ref().is_some_and(|f| f.id == file)
                        })
                        .map_or(posted_in.unwrap_or(proto::GENERAL_CHANNEL), |m| m.channel);
                    if !self.group_feed_open(g, channel) {
                        self.data.groups[g].add_channel_unread(channel);
                    }
                    if !self.group_channel_muted(g, &channel) {
                        self.push_group_alert(g, Some(channel));
                    }
                }
            }
            Body::GroupRoster { roster } if device == sender => self.take_roster(g, sender, roster),
            Body::GroupAdmins { group, chain }
                if device == sender && group == self.data.groups[g].id =>
            {
                self.hear_admins(g, sender, chain);
            }
            Body::GroupModerators { group, list }
                if device == sender && group == self.data.groups[g].id =>
            {
                self.hear_moderators(g, sender, list);
            }
            Body::ModDelete {
                target,
                author,
                list_no,
            } => self.hear_mod_delete(g, sender, target, author, list_no),
            Body::ModMute {
                member,
                list_no,
                at,
                until,
            } => self.hear_mod_mute(g, sender, member, list_no, at, until),
            // ADR-042: kept by the helpers for when the main admin's goodbye comes.
            Body::GroupResign { group, resign }
                if device == sender
                    && group == self.data.groups[g].id
                    && self.data.groups[g].main_admin() == Some(sender) =>
            {
                self.data.groups[g].resign = Some(resign);
            }
            Body::GroupDevices {
                member,
                list,
                readers,
                ..
            } if device == sender => self.take_member_devices(g, sender, member, list, readers),
            // Edits and deletes reach only the sender's own messages.
            Body::Edit { id, text } => {
                let group = &self.data.groups[g];
                if let Some(row) = group.messages.iter().position(|m| {
                    m.id == Some(id)
                        && m.author == Some(sender)
                        && !m.deleted
                        && m.poll.is_none()
                        && m.event.is_none()
                }) && group.allows_row(&group.messages[row], sender)
                {
                    let thread_only = group.restricted(group.messages[row].channel, sender);
                    let m = &mut self.data.groups[g].messages[row];
                    m.thread_only |= thread_only;
                    m.replace_text(text);
                    m.edited = true;
                }
            }
            Body::Delete { id } => {
                let mut event_deleted = false;
                let mut author = None;
                if let Some(m) = self.data.groups[g].messages.iter_mut().find(|m| {
                    m.id == Some(id)
                        && !m.deleted
                        && (m.author == Some(sender)
                            || (mine && m.mine && (m.poll.is_some() || m.event.is_some())))
                }) {
                    event_deleted = m.event.is_some();
                    author = m.author;
                    m.wipe();
                    self.data.groups[g].reactions.retain(|(x, _, _)| *x != id);
                    self.data.groups[g].prune_poll_outbox(own, now());
                }
                if event_deleted {
                    self.sync_event_reminders(g, id, author);
                }
            }
            Body::React { target, reaction } => {
                if reaction.is_some_and(|r| r >= proto::REACTIONS) {
                    return;
                }
                let group = &mut self.data.groups[g];
                let rows = group
                    .messages
                    .iter()
                    .filter(|m| m.id == Some(target.id))
                    .count();
                // ADR-074: the old reaction frame names no author. Once two
                // rows share an id, no reaction may move to the survivor after
                // the other one expires.
                if rows > 1 {
                    group.clear_ambiguous_reactions(target.id);
                    return;
                }
                if group
                    .messages
                    .iter()
                    .any(|m| m.id == Some(target.id) && !m.deleted)
                {
                    group.set_reaction(target.id, sender, reaction);
                }
            }
            // ADR-064: the main admin of the list we accepted, and no one
            // else. The bar and the line wait for whoever opens the group.
            Body::Pin { target, author, at } => {
                let consistent = match (target, author) {
                    (Some(r), Some(a)) => r.theirs == (a != sender),
                    (None, None) => true,
                    _ => false,
                };
                if !consistent
                    || self.data.groups[g].main_admin() != Some(sender)
                    || at.saturating_sub(now()) > crate::engine::PIN_CLOCK_AHEAD
                {
                    return;
                }
                let new = Self::pin_write(sender, target.zip(author), at, &own);
                self.modlog_heard_pin(g, sender, new);
                if crate::data::apply_pin(&mut self.data.groups[g].pin, new, &own) {
                    let name = self.member_name(g, &sender);
                    self.group_system(
                        g,
                        match new.target {
                            Some(_) => format!("{name} pinned a message"),
                            None => format!("{name} unpinned the message"),
                        },
                    );
                }
            }
            // ADR-069: the main admin of the list we accepted, and no one
            // else; both bindings are checked, not trusted. No history row.
            Body::GroupPack {
                group,
                seq,
                device: writer,
                pack,
            } if group == self.data.groups[g].id && writer == device => {
                self.take_group_pack(g, sender, (seq, writer, pack), true);
            }
            Body::GroupLeave { group } if group == self.data.groups[g].id => {
                self.modlog_left(g, sender);
                let name = self.member_name(g, &sender);
                self.group_system(g, format!("{name} left the group"));
                let me = self.me();
                let admins = self.data.groups[g].admin_keys();
                if admins.first() == Some(&me) {
                    let _ = self.remove_from_group(g, &sender);
                } else if admins.first() == Some(&sender) {
                    // ADR-042, section 4: the next admin takes over with the
                    // main admin's word; the others wait for their move.
                    if admins.get(1) == Some(&me) {
                        self.take_over(g);
                    } else if admins.len() > 1 {
                        self.wait_for_group_move(g);
                    }
                } else {
                    self.wait_for_group_move(g);
                }
            }
            // ADR-067: the write belongs to the member whose device sent it.
            // Both bindings are checked, not trusted; a mismatch is dropped.
            // No history row, unread count or alert comes of it (section 4).
            Body::GroupProfile {
                group,
                seq,
                device: writer,
                nickname,
                icon,
            } if group == self.data.groups[g].id && writer == device => {
                let write = crate::data::ProfileWrite {
                    seq,
                    device: writer,
                    nickname,
                    icon,
                    broadcast: true,
                };
                if self.data.groups[g].apply_profile(sender, write) {
                    self.persist();
                }
            }
            _ => {}
        }
    }

    /// A newer roster, from the admin, signed: new members learn our key.
    fn take_roster(&mut self, g: usize, sender: Ed25519Key, roster: Roster) {
        if sender != roster.admin {
            return;
        }
        // The roster an invite gave us, now read from the queue: it stands.
        if self.data.groups[g]
            .roster
            .as_ref()
            .is_some_and(|r| r.signature == roster.signature)
        {
            self.data.groups[g].unconfirmed = None;
            return;
        }
        // ADR-042, section 6: a rival of our unconfirmed roster that came
        // first wins; it is judged against what ours replaced.
        let rival = self.rival_base(g, &roster);
        let lists = match &rival {
            Some((base, by_main)) => self.roster_lists_from(g, base, &roster, *by_main),
            None => self.roster_lists(g, &roster, false),
        };
        let Some(lists) = lists else {
            return;
        };
        let lost = rival.map(|(base, _)| self.drop_proposal(g, base, roster.no));
        let current = match &lost {
            Some((base, ..)) => Some(base),
            None => self.data.groups[g].roster.as_ref(),
        };
        let before_roster = current.cloned();
        let before_admins = match &lost {
            Some(_) => self.data.groups[g]
                .unconfirmed
                .as_ref()
                .map(|u| u.admins_before.clone())
                .unwrap_or_else(|| self.data.groups[g].admin_keys()),
            None => self.data.groups[g].admin_keys(),
        };
        let after_roster = roster.clone();
        let modlog_events = before_roster.as_ref().map_or_else(Vec::new, |before| {
            settled_modlog_events(before, &before_admins, &after_roster, &lists)
        });
        let had_access = self.group_access(g);
        let losing_member = current.is_some_and(|r| {
            r.members
                .iter()
                .any(|old| !roster.members.iter().any(|new| new.ed25519 == old.ed25519))
        });
        let no = roster.no;
        let me = self.me();
        let before_moderators = self.data.groups[g].moderator_keys();
        self.note_inviter(g, &roster);
        self.data.groups[g].set_roster(roster, &me);
        self.data.groups[g].unconfirmed = None;
        let roster_admin = self.data.groups[g].roster.as_ref().map(|r| r.admin);
        let moves = self.take_admin_lists(g, lists, no);
        let mut modlog_events = modlog_events;
        modlog_events.extend(self.take_moderators(g, no));
        if let Some(by) = roster_admin {
            let after = self.data.groups[g].moderator_keys();
            for member in before_moderators.iter().filter(|k| !after.contains(k)) {
                modlog_events.push(ModLogEvent::ModeratorRemoved {
                    by,
                    member: *member,
                    roster: no,
                });
            }
        }
        self.push_modlog_events(g, modlog_events);
        self.take_mod_actions(g);
        self.drop_pins_if_not_main(g);
        // Who our lost roster added waits for it to be repeated on top.
        if had_access && !self.group_access(g) && lost.is_none() {
            self.lose_group_access(g);
            return;
        }
        if moves {
            self.move_as_main(g);
        } else if losing_member && lost.is_none() && self.data.groups[g].main_admin() != Some(me) {
            self.wait_for_group_move(g);
        }
        self.know_members(g);
        self.replay_pending_keys(g);
        self.share_key(g);
        self.flush_group(g);
        match lost {
            Some((base, mine, list)) => self.repeat_proposal(g, base, mine, list),
            None => self.take_joins(g),
        }
    }

    /// The next member waiting to join, once no roster of ours is on its way.
    fn take_joins(&mut self, g: usize) {
        if self.data.groups[g].proposing() || self.data.groups[g].joins.is_empty() {
            return;
        }
        let (who, reader) = self.data.groups[g].joins.remove(0);
        self.add_to_roster(g, who, reader);
        self.resend_devices(g);
        self.publish_devices(g, who);
    }

    /// Our own roster back from the queue: nothing of its number came
    /// before it, so it stands (ADR-042, section 6).
    fn roster_echo(&mut self, g: usize, roster: &Roster) {
        let confirmed = {
            let group = &self.data.groups[g];
            let Some(current) = group.roster.as_ref() else {
                return;
            };
            if roster.no == current.no && roster.signature == current.signature {
                group.unconfirmed.as_ref().and_then(|u| {
                    let before = u.log_before.clone().or_else(|| u.before.clone())?;
                    let lists: Vec<AdminList> = group
                        .admins
                        .iter()
                        .filter(|l| l.no > before.no && l.no <= current.no)
                        .cloned()
                        .collect();
                    Some((before, u.admins_before.clone(), current.clone(), lists))
                })
            } else {
                None
            }
        };
        if let Some((before, before_admins, after, lists)) = confirmed {
            let events = settled_modlog_events(&before, &before_admins, &after, &lists);
            self.data.groups[g].unconfirmed = None;
            self.push_modlog_events(g, events);
            self.take_joins(g);
            return;
        }
        let exact_without_base = {
            let group = &self.data.groups[g];
            group.unconfirmed.is_some()
                && group.roster.as_ref().is_some_and(|current| {
                    roster.no == current.no && roster.signature == current.signature
                })
        };
        if exact_without_base {
            self.data.groups[g].unconfirmed = None;
            self.take_joins(g);
            return;
        }
        let update = {
            let group = &self.data.groups[g];
            group.roster.as_ref().is_some_and(|current| {
                roster.no < current.no
                    && group
                        .unconfirmed
                        .as_ref()
                        .is_some_and(|u| u.before.as_ref().is_none_or(|b| b.no < roster.no))
            })
        };
        if update {
            let admins = self.data.groups[g].admin_keys_at(roster.no, roster.admin);
            if let Some(u) = self.data.groups[g].unconfirmed.as_mut() {
                u.before = Some(roster.clone());
                u.admins_before = admins;
                u.log_before = Some(roster.clone());
            }
        }
    }

    /// The roster to judge `roster` against when it rivals our unconfirmed
    /// one of the same number, and whether only the main admin may win.
    fn rival_base(&self, g: usize, roster: &Roster) -> Option<(Roster, bool)> {
        let group = &self.data.groups[g];
        let u = group.unconfirmed.as_ref()?;
        let current = group.roster.as_ref()?;
        if roster.no > current.no || roster.signature == current.signature {
            return None;
        }
        match &u.before {
            Some(b) => (b.no.checked_add(1) == Some(roster.no)).then(|| (b.clone(), false)),
            // From an invite we know no roster before ours: only the main
            // admin, who may change anything, outranks it.
            None => {
                let base = Roster {
                    no: current.no.checked_sub(1)?,
                    ..current.clone()
                };
                (roster.no == current.no).then_some((base, true))
            }
        }
    }

    /// Our rosters from `no` on lost: back to `base`. What we had signed, and
    /// our admin list among it, to repeat.
    fn drop_proposal(
        &mut self,
        g: usize,
        base: Roster,
        no: u64,
    ) -> (Roster, Option<Roster>, Option<AdminList>) {
        let me = self.me();
        let group = &mut self.data.groups[g];
        let mine = group.roster.clone().filter(|r| r.admin == me);
        let list = group
            .admins
            .iter()
            .find(|l| l.no >= no && l.signer == me)
            .cloned();
        group.admins.retain(|l| l.no < no);
        (base, mine, list)
    }

    /// ADR-042, section 6: our change lost to another admin's; made again on
    /// top of theirs where it still can be, and said either way.
    fn repeat_proposal(
        &mut self,
        g: usize,
        base: Roster,
        mine: Option<Roster>,
        list: Option<AdminList>,
    ) {
        let Some(lost) = mine else {
            return;
        };
        let winner = self.data.groups[g].roster.as_ref().map(|r| r.admin);
        let name = winner
            .and_then(|k| self.data.groups[g].display_name_of(&k))
            .unwrap_or_else(|| "another admin".into());
        self.group_system(
            g,
            format!("{name} changed the group at the same time; making your change again"),
        );
        let now: Vec<Ed25519Key> = self.data.groups[g]
            .members()
            .iter()
            .map(|m| m.ed25519)
            .collect();
        for m in lost.members.iter().filter(|m| !now.contains(&m.ed25519)) {
            if !base.members.iter().any(|b| b.ed25519 == m.ed25519) {
                self.data.groups[g].joins.push((m.ed25519, m.reader));
            }
        }
        if lost.expires_in != base.expires_in
            && let Err(e) = self.set_group_timer(g, lost.expires_in)
        {
            self.note(e);
        }
        if let Some(l) = list.filter(|l| l.resign.is_none())
            && let Err(e) = self.publish_admins(g, l.admins, None, None)
        {
            self.note(format!("change not applied: {e}"));
        }
        self.take_joins(g);
    }

    /// ADR-042: whether `roster`, signed by `roster.admin`, may follow ours,
    /// with the admin lists heard for it; those lists, oldest first, if so.
    /// `by_main`: only the main admin's will do, as for a move.
    fn roster_lists(&self, g: usize, roster: &Roster, by_main: bool) -> Option<Vec<AdminList>> {
        let current = self.data.groups[g].roster.as_ref()?;
        self.roster_lists_from(g, current, roster, by_main)
    }

    /// As `roster_lists`, against `current` instead of the roster we hold.
    fn roster_lists_from(
        &self,
        g: usize,
        current: &Roster,
        roster: &Roster,
        by_main: bool,
    ) -> Option<Vec<AdminList>> {
        let group = &self.data.groups[g];
        // The admin lists in force at `current`.
        let held: Vec<&AdminList> = group.admins.iter().filter(|l| l.no <= current.no).collect();
        // ADR-042, amendment 4: never more than a step ahead, so nobody takes
        // the last number and freezes the group.
        let ahead = current.no.saturating_add(proto::MAX_ROSTER_STEP);
        if roster.group != group.id
            || roster.no <= current.no
            || roster.no > ahead
            || verify_roster(roster).is_err()
        {
            return None;
        }
        let signer = roster.admin;
        // Lists for rosters we missed, then this roster's own, from its signer.
        let mut heard: Vec<&AdminList> = group
            .pending_admins
            .iter()
            .map(|(_, l)| l)
            .filter(|l| l.no > current.no && (l.no < roster.no || l.signer == signer))
            .filter(|l| l.no <= roster.no)
            .collect();
        heard.sort_by_key(|l| l.no);
        let mut set = held
            .last()
            .map_or_else(|| vec![current.admin], |l| l.admins.clone());
        let mut before = set.clone();
        let mut since = current.no;
        let mut lists: Vec<AdminList> = Vec::new();
        for l in heard {
            if l.no == since || check_admin_change(&group.id, &set, since, l).is_err() {
                continue;
            }
            before = std::mem::replace(&mut set, l.admins.clone());
            since = l.no;
            lists.push(l.clone());
        }
        let own = lists.last().filter(|l| l.no == roster.no);
        let rights = if own.is_some() { &before } else { &set };
        let main = rights.first() == Some(&signer)
            || own.is_some_and(|l| l.resign.is_some() && set.first() == Some(&signer));
        // Review: a chain over missed rosters only from the main admin, so a
        // helper cannot slip in a list that lost its race.
        let gap = lists.iter().any(|l| l.no < roster.no);
        let helper_ok = !by_main
            && !gap
            && rights.contains(&signer)
            && roster.name == current.name
            && roster.expires_in == current.expires_in
            && roster.members.starts_with(&current.members);
        if !(main && !(gap && set.first() != Some(&signer)) || helper_ok) {
            return None;
        }
        // Every admin in force is a member. Before any list the creator
        // alone signs, and a roster of theirs may still be empty.
        let named = set
            .iter()
            .all(|a| roster.members.iter().any(|m| m.ed25519 == *a));
        (named || held.is_empty() && lists.is_empty()).then_some(lists)
    }

    /// ADR-042: takes the lists that came with roster `no` and says what
    /// changed. `true`: we are the main admin and the group must move.
    fn take_admin_lists(&mut self, g: usize, lists: Vec<AdminList>, no: u64) -> bool {
        let me = self.me();
        let group = &mut self.data.groups[g];
        group.pending_admins.retain(|(_, l)| l.no > no);
        if lists.is_empty() {
            return false;
        }
        let old = group.admin_keys();
        group.admins.extend(lists);
        let drop = group.admins.len().saturating_sub(proto::MAX_ADMIN_CHAIN);
        group.admins.drain(..drop);
        group.resign = None;
        let new = group.admin_keys();
        let signer = group.admins.last().map(|l| l.signer).unwrap_or_default();
        if !new.contains(&me) {
            // Out of the role: the token is no longer ours to use.
            group.admin = None;
            group.pending_grant = None;
        }
        let mut lines = Vec::new();
        let handed = old.first() != new.first();
        if handed {
            // Only a main admin who signed the change themselves hands over.
            group.handed_by =
                (new.first() == Some(&me) && old.first() == Some(&signer)).then_some(signer);
        }
        let name = |k: &Ed25519Key| group.display_name_of(k).unwrap_or_else(|| "someone".into());
        match (old.first(), new.first()) {
            (Some(was), Some(main)) if handed && *was == signer => {
                lines.push(format!(
                    "{} handed the group over to {}",
                    name(was),
                    name(main)
                ));
            }
            (_, Some(main)) if handed => {
                lines.push(format!("{} is now the main admin", name(main)));
            }
            _ => {}
        }
        for k in new.iter().skip(1).filter(|k| !old.contains(k)) {
            lines.push(format!("{} made {} an admin", name(&signer), name(k)));
        }
        for k in old.iter().filter(|k| !new.contains(k)) {
            if handed && old.first() == Some(k) {
                continue;
            }
            if *k == signer {
                lines.push(format!("{} stepped down as admin", name(k)));
            } else if old.first() != Some(k) {
                lines.push(format!("{} removed {} as admin", name(&signer), name(k)));
            }
        }
        for l in lines {
            self.group_system(g, l);
        }
        self.take_pending_grant(g);
        let group = &self.data.groups[g];
        // Who knew the token and lost the role: the main admin moves.
        let lost = old.iter().any(|k| !new.contains(k));
        group.main_admin() == Some(me) && lost
    }

    /// ADR-042: we are the main admin and someone who knew the token lost
    /// the role; once we hold it, the group moves without it.
    fn move_as_main(&mut self, g: usize) {
        if self.data.groups[g].admin.is_none() {
            self.data.groups[g].owe_move = true;
            return self.persist_unit();
        }
        self.data.groups[g].owe_move = false;
        self.start_move(g, Vec::new());
        self.persist();
    }

    /// ADR-042: admin lists heard, kept for the roster they come with.
    fn hear_admins(&mut self, g: usize, from: Ed25519Key, chain: Vec<AdminList>) {
        let at = self.data.groups[g].roster.as_ref().map_or(0, |r| r.no);
        let gid = self.data.groups[g].id;
        let pending = &mut self.data.groups[g].pending_admins;
        // Review: a sender's new chain replaces their old one, so a member
        // who floods lists crowds out only their own.
        pending.retain(|(k, _)| *k != from);
        // Of our own number too: a rival roster may bring one (section 6).
        let fresh = chain.into_iter().filter(|l| l.no >= at && l.group == gid);
        pending.extend(fresh.take(proto::MAX_ADMIN_CHAIN).map(|l| (from, l)));
    }

    /// ADR-042, amendment 4: who invited the members `roster` names first:
    /// its signer.
    fn note_inviter(&mut self, g: usize, roster: &Roster) {
        let group = &mut self.data.groups[g];
        for m in &roster.members {
            let new = !group.members().iter().any(|x| x.ed25519 == m.ed25519);
            if new && !group.invited_by.iter().any(|(k, _)| *k == m.ed25519) {
                group.invited_by.push((m.ed25519, roster.admin));
            }
        }
        // Only members are remembered: at most 32.
        let named: Vec<Ed25519Key> = roster.members.iter().map(|m| m.ed25519).collect();
        group.invited_by.retain(|(k, _)| named.contains(k));
    }

    /// ADR-042, amendment 4: whether `from` may give us the queue's token:
    /// the main admin in force while we are not, or whoever handed the group
    /// to us. Nobody who signed themselves out.
    fn token_giver(&self, g: usize, from: &Ed25519Key) -> bool {
        let me = self.me();
        let group = &self.data.groups[g];
        let main = group.main_admin();
        (main == Some(*from) && main != Some(me)) || group.handed_by == Some(*from)
    }

    /// ADR-042: the main admin's token, once a roster names us an admin.
    fn take_pending_grant(&mut self, g: usize) {
        let me = self.me();
        let group = &mut self.data.groups[g];
        let Some((from, no, _)) = &group.pending_grant else {
            return;
        };
        let at = group.roster.as_ref().map_or(0, |r| r.no);
        if *no > at {
            return;
        }
        // Kept until a roster makes us an admin: the token may come first.
        if !group.admin_keys().contains(&me) {
            return;
        }
        let (from, no) = (*from, *no);
        // ADR-042, amendment 4: a token for the same or an older roster never
        // replaces ours, and a main admin who holds one takes no other.
        let main = group.main_admin() == Some(me);
        let stale = group.admin.is_some() && (main || no <= group.admin_no);
        let ok = !stale && self.token_giver(g, &from);
        let group = &mut self.data.groups[g];
        if let Some((_, _, grant)) = group.pending_grant.take().filter(|_| ok) {
            group.admin = Some((grant.queue, grant.token));
            group.admin_no = no;
            if group.owe_move && group.main_admin() == Some(me) {
                self.move_as_main(g);
            }
        }
    }

    /// Keys that came before the roster or device list that names their
    /// sender; those still unnamed wait again.
    fn replay_pending_keys(&mut self, g: usize) {
        let gid = self.data.groups[g].id;
        let pending = std::mem::take(&mut self.data.groups[g].pending_keys);
        for (sender, key) in pending {
            self.group_key_from(sender, Body::GroupKey { group: gid, key });
        }
    }

    fn persist_unit(&mut self) {
        self.persist();
    }

    /// The admin takes `who` out of group `g`: the group moves to a new
    /// queue without them, everyone gets a new reader and a new roster, and
    /// every member starts a new session (ADR-027).
    pub fn remove_from_group(&mut self, g: usize, who: &Ed25519Key) -> Result<(), String> {
        let me = self.me();
        self.main_check(g)
            .map_err(|_| "only the group's main admin removes members")?;
        let group = &self.data.groups[g];
        if *who == me {
            return Err("the admin cannot remove themselves; leave the group instead".into());
        }
        if !group.members().iter().any(|m| m.ed25519 == *who) {
            return Err("not in this group".into());
        }
        // Their linked devices go with them (ADR-028).
        let mut gone = vec![*who];
        for (m, list, _) in &group.member_devices {
            if m == who {
                gone.extend(list.devices.iter().map(|d| d.ed25519).filter(|k| k != who));
            }
        }
        // The move first: it notes every reader in the old queue, theirs too.
        self.start_move(g, gone);
        self.data.groups[g]
            .member_devices
            .retain(|(m, ..)| m != who);
        let name = self.data.groups[g]
            .display_name_of(who)
            .unwrap_or_else(|| "someone".into());
        self.group_system(g, format!("you removed {name}"));
        self.persist();
        Ok(())
    }

    /// Admin: the group moves to a new queue without `gone`, members or
    /// devices; every device that stays gets a reader of the new one.
    fn start_move(&mut self, g: usize, gone: Vec<Ed25519Key>) {
        self.stop_group_writes(g, false);
        let at: Vec<(Ed25519Key, QueueId)> = self.data.groups[g]
            .devices()
            .iter()
            .map(|m| (m.ed25519, m.reader))
            .collect();
        let stay: Vec<Ed25519Key> = self.data.groups[g]
            .devices()
            .iter()
            .map(|m| m.ed25519)
            .filter(|k| !gone.contains(k))
            .collect();
        // Readers asked or made for someone refused one are not asked again.
        let group = &self.data.groups[g];
        let refused: Vec<Ed25519Key> = group
            .invited
            .iter()
            .map(|(k, _)| *k)
            .chain(group.asking.iter().copied())
            .filter(|k| group.refused.contains(&self.person(k)))
            .collect();
        let group = &mut self.data.groups[g];
        match group.moving.as_mut() {
            // Removed while moving: out of the move too.
            Some(m) => {
                m.removed.extend(&gone);
                m.stay.retain(|k| !gone.contains(k));
                m.reinvite.retain(|k| !gone.contains(k));
            }
            None => {
                // Invites not answered yet point at the old queue: they are
                // made again for the new one.
                let mut reinvite: Vec<Ed25519Key> = group
                    .invited
                    .drain(..)
                    .map(|(k, _)| k)
                    .filter(|k| !gone.contains(k) && !refused.contains(k))
                    .collect();
                for k in &group.asking {
                    if !gone.contains(k)
                        && !stay.contains(k)
                        && !reinvite.contains(k)
                        && !refused.contains(k)
                    {
                        reinvite.push(*k);
                    }
                }
                // The move asks again for whole people: nothing waits held.
                group.held.clear();
                group.refused.clear();
                let mut asking = stay.clone();
                asking.extend(&reinvite);
                group.moving = Some(GroupMoving {
                    stay,
                    removed: gone,
                    grants: Vec::new(),
                    old: None,
                    reinvite,
                    at,
                });
                group.asking = asking;
                self.group_connected(g);
            }
        }
    }

    /// `body` to `who`: a contact, one of our devices, or a contact's device.
    fn group_tell(&mut self, who: &Ed25519Key, body: Body) {
        if self.index(who).is_some() {
            if let Err(e) = self.transmit(who, body) {
                self.note(e);
            }
        } else if let Some(c) = self.owner_of_device(who) {
            let key = self.data.contacts[c].key;
            self.transmit_device(&key, *who, body);
        }
    }

    /// Every remaining member has a reader of the new queue: tell them, tell
    /// the removed, delete the old queue, start a new session.
    fn finish_move(&mut self, g: usize) {
        let me = self.me();
        let Some(moving) = self.data.groups[g].moving.clone() else {
            return;
        };
        let Some(old_roster) = self.data.groups[g].roster.clone() else {
            return;
        };
        // ADR-042, amendment 2: those we have no chat with hear of the move
        // through their reader in the old queue.
        let old_readers: Vec<(Ed25519Key, QueueId)> = if moving.at.is_empty() {
            self.data.groups[g]
                .devices()
                .iter()
                .map(|m| (m.ed25519, m.reader))
                .collect()
        } else {
            moving.at.clone()
        };
        let old_at = |k: &Ed25519Key| old_readers.iter().find(|(x, _)| x == k).map(|(_, r)| *r);
        let reader_of = |k: &Ed25519Key| {
            moving
                .grants
                .iter()
                .find(|(x, _)| x == k)
                .map(|(_, r)| r.clone())
        };
        let mut roster = old_roster.clone();
        roster.members = old_roster
            .members
            .iter()
            .filter(|m| !moving.removed.contains(&m.ed25519))
            .filter_map(|m| {
                let r = reader_of(&m.ed25519)?;
                Some(RosterMember {
                    reader: r.send_id,
                    ..m.clone()
                })
            })
            .collect();
        let Some(no) = roster.no.checked_add(1) else {
            return;
        };
        roster.no = no;
        // ADR-042: `admin` names the roster's signer, us.
        roster.admin = me;
        roster.signature = self.core().sign_roster(&roster.signed_bytes());
        // Completing the move settles the roster it was built on too: its
        // echo may still be on its way, but the accepted move already proves
        // which local proposal the group continued from.
        let mut modlog_events = Vec::new();
        if let Some(u) = self.data.groups[g].unconfirmed.clone()
            && let Some(base) = u.log_before.or(u.before)
            && base.no < old_roster.no
        {
            let chain: Vec<AdminList> = self.data.groups[g]
                .admins
                .iter()
                .filter(|l| l.no > base.no && l.no <= old_roster.no)
                .cloned()
                .collect();
            modlog_events.extend(settled_modlog_events(
                &base,
                &u.admins_before,
                &old_roster,
                &chain,
            ));
        }
        let before_admins = self.data.groups[g].admin_keys_at(old_roster.no, old_roster.admin);
        let before_moderators = self.data.groups[g].moderator_keys();
        modlog_events.extend(settled_modlog_events(
            &old_roster,
            &before_admins,
            &roster,
            &[],
        ));
        let group = &mut self.data.groups[g];
        group.waiting_for_move = false;
        group
            .outbox
            .retain(|body| !matches!(body, Body::GroupRoster { .. } | Body::GroupDevices { .. }));
        group.set_roster(roster.clone(), &me);
        group.unconfirmed = None;
        let learned = now();
        let after_moderators = group.moderator_keys();
        for member in before_moderators
            .iter()
            .filter(|k| !after_moderators.contains(k))
        {
            group.modlog_push(
                learned,
                ModLogEvent::ModeratorRemoved {
                    by: roster.admin,
                    member: *member,
                    roster: roster.no,
                },
            );
        }
        for event in modlog_events {
            group.modlog_push(learned, event);
        }
        if let Some(mine) = reader_of(&me) {
            group.reader = Some(mine);
        }
        // Linked devices' readers of the new queue (ADR-028).
        for (_, list, readers) in &mut group.member_devices {
            *readers = list
                .devices
                .iter()
                .filter_map(|d| reader_of(&d.ed25519).map(|r| (d.ed25519, r.send_id)))
                .filter(|(k, _)| *k != list.identity && !moving.removed.contains(k))
                .collect();
        }
        let send_id = group.send_id;
        self.reset_group_members(g, &moving.removed);
        if !self.persist() {
            return self.retry_group_move_later(g);
        }
        let gid = self.data.groups[g].id;
        let chain = self.data.groups[g].admins.clone();
        let mut through_reader = Vec::new();
        for (who, grant) in &moving.grants {
            if *who == me || moving.removed.contains(who) || moving.reinvite.contains(who) {
                continue;
            }
            if !self.has_chat(who) {
                through_reader.push(*who);
            }
            // ADR-042: the lists first, so a new main admin's move is taken.
            if !chain.is_empty() {
                let lists = Body::GroupAdmins {
                    group: gid,
                    chain: chain.clone(),
                };
                self.group_tell_in(g, who, lists, old_at(who));
                if let Some(list) = self.data.groups[g].moderator_list().cloned() {
                    self.group_tell_in(
                        g,
                        who,
                        Body::GroupModerators { group: gid, list },
                        old_at(who),
                    );
                }
            }
            let body = Body::GroupMove {
                roster: roster.clone(),
                send_id,
                reader: grant.clone(),
            };
            self.group_tell_in(g, who, body, old_at(who));
        }
        // ADR-078: the removed who have no chat read their goodbye through
        // the old queue too, so it lives for them as for the others; their
        // readers in it are cut only when it retires.
        for who in moving.removed.iter().filter(|who| !self.has_chat(who)) {
            through_reader.push(*who);
        }
        for who in &moving.reinvite {
            let Some(grant) = reader_of(who) else {
                continue;
            };
            let group = &mut self.data.groups[g];
            group.invited.retain(|(k, _)| k != who);
            group.invited.push((*who, grant.clone()));
            let body = Body::GroupInvite {
                roster: roster.clone(),
                relay_url: group.relay_url.clone(),
                onion_url: group.onion_url.clone(),
                send_id,
                reader: grant,
            };
            if !chain.is_empty() {
                let lists = Body::GroupAdmins {
                    group: gid,
                    chain: chain.clone(),
                };
                self.group_tell(who, lists);
                if let Some(list) = self.data.groups[g].moderator_list().cloned() {
                    self.group_tell(who, Body::GroupModerators { group: gid, list });
                }
            }
            self.group_tell(who, body);
        }
        for who in &moving.removed {
            self.group_tell_in(g, who, Body::GroupLeave { group: gid }, old_at(who));
            if let (Some((group_id, token)), Some(grant)) =
                (self.data.groups[g].admin, reader_of(who))
            {
                self.group_send(
                    g,
                    ClientFrame::RemoveReader {
                        group_id,
                        token,
                        recv_id: grant.recv_id,
                    },
                );
            }
        }
        // ADR-078: their goodbyes are still on their way out, encrypted when
        // the claimed keys arrive; what is left of them here goes once none
        // of that waits any more (the tick sweep).
        for who in &moving.removed {
            if !self.data.evict_pending.iter().any(|(k, _)| k == who) {
                self.data.evict_pending.push((*who, now() + EVICT_WINDOW));
            }
        }
        if let Some((group_id, token)) = moving.old {
            if through_reader.is_empty() {
                self.group_send(g, ClientFrame::DeleteGroup { group_id, token });
            } else {
                // ADR-042, amendment 3: the old queue lives until those told
                // through it spoke on the new one, or a day; the removed lose
                // their readers in it now.
                let mut probe = false;
                for who in &moving.removed {
                    if through_reader.contains(who) {
                        continue;
                    }
                    if let Some(send_id) = old_at(who) {
                        let frame = ClientFrame::RemoveReaderAt {
                            group_id,
                            token,
                            send_id,
                        };
                        probe |= self.group_send(g, frame);
                    }
                }
                self.data.groups[g].retiring = Some(crate::data::Retiring {
                    old: (group_id, token),
                    until: now() + RETIRE_AFTER,
                    waiting: through_reader,
                    probe,
                });
            }
        }
        // ADR-042: the helpers get the new queue's token.
        for helper in self.data.groups[g].admin_keys().into_iter().skip(1) {
            self.send_admin_keys(g, &helper);
        }
        self.data.groups[g].moving = None;
        if !self.persist() {
            self.data.groups[g].moving = Some(moving);
            return self.retry_group_move_later(g);
        }
        self.group_move_retries.remove(&gid);
        self.subscribe_group(g);
        self.share_key(g);
        let members: Vec<Ed25519Key> = self.data.groups[g]
            .members()
            .iter()
            .map(|m| m.ed25519)
            .collect();
        for who in members {
            self.group_devices_changed(who, &[]);
        }
        self.resend_devices(g);
        self.flush_group(g);
    }

    /// Admin: every member's device list again, for those who joined or
    /// moved since it was sent.
    fn resend_devices(&mut self, g: usize) {
        let gid = self.data.groups[g].id;
        let entries = self.data.groups[g].member_devices.clone();
        for (member, list, readers) in entries {
            self.send_group_body(
                g,
                Body::GroupDevices {
                    group: gid,
                    member,
                    list,
                    readers,
                },
            );
        }
    }

    /// Members gone from the roster: their sessions are forgotten and ours
    /// starts again, so they read nothing more.
    fn after_members_left(&mut self, g: usize, gone: &[Ed25519Key]) {
        self.reset_group_members(g, gone);
        self.share_key(g);
        // ADR-078: a member who is no contact anywhere leaves no pairwise
        // session behind either, once they are in no group of ours at all
        // and no goodbye of theirs still waits for a key (the tick sweep).
        for who in gone {
            if !self.data.evict_pending.iter().any(|(k, _)| k == who) {
                self.data.evict_pending.push((*who, now() + EVICT_WINDOW));
            }
        }
        self.persist();
    }

    fn reset_group_members(&mut self, g: usize, gone: &[Ed25519Key]) {
        let gid = self.data.groups[g].id;
        {
            let mut core = self.core();
            for who in gone {
                core.group_forget_member(&gid, who);
            }
        }
        {
            let group = &mut self.data.groups[g];
            group.since.retain(|(k, _)| !gone.contains(k));
            group.shared.retain(|k| !gone.contains(k));
            group.readers.retain(|(k, _)| !gone.contains(k));
            group.member_levels.retain(|(k, _)| !gone.contains(k));
            group.code_lists.retain(|l| !gone.contains(&l.identity));
        }
        self.start_group_session(g);
    }

    /// ADR-065: how a key appears in the moderation log: own key, contact
    /// name, group nickname with a short fingerprint, or the fingerprint.
    fn modlog_name(&self, g: usize, key: &Ed25519Key) -> String {
        if *key == self.identity_key() {
            return "you".into();
        }
        // As the contact list names it, so two "Alex" stay apart (audit
        // 2026-12-07, finding 7).
        if let Some(i) = self.index(key) {
            return self.name(&self.data.contacts[i]);
        }
        let short: String = termchat_core::fingerprint(key).chars().take(11).collect();
        // ADR-067, section 8: for non-contacts the shared resolver's base
        // name, profile nicknames and frozen former names included. The log's
        // own eleven-digit suffix already keeps every collision apart.
        match self.data.groups[g].base_name_of(key) {
            Some(nick) => format!("{nick}·{short}"),
            _ => short,
        }
    }

    /// ADR-042, amendment 5: keep an already verified companion, replacing an
    /// older list for the same admin list.
    fn accept_moderator_list(&mut self, g: usize, list: ModeratorList) {
        let group = &mut self.data.groups[g];
        group
            .moderators
            .retain(|old| old.no != list.no && old.admin_signature != list.admin_signature);
        group.moderators.push(list);
        group.moderators.sort_by_key(|l| l.no);
        while group.moderators.len() > 8 {
            group.moderators.remove(0);
        }
    }

    /// ADR-042, amendment 5: a companion heard outside its roster waits with
    /// its sender, one entry per sender.
    pub(super) fn hear_moderators(&mut self, g: usize, from: Ed25519Key, list: ModeratorList) {
        if verify_moderators(&list).is_err() || list.moderators.len() > 32 {
            return;
        }
        let Some(group) = self.data.groups.get_mut(g) else {
            return;
        };
        if list.group != group.id || !group.members().iter().any(|m| m.ed25519 == from) {
            return;
        }
        group
            .pending_moderators
            .retain(|(sender, _)| *sender != from);
        group.pending_moderators.push((from, list));
        while group.pending_moderators.len() > 16 {
            group.pending_moderators.remove(0);
        }
    }

    /// ADR-042, amendment 5: companions whose roster is here now. Only the
    /// main administrator of the preceding role state may replace the set,
    /// and only entries that are still ordinary members take effect.
    fn take_moderators(&mut self, g: usize, no: u64) -> Vec<ModLogEvent> {
        let mut ready = Vec::new();
        {
            let group = &mut self.data.groups[g];
            let mut left = Vec::new();
            for (sender, list) in group.pending_moderators.drain(..) {
                match list.no <= no {
                    true => ready.push((sender, list)),
                    false => left.push((sender, list)),
                }
            }
            group.pending_moderators = left;
        }
        ready.sort_by_key(|(_, list)| list.no);
        let mut events = Vec::new();
        for (sender, list) in ready {
            let group = &self.data.groups[g];
            if list.no != no
                || !group
                    .admins
                    .iter()
                    .any(|admin| admin.signature == list.admin_signature)
            {
                continue;
            }
            let Some(fallback) = group.roster.as_ref().map(|r| r.admin) else {
                continue;
            };
            let before_admins = group.admin_keys_at(list.no.saturating_sub(1), fallback);
            if before_admins.first() != Some(&list.signer) || sender != list.signer {
                continue;
            }
            let old = group.moderator_keys();
            self.accept_moderator_list(g, list);
            let new = self.data.groups[g].moderator_keys();
            for member in new.iter().filter(|k| !old.contains(k)) {
                events.push(ModLogEvent::ModeratorMade {
                    by: sender,
                    member: *member,
                    roster: no,
                });
            }
            for member in old.iter().filter(|k| !new.contains(k)) {
                events.push(ModLogEvent::ModeratorRemoved {
                    by: sender,
                    member: *member,
                    roster: no,
                });
            }
        }
        let group = &mut self.data.groups[g];
        group.pending_moderators.retain(|(_, list)| list.no > no);
        events
    }

    /// ADR-042, amendment 5: apply one verified removal. A missing target is
    /// remembered as a bounded tombstone so a late message is wiped on entry.
    fn apply_mod_delete(
        &mut self,
        g: usize,
        by: Ed25519Key,
        target: Ref,
        author: Ed25519Key,
        list_no: u64,
    ) -> bool {
        let learned = now();
        let own = self.identity_key();
        let mut changed = false;
        {
            let group = &mut self.data.groups[g];
            if let Some(msg) = group.messages.iter_mut().find(|msg| {
                msg.id == Some(target.id) && msg.author.unwrap_or(own) == author && !msg.deleted
            }) {
                msg.wipe();
                msg.removed_by = Some(by);
                group.reactions.retain(|(id, _, _)| *id != target.id);
                group.prune_poll_outbox(own, learned);
                changed = true;
            } else if !group.messages.iter().any(|msg| {
                msg.id == Some(target.id) && msg.author.unwrap_or(own) == author && msg.deleted
            }) {
                group.mod_tombstones.retain(|t| {
                    t.learned_at.saturating_add(14 * 24 * 3600) > learned
                        && !(t.author == author && t.id == target.id)
                });
                group.mod_tombstones.push(ModTombstone {
                    author,
                    id: target.id,
                    by,
                    list_no,
                    learned_at: learned,
                });
                while group.mod_tombstones.len() > 128 {
                    group.mod_tombstones.remove(0);
                }
                changed = true;
            }
        }
        if changed {
            self.data.groups[g].modlog_push(
                learned,
                ModLogEvent::MessageRemoved {
                    by,
                    author,
                    target: (target.id, author),
                    list_no,
                },
            );
            let author = (author != own).then_some(author);
            self.sync_event_reminders(g, target.id, author);
        }
        changed
    }

    /// ADR-042, amendment 5: a late message matching a removal tombstone is
    /// wiped before it can notify or become unread.
    /// `true` when the message was wiped.
    fn apply_mod_tombstone(&mut self, g: usize, author: Ed25519Key, id: u64) -> bool {
        let hit = self.data.groups[g]
            .mod_tombstones
            .iter()
            .find(|t| t.author == author && t.id == id)
            .copied();
        let Some(hit) = hit else {
            return false;
        };
        let own = self.identity_key();
        let removed = {
            let group = &mut self.data.groups[g];
            let Some(msg) = group.messages.iter_mut().find(|msg| {
                msg.id == Some(id) && msg.author.unwrap_or(own) == author && !msg.deleted
            }) else {
                return false;
            };
            let was_event = msg.event.is_some();
            msg.wipe();
            msg.removed_by = Some(hit.by);
            group.reactions.retain(|(x, _, _)| *x != id);
            group.prune_poll_outbox(own, now());
            was_event
        };
        if removed {
            self.sync_event_reminders(g, id, (author != own).then_some(author));
        }
        true
    }

    /// ADR-042, amendment 5: apply one mute write when it wins the register:
    /// first `at`, then the writer key; on the same key a mute beats an
    /// unmute, and between two mutes the later `until` wins.
    fn apply_mod_mute(
        &mut self,
        g: usize,
        by: Ed25519Key,
        member: Ed25519Key,
        list_no: u64,
        at: u64,
        until: Option<u64>,
    ) -> bool {
        let write = MuteWrite {
            member,
            by,
            list_no,
            at,
            until,
        };
        let wins = match self.data.groups[g].mute_of(&member) {
            None => true,
            Some(old) => {
                (write.at, write.by) > (old.at, old.by)
                    || (write.at == old.at
                        && write.by == old.by
                        && match (write.until, old.until) {
                            (Some(new), Some(old_end)) => new > old_end,
                            (Some(_), None) => true,
                            _ => false,
                        })
            }
        };
        if !wins {
            return false;
        }
        let learned = now();
        let group = &mut self.data.groups[g];
        group.mutes.retain(|old| old.member != member);
        group.mutes.push(write);
        group.mutes.sort_by_key(|m| m.member);
        let event = match until {
            Some(end) => ModLogEvent::MemberMuted {
                by,
                member,
                seconds: end.saturating_sub(at),
                list_no,
            },
            None => ModLogEvent::MemberUnmuted {
                by,
                member,
                list_no,
            },
        };
        self.data.groups[g].modlog_push(learned, event);
        true
    }

    /// ADR-042, amendment 5: validate and apply a removal heard in the group.
    fn hear_mod_delete(
        &mut self,
        g: usize,
        sender: Ed25519Key,
        target: Ref,
        author: Ed25519Key,
        list_no: u64,
    ) {
        if self.hold_mod(
            g,
            sender,
            Body::ModDelete {
                target,
                author,
                list_no,
            },
        ) {
            return;
        }
        let group = &self.data.groups[g];
        if list_no != group.current_admin_no()
            || target.theirs != (author != sender)
            || !Self::can_moderate(group, &sender, &author)
        {
            return;
        }
        if self.apply_mod_delete(g, sender, target, author, list_no) {
            self.persist();
        }
    }

    /// ADR-042, amendment 5: validate and apply a mute write heard in the
    /// group. Writes implausibly ahead of this device's clock are dropped.
    fn hear_mod_mute(
        &mut self,
        g: usize,
        sender: Ed25519Key,
        member: Ed25519Key,
        list_no: u64,
        at: u64,
        until: Option<u64>,
    ) {
        if self.hold_mod(
            g,
            sender,
            Body::ModMute {
                member,
                list_no,
                at,
                until,
            },
        ) {
            return;
        }
        let group = &self.data.groups[g];
        let clock_now = now();
        if list_no != group.current_admin_no()
            || !Self::can_moderate(group, &sender, &member)
            || !group.members().iter().any(|m| m.ed25519 == member)
            || at > clock_now.saturating_add(crate::engine::PIN_CLOCK_AHEAD)
            || proto::check_mute_time(at, until).is_err()
        {
            return;
        }
        if self.apply_mod_mute(g, sender, member, list_no, at, until) {
            self.persist();
            // Our own unmute releases what the mute held in the outbox.
            if until.is_none() && member == self.me() {
                self.flush_group(g);
            }
        }
    }

    /// ADR-042, amendment 5: an action naming a future admin list waits for
    /// it, at most 16 per group, the oldest dropped first. `true` when held.
    fn hold_mod(&mut self, g: usize, sender: Ed25519Key, body: Body) -> bool {
        let list_no = match &body {
            Body::ModDelete { list_no, .. } | Body::ModMute { list_no, .. } => *list_no,
            _ => return false,
        };
        let group = &mut self.data.groups[g];
        if list_no <= group.current_admin_no() {
            return false;
        }
        if !group
            .pending_mod
            .iter()
            .any(|held| *held == (sender, body.clone()))
        {
            group.pending_mod.push((sender, body));
            while group.pending_mod.len() > 16 {
                group.pending_mod.remove(0);
            }
            self.persist();
        }
        true
    }

    /// ADR-042, amendment 5: held actions whose admin list is here now are
    /// checked and applied; those under an older list are dropped there.
    fn take_mod_actions(&mut self, g: usize) {
        let current = self.data.groups[g].current_admin_no();
        let held = std::mem::take(&mut self.data.groups[g].pending_mod);
        for (sender, body) in held {
            match body {
                Body::ModDelete {
                    target,
                    author,
                    list_no,
                } if list_no <= current => self.hear_mod_delete(g, sender, target, author, list_no),
                Body::ModMute {
                    member,
                    list_no,
                    at,
                    until,
                } if list_no <= current => {
                    self.hear_mod_mute(g, sender, member, list_no, at, until);
                }
                other => self.data.groups[g].pending_mod.push((sender, other)),
            }
        }
    }

    /// ADR-042, amendment 5: admins rank above moderators and moderators
    /// above ordinary members. Ineligible moderator entries count as nobody.
    fn moderation_rank(group: &Group, key: &Ed25519Key) -> u8 {
        if group.admin_keys().contains(key) {
            2
        } else if group.moderator_keys().contains(key) {
            1
        } else {
            0
        }
    }

    /// ADR-042, amendment 5: a moderator acts only on ordinary members; an
    /// admin also acts on moderators. Nobody acts on an admin or on self.
    fn can_moderate(group: &Group, actor: &Ed25519Key, target: &Ed25519Key) -> bool {
        actor != target
            && Self::moderation_rank(group, actor) > Self::moderation_rank(group, target)
    }

    /// ADR-042, amendment 5: whether key `member` currently has the role.
    pub fn is_moderator(&self, g: usize, member: &Ed25519Key) -> bool {
        self.data
            .groups
            .get(g)
            .is_some_and(|group| group.moderator_keys().contains(member))
    }

    /// ADR-042, amendment 5: the main admin makes an ordinary member a
    /// moderator. The list is complete, signed for the exact admin list and
    /// distributed with the same roster.
    pub fn make_moderator(&mut self, g: usize, who: &Ed25519Key) -> Result<(), String> {
        let me = self.me();
        let group = self.data.groups.get(g).ok_or("no such group")?;
        if group.left || group.main_admin() != Some(me) {
            return Err("only the main admin".into());
        }
        if group.admin_keys().contains(who) || !group.members().iter().any(|m| m.ed25519 == *who) {
            return Err("choose an ordinary member".into());
        }
        let mut keys = group.moderator_keys();
        if keys.contains(who) {
            return Err("already a moderator".into());
        }
        keys.push(*who);
        keys.sort();
        let admins = group.admin_keys();
        self.publish_admins_full(g, admins, None, None, Some(keys))
            .map(|_| ())
    }

    /// ADR-042, amendment 5: the main admin takes the role back; the member
    /// stays in the group.
    pub fn remove_moderator(&mut self, g: usize, who: &Ed25519Key) -> Result<(), String> {
        let me = self.me();
        let group = self.data.groups.get(g).ok_or("no such group")?;
        if group.left || group.main_admin() != Some(me) {
            return Err("only the main admin".into());
        }
        let mut keys = group.moderator_keys();
        if !keys.contains(who) {
            return Err("not a moderator".into());
        }
        keys.retain(|k| k != who);
        let admins = group.admin_keys();
        self.publish_admins_full(g, admins, None, None, Some(keys))
            .map(|_| ())
    }

    /// ADR-042, amendment 5: the caller may delete this other member's
    /// message for everyone. Text and polls are covered; files are not.
    pub fn can_mod_delete(&self, g: usize, m: usize) -> bool {
        let Some(group) = self.data.groups.get(g) else {
            return false;
        };
        let Some(msg) = group.messages.get(m) else {
            return false;
        };
        let Some(author) = msg.author else {
            return false;
        };
        !msg.mine
            && !msg.deleted
            && msg.file.is_none()
            && msg.id.is_some()
            && Self::can_moderate(group, &self.me(), &author)
    }

    /// ADR-042, amendment 5: queue deletion of another member's message.
    pub fn mod_delete_message(&mut self, g: usize, m: usize) -> Result<(), String> {
        if !self.can_mod_delete(g, m) {
            return Err("not allowed".into());
        }
        let me = self.me();
        let group = &self.data.groups[g];
        let msg = &group.messages[m];
        let id = msg.id.ok_or("not sent yet")?;
        let author = msg.author.unwrap_or(me);
        let list_no = group.current_admin_no();
        let target = Ref {
            id,
            theirs: !msg.mine,
        };
        self.apply_mod_delete(g, me, target, author, list_no);
        self.send_group_body(
            g,
            Body::ModDelete {
                target,
                author,
                list_no,
            },
        );
        Ok(())
    }

    /// ADR-042, amendment 5: the local caller may mute this member.
    pub fn can_mute_member(&self, g: usize, who: &Ed25519Key) -> bool {
        self.data
            .groups
            .get(g)
            .is_some_and(|group| Self::can_moderate(group, &self.me(), who))
    }

    /// ADR-042, amendment 5: queue a mute of exactly one hour, one day or
    /// seven days, applied locally as the sender's own write.
    pub fn mute_member(&mut self, g: usize, who: &Ed25519Key, seconds: u64) -> Result<(), String> {
        if ![proto::MUTE_HOUR, proto::MUTE_DAY, proto::MUTE_WEEK].contains(&seconds) {
            return Err("choose 1 hour, 1 day or 7 days".into());
        }
        if !self.can_mute_member(g, who) {
            return Err("not allowed".into());
        }
        let list_no = self.data.groups[g].current_admin_no();
        let now = now();
        let at = self.data.groups[g]
            .mute_of(who)
            .map_or(now, |old| now.max(old.at.saturating_add(1)));
        let until = Some(at.saturating_add(seconds));
        self.apply_mod_mute(g, self.me(), *who, list_no, at, until);
        self.send_group_body(
            g,
            Body::ModMute {
                member: *who,
                list_no,
                at,
                until,
            },
        );
        Ok(())
    }

    /// ADR-042, amendment 5: queue an unmute, represented by `until: None`.
    pub fn unmute_member(&mut self, g: usize, who: &Ed25519Key) -> Result<(), String> {
        if !self.can_mute_member(g, who) {
            return Err("not allowed".into());
        }
        let list_no = self.data.groups[g].current_admin_no();
        let now = now();
        let at = self.data.groups[g]
            .mute_of(who)
            .map_or(now, |old| now.max(old.at.saturating_add(1)));
        self.apply_mod_mute(g, self.me(), *who, list_no, at, None);
        self.send_group_body(
            g,
            Body::ModMute {
                member: *who,
                list_no,
                at,
                until: None,
            },
        );
        Ok(())
    }

    /// ADR-042, amendment 5: whether `member` is muted by the current local
    /// register. A missing `until` is an unmute, never an endless mute.
    pub(super) fn member_muted(group: &Group, member: &Ed25519Key, at: u64) -> bool {
        group
            .mute_of(member)
            .and_then(|m| m.until)
            .is_some_and(|until| until > at)
    }

    /// ADR-042, amendment 5: our own mute deadline, for the input area.
    pub fn group_own_muted_until(&self, g: usize) -> Option<u64> {
        let own = self.identity_key();
        let group = self.data.groups.get(g)?;
        match Self::member_muted(group, &own, now()) {
            true => group.mute_of(&own).and_then(|m| m.until),
            false => None,
        }
    }

    /// ADR-065: display-ready moderation rows, newest first.
    pub fn group_modlog(&self, g: usize) -> Vec<ModLogRow> {
        let Some(group) = self.data.groups.get(g) else {
            return Vec::new();
        };
        group
            .modlog
            .iter()
            .rev()
            .map(|row| {
                let name = |key: &Ed25519Key| self.modlog_name(g, key);
                let unknown = || "attribution not verified".to_string();
                let (actor, action, subject, uncertain) = match row.event.clone() {
                    ModLogEvent::Added { by, member, .. } => (
                        by.map_or_else(unknown, |k| name(&k)),
                        "added".to_string(),
                        Some(name(&member)),
                        by.is_none(),
                    ),
                    ModLogEvent::Removed { by, member, .. } => (
                        by.map_or_else(unknown, |k| name(&k)),
                        "removed from the member list".to_string(),
                        Some(name(&member)),
                        by.is_none(),
                    ),
                    ModLogEvent::Left { member, .. } => {
                        (name(&member), "left".to_string(), None, false)
                    }
                    ModLogEvent::AdminMade { by, member, .. } => (
                        name(&by),
                        "gave the admin role to".to_string(),
                        Some(name(&member)),
                        false,
                    ),
                    ModLogEvent::AdminRemoved { by, member, .. } => (
                        name(&by),
                        "took the admin role from".to_string(),
                        Some(name(&member)),
                        false,
                    ),
                    ModLogEvent::AdminSteppedDown { member, .. } => (
                        name(&member),
                        "stepped down as an admin".to_string(),
                        None,
                        false,
                    ),
                    ModLogEvent::AdminHandedOver { by, successor, .. } => (
                        name(&by),
                        "handed the group over to".to_string(),
                        Some(name(&successor)),
                        false,
                    ),
                    ModLogEvent::MainAdminSucceeded {
                        previous,
                        successor,
                        ..
                    } => (
                        name(&successor),
                        "became the main admin after".to_string(),
                        Some(name(&previous)),
                        false,
                    ),
                    ModLogEvent::MessagePinned { by, target, .. } => (
                        name(&by),
                        "pinned a message by".to_string(),
                        Some(name(&target.1)),
                        false,
                    ),
                    ModLogEvent::MessageUnpinned { by, target, .. } => (
                        name(&by),
                        match target {
                            Some(_) => "unpinned a message by".to_string(),
                            None => "unpinned a message".to_string(),
                        },
                        target.map(|(_, key)| name(&key)),
                        false,
                    ),
                    ModLogEvent::GroupLabelMemberAdded {
                        by, label, member, ..
                    } => (
                        name(&by),
                        format!("added to @{label}"),
                        Some(name(&member)),
                        false,
                    ),
                    ModLogEvent::GroupLabelMemberRemoved {
                        by, label, member, ..
                    } => (
                        name(&by),
                        format!("removed from @{label}"),
                        Some(name(&member)),
                        false,
                    ),
                    ModLogEvent::ChannelRemoved {
                        by, name: channel, ..
                    } => (
                        name(&by),
                        "removed the channel".to_string(),
                        Some(format!("#{channel}")),
                        false,
                    ),
                    ModLogEvent::ChannelCreated {
                        by, name: channel, ..
                    } => (
                        name(&by),
                        "created the channel".to_string(),
                        Some(format!("#{channel}")),
                        false,
                    ),
                    ModLogEvent::ChannelRenamed { by, old, new, .. } => (
                        name(&by),
                        "renamed the channel".to_string(),
                        Some(format!("#{old} → #{new}")),
                        false,
                    ),
                    ModLogEvent::ChannelPosting {
                        by,
                        name: channel,
                        admins_only,
                        ..
                    } => (
                        name(&by),
                        if admins_only {
                            "let only admins post in the channel"
                        } else {
                            "let everyone post in the channel"
                        }
                        .to_string(),
                        Some(format!("#{channel}")),
                        false,
                    ),
                    ModLogEvent::ChannelSlow {
                        by,
                        name: channel,
                        slow,
                        ..
                    } => (
                        name(&by),
                        if slow == 0 {
                            "turned slow mode off in the channel".to_string()
                        } else {
                            format!("set slow mode to {} in the channel", slow_label(slow))
                        },
                        Some(format!("#{channel}")),
                        false,
                    ),
                    ModLogEvent::ChannelSpeaker {
                        by,
                        name: channel,
                        member,
                        speaker,
                        ..
                    } => (
                        name(&by),
                        if speaker {
                            format!("made a speaker in #{channel}")
                        } else {
                            format!("took the speaker role in #{channel} from")
                        },
                        Some(name(&member)),
                        false,
                    ),
                    ModLogEvent::ChannelsReordered { by, .. } => {
                        (name(&by), "reordered the channels".to_string(), None, false)
                    }
                    ModLogEvent::GroupPackSet {
                        by,
                        name: pack,
                        version,
                        short_hash,
                        ..
                    } => (
                        name(&by),
                        "attached the group emoji pack".to_string(),
                        Some(format!("{pack} v{version} ({short_hash})")),
                        false,
                    ),
                    ModLogEvent::GroupPackRemoved { by, .. } => (
                        name(&by),
                        "removed the group emoji pack".to_string(),
                        None,
                        false,
                    ),
                    ModLogEvent::ModeratorMade { by, member, .. } => (
                        name(&by),
                        "gave the moderator role to".to_string(),
                        Some(name(&member)),
                        false,
                    ),
                    ModLogEvent::ModeratorRemoved { by, member, .. } => (
                        name(&by),
                        "took the moderator role from".to_string(),
                        Some(name(&member)),
                        false,
                    ),
                    ModLogEvent::MessageRemoved { by, author, .. } => (
                        name(&by),
                        "removed a message by".to_string(),
                        Some(name(&author)),
                        false,
                    ),
                    ModLogEvent::MemberMuted {
                        by,
                        member,
                        seconds,
                        ..
                    } => (
                        name(&by),
                        format!("muted for {}", crate::engine::span(seconds)),
                        Some(name(&member)),
                        false,
                    ),
                    ModLogEvent::MemberUnmuted { by, member, .. } => {
                        (name(&by), "unmuted".to_string(), Some(name(&member)), false)
                    }
                };
                ModLogRow {
                    at: row.learned_at,
                    actor,
                    action,
                    subject,
                    uncertain,
                }
            })
            .collect()
    }

    /// What a member is called in group `g` (ADR-067): the display name the
    /// shared resolver gives, profile nickname and collision suffix included.
    fn member_name(&self, g: usize, who: &Ed25519Key) -> String {
        self.data.groups[g]
            .display_name_of(who)
            .unwrap_or_else(|| "someone".to_string())
    }

    /// ADR-067: our current profile write in group `g`, for the form:
    /// (nickname, icon), each `None` for the roster/letter fallback.
    pub fn group_profile(&self, g: usize) -> (Option<String>, Option<u8>) {
        let own = self.identity_key();
        match self.data.groups.get(g).and_then(|x| x.profile_of(&own)) {
            Some(w) => (w.nickname.clone(), w.icon),
            None => (None, None),
        }
    }

    /// ADR-067: writes our name and icon in group `g`. An empty nickname is
    /// no group nickname; the write is applied when queued and goes out in
    /// the group like a vote. Saving what already stands writes nothing.
    pub fn set_group_profile(
        &mut self,
        g: usize,
        nickname: Option<String>,
        icon: Option<u8>,
    ) -> Result<(), String> {
        if !self.group_locally_joined(g) {
            return Err("you are not in this group".into());
        }
        let own = self.identity_key();
        let group = &self.data.groups[g];
        if Self::member_muted(group, &own, now()) {
            return Err("you are timed out in this group".into());
        }
        let nickname = nickname
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty());
        if let Some(n) = &nickname {
            proto::check_nickname(n).map_err(|_| "nickname: 1-64 bytes, no control characters")?;
        }
        if icon.is_some_and(|i| i >= proto::GROUP_ICON_COUNT) {
            return Err("no such icon".into());
        }
        let group = &self.data.groups[g];
        let best = group.profile_of(&own).map_or(0, |w| w.seq);
        if group
            .profile_of(&own)
            .is_some_and(|w| w.nickname == nickname && w.icon == icon)
            || (best == 0 && nickname.is_none() && icon.is_none())
        {
            // Saving what already stands is no write at all; in particular
            // the all-default state sends the reset only over a non-default
            // profile (ADR-067, section 10).
            return Ok(());
        }
        // ADR-067, section 3: the Lamport-style next sequence, so a backup
        // restore cannot strand later writes under the group's newer register.
        let seq = best.saturating_add(1).max(now());
        let device = self.me();
        let write = crate::data::ProfileWrite {
            seq,
            device,
            nickname: nickname.clone(),
            icon,
            broadcast: true,
        };
        let body = Body::GroupProfile {
            group: self.data.groups[g].id,
            seq,
            device,
            nickname,
            icon,
        };
        let previous = self.data.groups[g].profile_of(&own).cloned();
        let group = &mut self.data.groups[g];
        group.apply_profile(own, write);
        group.outbox.push(body);
        if !self.persist() {
            let group = &mut self.data.groups[g];
            group.profiles.retain(|(k, _)| *k != own);
            if let Some(old) = previous {
                group.profiles.push((own, old));
            }
            group.outbox.pop();
            self.persist();
            return Err(GROUP_SAVE_FAILED.into());
        }
        self.flush_group(g);
        Ok(())
    }

    /// ADR-030, section 6: a relay that withholds group messages is noticed.
    fn group_gaps(&mut self, g: usize) {
        let Some(group) = self.data.groups.get(g) else {
            return;
        };
        let missed = self.core().group_missed(&group.id);
        let unreadable = self.core().group_unreadable(&group.id);
        let away = self.data.away;
        let group = &mut self.data.groups[g];
        let n = &mut group.unreadable;
        crate::engine::show_unreadable_in(&mut group.messages, n, unreadable);
        // A lost reader says so in its own line (ADR-042, A1).
        let heard = crate::engine::last_heard(&group.messages);
        let why = crate::engine::missing_reason(heard, None, away, false);
        crate::engine::show_missed_in(&mut group.messages, &mut group.missed, missed, why);
    }

    pub(super) fn group_system(&mut self, g: usize, text: String) {
        self.data.groups[g].messages.push(Msg {
            mine: false,
            text,
            at: now(),
            expires_at: None,
            status: Status::System,
            file: None,
            poll: None,
            event: None,
            once: None,
            ..Default::default()
        });
    }

    /// The admin sets group `g`'s disappearing timer: a new roster for all.
    pub fn set_group_timer(&mut self, g: usize, expires_in: Option<u32>) -> Result<(), String> {
        self.main_check(g)
            .map_err(|_| "only the group's main admin sets the timer")?;
        let group = &self.data.groups[g];
        let Some(mut roster) = group.roster.clone() else {
            return Err("the group is not ready yet".into());
        };
        if group.proposing() {
            return Err(ON_ITS_WAY.into());
        }
        let me = self.me();
        roster.expires_in = expires_in;
        roster.no = roster
            .no
            .checked_add(1)
            .ok_or("the group cannot change any more")?;
        roster.admin = me;
        roster.signature = self.core().sign_roster(&roster.signed_bytes());
        let before = self.data.groups[g].roster.clone();
        self.data.groups[g].set_roster(roster.clone(), &me);
        if roster.members.len() > 1 {
            self.data.groups[g].propose(before);
        }
        self.persist();
        if roster.members.len() > 1 {
            self.send_group_body(g, Body::GroupRoster { roster });
        }
        Ok(())
    }

    /// We leave group `g`: the others are told, and it becomes read-only here.
    pub fn leave_group(&mut self, g: usize) -> Result<(), String> {
        let group = self.data.groups.get(g).ok_or("no such group")?;
        if group.left {
            return Ok(());
        }
        let gid = group.id;
        let me = self.me();
        let admins = group.admin_keys();
        let roster_no = group.roster.as_ref().map_or(0, |r| r.no);
        // Frames still unconfirmed are dropped first, so what follows goes out.
        self.stop_group_writes(g, true);
        if admins.len() > 1 && admins.first() == Some(&me) {
            // ADR-042, section 4: our word, so the next admin can take over.
            let resign = self.core().sign_resign(&gid, roster_no);
            self.send_group_body(g, Body::GroupResign { group: gid, resign });
        } else if admins.len() > 1 && admins.contains(&me) {
            // A helper leaves the role first: the main admin moves the group.
            self.step_down(g)?;
        }
        self.evict_group_keys(g);
        self.data.groups[g].left = true;
        self.erase_group_pack(g);
        self.data.groups[g].erase_registers();
        self.data.groups[g].modlog.clear();
        self.data.groups[g].modlog_dropped = 0;
        self.send_group_body(g, Body::GroupLeave { group: gid });
        // The keys go once the goodbye is out (`flush_group`).
        self.flush_group(g);
        Ok(())
    }

    pub(super) fn lose_group_access(&mut self, g: usize) {
        self.drop_pins_if_not_main(g);
        self.stop_group_writes(g, true);
        self.evict_group_keys(g);
        let group = &mut self.data.groups[g];
        group.left = true;
        self.erase_group_pack(g);
        self.data.groups[g].erase_registers();
        self.core().group_forget(&self.data.groups[g].id);
    }

    /// The admin puts `who` on the roster, signs it and tells the group.
    pub(super) fn add_to_roster(&mut self, g: usize, who: Ed25519Key, reader: QueueId) {
        // The name they chose, as every member's app shows names: not our
        // own petname for them.
        let theirs = self.core().nickname(&who).map(clean);
        let nickname = theirs.unwrap_or_else(|| self.data.nickname.clone());
        // One lock at a time: the core's mutex is not reentrant.
        let me = self.me();
        let curve = self.core().curve_of(&who);
        let Some(curve25519) =
            curve.or_else(|| (who == me).then(|| self.core().identity().curve25519))
        else {
            return;
        };
        let group = &mut self.data.groups[g];
        let before = group.roster.clone();
        let Some(roster) = group.roster.as_mut() else {
            return;
        };
        let new = !roster.members.iter().any(|m| m.ed25519 == who);
        roster.members.retain(|m| m.ed25519 != who);
        roster.members.push(RosterMember {
            ed25519: who,
            curve25519,
            nickname: nickname.clone(),
            reader,
        });
        let Some(no) = roster.no.checked_add(1) else {
            return;
        };
        roster.no = no;
        // ADR-042: a helper signs the rosters of those they invite.
        roster.admin = me;
        if !group.invited_by.iter().any(|(k, _)| *k == who) {
            group.invited_by.push((who, me));
        }
        if new && who != me {
            self.group_system(g, format!("{nickname} joined the group"));
        }
        let bytes = self.data.groups[g]
            .roster
            .as_ref()
            .map(Roster::signed_bytes)
            .unwrap_or_default();
        let signature = self.core().sign_roster(&bytes);
        if let Some(r) = self.data.groups[g].roster.as_mut() {
            r.signature = signature;
        }
        self.persist();
        let Some(roster) = self.data.groups[g].roster.clone() else {
            return;
        };
        // The newcomer gets our key first: a key reads only what is sent
        // after it, and the roster that names them must read (ADR-027).
        self.know_members(g);
        // Their key may have come before we could name them.
        self.replay_pending_keys(g);
        self.share_key(g);
        if roster.members.len() > 1 {
            self.data.groups[g].propose(before);
            self.send_group_body(g, Body::GroupRoster { roster });
        }
    }

    /// A body for everyone in group `g` that is not a message one sees.
    /// Sends `body` to the group now, or keeps it in the group's outbox
    /// until the link is up: right after a start it is not yet.
    /// Admin: member `who`'s device list and the readers made for their
    /// linked devices, to everyone in the group (ADR-028).
    fn publish_devices(&mut self, g: usize, who: Ed25519Key) {
        let Some(list) = self.device_list_of(&who) else {
            return;
        };
        let group = &mut self.data.groups[g];
        let listed = |k: &Ed25519Key| list.devices.iter().any(|d| d.ed25519 == *k && *k != who);
        let had = group.member_devices.iter().find(|(m, ..)| *m == who);
        let mut readers: Vec<(Ed25519Key, QueueId)> = had
            .map(|(_, _, r)| r.iter().filter(|(k, _)| listed(k)).copied().collect())
            .unwrap_or_default();
        for (k, grant) in group.invited.iter().filter(|(k, _)| listed(k)) {
            readers.retain(|(x, _)| x != k);
            readers.push((*k, grant.send_id));
        }
        group.invited.retain(|(k, _)| !listed(k));
        group.member_devices.retain(|(m, ..)| *m != who);
        group
            .member_devices
            .push((who, list.clone(), readers.clone()));
        let gid = group.id;
        self.know_members(g);
        // The roster again: the new devices read only from here on.
        if let Some(roster) = self.data.groups[g].roster.clone() {
            self.send_group_body(g, Body::GroupRoster { roster });
        }
        self.send_group_body(
            g,
            Body::GroupDevices {
                group: gid,
                member: who,
                list,
                readers,
            },
        );
        self.share_key(g);
        self.persist();
    }

    /// The signed device list of `who`: ours, or a contact's.
    fn device_list_of(&self, who: &Ed25519Key) -> Option<proto::DeviceList> {
        if *who == self.identity_key() {
            return self.data.devices.clone();
        }
        self.index(who)
            .and_then(|i| self.data.contacts[i].their_devices.clone())
            .or_else(|| self.code_list(who).cloned())
    }

    /// Whether linked devices may take part in group `g`: every member we
    /// know of understands devices (ADR-028, amendment point 8).
    fn devices_welcome(&self, g: usize) -> bool {
        let me = self.identity_key();
        self.data.groups[g].members().iter().all(|m| {
            m.ed25519 == me
                || self
                    .member_level(g, &m.ed25519)
                    .is_some_and(|l| l >= proto::DEVICES_LEVEL)
        })
    }

    /// What `who` understands: from their contact row, or, for a code
    /// joiner, the level they announced to us (ADR-078, amendment 1).
    fn member_level(&self, g: usize, who: &Ed25519Key) -> Option<u16> {
        match self.index(who) {
            Some(i) => Some(self.data.contacts[i].understands),
            None => self.data.groups[g]
                .member_levels
                .iter()
                .find(|(k, _)| k == who)
                .map(|(_, l)| *l),
        }
    }

    /// Admin: `who`'s device list changed. New devices get readers and
    /// invites; devices gone from it make the group move without them.
    pub(super) fn group_devices_changed(&mut self, who: Ed25519Key, revoked: &[Ed25519Key]) {
        let Some(list) = self.device_list_of(&who) else {
            return;
        };
        for g in 0..self.data.groups.len() {
            let group = &self.data.groups[g];
            if group.left {
                continue;
            }
            if group
                .member_devices
                .iter()
                .any(|(m, old, _)| *m == who && old.no > list.no)
            {
                continue;
            }
            let member = group.members().iter().any(|m| m.ed25519 == who);
            let pending = |key: &Ed25519Key| {
                group.asking.contains(key)
                    || group.invited.iter().any(|(k, _)| k == key)
                    || group
                        .moving
                        .as_ref()
                        .is_some_and(|m| m.grants.iter().any(|(k, _)| k == key))
            };
            // A move under way: new devices wait for it (`finish_move` asks again).
            let welcome = group.is_admin() && member && self.devices_welcome(g);
            let listed = |k: &Ed25519Key| list.devices.iter().any(|d| d.ed25519 == *k);
            let had: Vec<Ed25519Key> = group
                .member_devices
                .iter()
                .filter(|(m, ..)| *m == who)
                .flat_map(|(_, _, r)| r.iter().map(|(k, _)| *k))
                .collect();
            let gone: BTreeSet<Ed25519Key> = had
                .iter()
                .filter(|k| !listed(k))
                .copied()
                .chain(revoked.iter().copied().filter(|k| pending(k)))
                .collect();
            if !group.is_admin() {
                if !gone.is_empty() {
                    if let Some((_, known, readers)) = self.data.groups[g]
                        .member_devices
                        .iter_mut()
                        .find(|(m, ..)| *m == who)
                    {
                        *known = list.clone();
                        readers.retain(|(k, _)| listed(k));
                    }
                    self.wait_for_group_move(g);
                    self.after_members_left(g, &gone.into_iter().collect::<Vec<_>>());
                }
                continue;
            }
            let new: Vec<Ed25519Key> = list
                .devices
                .iter()
                .map(|d| d.ed25519)
                .filter(|k| {
                    *k != who
                        && *k != self.me()
                        && !had.contains(k)
                        && !group.asking.contains(k)
                        && !group.invited.iter().any(|(x, _)| x == k)
                })
                .collect();
            let group = &mut self.data.groups[g];
            if let Some(entry) = group.member_devices.iter_mut().find(|(m, ..)| *m == who) {
                entry.1 = list.clone();
                entry.2.retain(|(k, _)| listed(k));
            }
            if !gone.is_empty() {
                if self.data.groups[g].main_admin() == Some(self.me()) {
                    self.start_move(g, gone.into_iter().collect());
                } else {
                    // ADR-042, amendment 2: a helper tells the group; the
                    // main admin moves it.
                    self.publish_devices(g, who);
                    self.wait_for_group_move(g);
                }
            }
            if !welcome || new.is_empty() || self.data.groups[g].moving.is_some() {
                continue;
            }
            let mut new = new;
            if new.len() > self.reader_room(g) {
                new.truncate(self.reader_room(g));
                self.note(TOO_MANY_DEVICES);
            }
            let group = &mut self.data.groups[g];
            group.asking.extend(&new);
            if let (Some((group_id, token)), None) = (group.admin, group.moving.as_ref()) {
                for _ in &new {
                    self.group_send(g, ClientFrame::AddReader { group_id, token });
                }
            }
        }
        self.persist();
    }

    /// `GroupDevices` from the admin: kept once the member signed the list.
    fn take_member_devices(
        &mut self,
        g: usize,
        sender: Ed25519Key,
        member: Ed25519Key,
        list: proto::DeviceList,
        readers: Vec<(Ed25519Key, QueueId)>,
    ) {
        let group = &self.data.groups[g];
        // ADR-042, amendment 4: the main admin and who invited the member
        // speak for its devices; another admin may only add some.
        let full = group.main_admin() == Some(sender)
            || group
                .invited_by
                .iter()
                .any(|(m, by)| *m == member && *by == sender);
        let admin = group.admin_keys().contains(&sender).then_some(sender);
        let on_roster = group.members().iter().any(|m| m.ed25519 == member);
        // ADR-030, section 3: a device key that is another member's, or another
        // member's device, is not this member's (review 2026-11c, finding 5).
        let taken = list.devices.iter().any(|d| {
            d.ed25519 != member
                && (group.members().iter().any(|m| m.ed25519 == d.ed25519)
                    || group.member_devices.iter().any(|(m, l, _)| {
                        *m != member && l.devices.iter().any(|x| x.ed25519 == d.ed25519)
                    }))
        });
        if Some(sender) != admin
            || !on_roster
            || taken
            || list.identity != member
            || termchat_core::verify_devices(&list).is_err()
            || group
                .member_devices
                .iter()
                .any(|(who, previous, _)| *who == member && previous.no > list.no)
        {
            return;
        }
        let me = self.me();
        if !self.is_primary()
            && member == self.identity_key()
            && !list.devices.iter().any(|d| d.ed25519 == me)
        {
            self.lose_group_access(g);
            return;
        }
        let group = &mut self.data.groups[g];
        let gone: Vec<Ed25519Key> = group
            .member_devices
            .iter()
            .filter(|(m, ..)| *m == member)
            .flat_map(|(_, _, r)| r.iter().map(|(k, _)| *k))
            .filter(|k| {
                !readers.iter().any(|(x, _)| x == k)
                    || !list.devices.iter().any(|d| &d.ed25519 == k)
            })
            .collect();
        if !full && !gone.is_empty() {
            return;
        }
        group.member_devices.retain(|(m, ..)| *m != member);
        group.member_devices.push((member, list, readers));
        // ADR-042: a helper's word on devices gone; the main admin moves.
        let main = self.data.groups[g].main_admin() == Some(me) && self.is_primary();
        if !gone.is_empty() && !main {
            self.wait_for_group_move(g);
        }
        self.know_members(g);
        self.replay_pending_keys(g);
        if gone.is_empty() {
            self.share_key(g);
        } else if main {
            self.start_move(g, gone);
        } else {
            self.after_members_left(g, &gone);
        }
        self.persist();
    }

    fn send_group_body(&mut self, g: usize, body: Body) -> Option<u64> {
        self.try_send_group_body(g, body).ok().flatten()
    }

    /// As `send_group_body`; `Err` when the save before sending failed, so a
    /// queued body must stay queued (audit 2026-12-07, finding 3).
    fn try_send_group_body(&mut self, g: usize, body: Body) -> Result<Option<u64>, ()> {
        // What leaving queues goes out after it too (ADR-042): the main
        // admin's resign, a helper's last list and roster.
        let goodbye = matches!(
            body,
            Body::GroupLeave { .. }
                | Body::GroupResign { .. }
                | Body::GroupAdmins { .. }
                | Body::GroupRoster { .. }
        ) && (self.data.groups[g].left || matches!(body, Body::GroupLeave { .. }));
        if !goodbye && (self.removed() || self.data.groups[g].left) {
            return Ok(None);
        }
        if !self.group_link_up(g) || (!goodbye && self.group_moving(g)) {
            self.data.groups[g].outbox.push(body);
            self.persist();
            return Ok(None);
        }
        let gid = self.data.groups[g].id;
        let Ok(bytes) = self.core().group_encrypt(gid, body) else {
            return Ok(None);
        };
        let client_id = self.data.groups[g].next_client_id;
        self.data.groups[g].next_client_id += 1;
        if !self.persist() {
            return Err(());
        }
        Ok(self
            .group_send_ciphertext(
                g,
                ClientFrame::Send {
                    client_id,
                    send_id: self.data.groups[g].send_id,
                    envelope: Envelope {
                        version: proto::VERSION,
                        olm_type: OLM_TYPE_MEGOLM,
                        body: bytes,
                    },
                },
            )
            .then_some(client_id))
    }

    /// Group bodies that come over a chat with contact `i`.
    pub(super) fn group_from_contact(&mut self, i: usize, body: Body) {
        let from = self.data.contacts[i].key;
        self.group_from(from, Some(i), body);
    }

    /// ADR-042, amendment 2: what an admin may say to us one to one through
    /// our reader, when we are not their contact.
    fn group_from_reader(&mut self, from: Ed25519Key, body: Body) {
        match body {
            body @ Body::GroupKey { .. } => self.group_key_from(from, body),
            body @ (Body::GroupAdmins { .. }
            | Body::GroupModerators { .. }
            | Body::GroupMove { .. }
            | Body::GroupLeave { .. }
            | Body::GroupAdminKeys { .. }
            | Body::GroupProfile { .. }
            | Body::GroupLabels { .. }
            | Body::GroupChannels { .. }
            | Body::GroupChannelsV2 { .. }
            | Body::ChannelRules { .. }
            | Body::GroupPack { .. }) => self.group_from(from, None, body),
            _ => {}
        }
    }

    /// Group bodies from `from` one to one: over the chat with contact
    /// `chat`, or through our reader.
    pub(super) fn group_from(&mut self, from: Ed25519Key, chat: Option<usize>, body: Body) {
        match body {
            // ADR-042: lists go just before the roster they came with.
            Body::GroupAdmins { group, chain } => {
                match self
                    .data
                    .groups
                    .iter()
                    .position(|x| x.id == group && !x.left)
                {
                    Some(g) => self.hear_admins(g, from, chain),
                    None if chat.is_some() => {
                        let stash = &mut self.data.invite_admins;
                        stash.retain(|(f, x, _)| !(*f == from && *x == group));
                        if stash.len() >= proto::MAX_ADMIN_CHAIN {
                            stash.remove(0);
                        }
                        stash.push((from, group, chain));
                    }
                    None => {}
                }
            }
            Body::GroupModerators { group, list } => {
                if let Some(g) = self
                    .data
                    .groups
                    .iter()
                    .position(|x| x.id == group && !x.left)
                {
                    self.hear_moderators(g, from, list);
                }
            }
            Body::GroupAdminKeys {
                group,
                roster_no,
                grant,
            } => {
                let Some(g) = self
                    .data
                    .groups
                    .iter()
                    .position(|x| x.id == group && !x.left)
                else {
                    return;
                };
                // ADR-028: the token lives on the primary device alone.
                if !self.is_primary() {
                    return;
                }
                // ADR-042, amendment 4: only the main admin in force, or who
                // handed the group to us, may leave a token waiting.
                if !self.token_giver(g, &from) {
                    return;
                }
                self.data.groups[g].pending_grant = Some((from, roster_no, grant));
                self.take_pending_grant(g);
            }
            Body::GroupInvite {
                roster,
                relay_url,
                onion_url,
                send_id,
                reader,
            } => {
                let Some(i) = chat else {
                    return;
                };
                // We joined already, through an invite to a queue the group
                // has since left: this one moves us, as a `GroupMove` would.
                if self
                    .data
                    .groups
                    .iter()
                    .any(|x| x.id == roster.group && !x.left)
                {
                    let body = Body::GroupMove {
                        roster,
                        send_id,
                        reader,
                    };
                    return self.group_from(from, chat, body);
                }
                // Review 2026-11c, finding 3: a group on an address we cannot use.
                if !self.peer_addr_ok(&relay_url, onion_url.as_deref()) {
                    self.note("a contact invited you to a group at an address that cannot be used");
                    return self.persist_unit();
                }
                let name = roster.name.clone();
                self.data
                    .group_invites
                    .retain(|x| x.roster.group != roster.group);
                let group = roster.group;
                let at = self
                    .data
                    .invite_admins
                    .iter()
                    .position(|(f, x, _)| *f == from && *x == group);
                let admins = at
                    .map(|n| self.data.invite_admins.remove(n).2)
                    .unwrap_or_default();
                self.data.group_invites.push(GroupInvite {
                    from,
                    admins,
                    roster,
                    relay_url,
                    onion_url,
                    send_id,
                    reader,
                });
                // Another device of ours took this group already (ADR-028).
                if self.data.pending_group_joins.contains(&group) {
                    let n = self.data.group_invites.len() - 1;
                    if let Err(e) = self.take_group_invite(n, false) {
                        self.note(e);
                    }
                    return self.persist_unit();
                }
                self.system(i, format!("invites you to the group \"{}\"", clean(&name)));
            }
            Body::GroupJoin { group } if chat.is_some() => {
                let Some(g) = self
                    .data
                    .groups
                    .iter()
                    .position(|x| x.id == group && x.is_admin())
                else {
                    return;
                };
                let Some(at) = self.data.groups[g]
                    .invited
                    .iter()
                    .position(|(k, _)| *k == from)
                else {
                    return;
                };
                let (_, grant) = self.data.groups[g].invited.remove(at);
                self.data.groups[g].joins.push((from, grant.send_id));
                self.take_joins(g);
            }
            body @ Body::GroupKey { .. } => self.group_key_from(from, body),
            Body::GroupMove {
                roster,
                send_id,
                reader,
            } => {
                let Some(g) = self
                    .data
                    .groups
                    .iter()
                    .position(|x| x.id == roster.group && !x.left)
                else {
                    return;
                };
                let before_roster = self.data.groups[g].roster.clone();
                let before_admins = self.data.groups[g].admin_keys();
                let before_moderators = self.data.groups[g].moderator_keys();
                // ADR-042, amendment 2: only the main admin moves the group.
                let lists = (send_id != self.data.groups[g].send_id && roster.admin == from)
                    .then(|| self.roster_lists(g, &roster, true))
                    .flatten();
                let Some(lists) = lists else {
                    return;
                };
                let no = roster.no;
                let modlog_events = before_roster.as_ref().map_or_else(Vec::new, |before| {
                    settled_modlog_events(before, &before_admins, &roster, &lists)
                });
                let gone: Vec<Ed25519Key> = before_roster
                    .map(|r| r.members)
                    .unwrap_or_default()
                    .iter()
                    .map(|m| m.ed25519)
                    .filter(|k| !roster.members.iter().any(|m| m.ed25519 == *k))
                    .collect();
                let had_access = self.group_access(g);
                self.stop_group_writes(g, false);
                let me = self.me();
                let group = &mut self.data.groups[g];
                group.set_roster(roster, &me);
                group.unconfirmed = None;
                group.send_id = send_id;
                group.reader = Some(reader.clone());
                self.take_admin_lists(g, lists, no);
                let mut modlog_events = modlog_events;
                modlog_events.extend(self.take_moderators(g, no));
                let after_moderators = self.data.groups[g].moderator_keys();
                for member in before_moderators
                    .iter()
                    .filter(|k| !after_moderators.contains(k))
                {
                    modlog_events.push(ModLogEvent::ModeratorRemoved {
                        by: from,
                        member: *member,
                        roster: no,
                    });
                }
                self.push_modlog_events(g, modlog_events);
                self.take_mod_actions(g);
                let group = &mut self.data.groups[g];
                group.waiting_for_move = false;
                group.early.clear();
                for (_, _, readers) in &mut group.member_devices {
                    // Grants on the old queue do not identify devices on the new one.
                    readers.clear();
                }
                if had_access && !self.group_access(g) {
                    self.lose_group_access(g);
                    return self.persist_unit();
                }
                self.subscribe_group(g);
                self.after_members_left(g, &gone);
                self.flush_group(g);
            }
            // From the admin, over our chat: we were removed.
            Body::GroupLeave { group } => {
                let Some(g) = self
                    .data
                    .groups
                    .iter()
                    .position(|x| x.id == group && !x.left)
                else {
                    return;
                };
                if self.data.groups[g].main_admin() != Some(from) {
                    return;
                }
                let member = self.identity_key();
                self.data.groups[g].modlog_push(
                    now(),
                    ModLogEvent::Removed {
                        by: Some(from),
                        member,
                        roster: None,
                    },
                );
                self.group_system(g, "the admin removed you from the group".to_string());
                self.lose_group_access(g);
            }
            body @ (Body::GroupLabels { group, .. }
            | Body::GroupChannels { group, .. }
            | Body::GroupChannelsV2 { group, .. }
            | Body::ChannelRules { group, .. }) => {
                if let Some(g) = self.data.groups.iter().position(|x| x.id == group) {
                    self.take_register(g, from, body, false);
                }
            }
            // ADR-069, section 6: the main admin's copy of the group's pack,
            // next to the first key share; never over a broadcast write.
            Body::GroupPack {
                group,
                seq,
                device,
                pack,
            } => {
                let Some(g) = self
                    .data
                    .groups
                    .iter()
                    .position(|x| x.id == group && !x.left)
                else {
                    return;
                };
                let Some(member) = self.data.groups[g].owner(&from) else {
                    return;
                };
                self.take_group_pack(g, member, (seq, device, pack), false);
            }
            // ADR-067, section 5: a catch-up copy next to the first key
            // share. It can create or replace the register only while no
            // broadcast write stands for that member; what cannot yet be
            // attributed is dropped and falls back to the roster nickname.
            Body::GroupProfile {
                group,
                seq,
                device,
                nickname,
                icon,
            } => {
                let Some(g) = self
                    .data
                    .groups
                    .iter()
                    .position(|x| x.id == group && !x.left)
                else {
                    return;
                };
                let Some(member) = self.data.groups[g].owner(&from) else {
                    return;
                };
                let write = crate::data::ProfileWrite {
                    seq,
                    device,
                    nickname,
                    icon,
                    broadcast: false,
                };
                if self.data.groups[g].apply_profile(member, write) {
                    self.persist();
                }
            }
            _ => {}
        }
        self.persist();
    }
}

impl Engine {
    /// ADR-042: whether every member reads rosters from several admins. We
    /// know it of our contacts; a group whose creator invited everyone has
    /// only those, and once it has helpers, every invite asks for it.
    fn admins_welcome(&self, g: usize) -> bool {
        let me = self.identity_key();
        let group = &self.data.groups[g];
        !group.admins.is_empty()
            || group.members().iter().all(|m| {
                m.ed25519 == me
                    || self
                        .member_level(g, &m.ed25519)
                        .is_some_and(|l| l >= proto::ADMINS_LEVEL)
            })
    }

    /// ADR-042: we sign a new admin list and roster `no + 1` for group `g`
    /// and tell everyone; `members` replaces the roster's when given.
    /// `true`: the group must move.
    fn publish_admins(
        &mut self,
        g: usize,
        admins: Vec<Ed25519Key>,
        resign: Option<proto::Resign>,
        members: Option<Vec<RosterMember>>,
    ) -> Result<bool, String> {
        // A moderator companion is bound to one exact admin list. When the
        // main admin signs a fresh list, reissue the unchanged set for it or
        // it would fall out of the bounded chain after enough admin changes.
        // A helper cannot sign this companion; their lists fail closed.
        let me = self.me();
        let group = &self.data.groups[g];
        let had_moderators = !group.moderator_keys().is_empty();
        let moderators = (group.main_admin() == Some(me) && had_moderators).then(|| {
            // The companion is the set effective on the new roster, not the
            // old one: keys promoted to admin or removed from the members do
            // not ride along as ineligible entries.
            let mut keys = group.moderator_keys();
            keys.retain(|key| {
                !admins.contains(key)
                    && members.as_ref().map_or_else(
                        || group.members().iter().any(|m| m.ed25519 == *key),
                        |next| next.iter().any(|m| m.ed25519 == *key),
                    )
            });
            keys
        });
        self.publish_admins_full(g, admins, resign, members, moderators)
    }

    /// As `publish_admins`; with `moderators`, the same roster carries the
    /// complete moderator set in a companion signed for this exact list.
    fn publish_admins_full(
        &mut self,
        g: usize,
        admins: Vec<Ed25519Key>,
        resign: Option<proto::Resign>,
        members: Option<Vec<RosterMember>>,
        moderators: Option<Vec<Ed25519Key>>,
    ) -> Result<bool, String> {
        let me = self.me();
        let group = &self.data.groups[g];
        let mut roster = group.roster.clone().ok_or("the group is not ready yet")?;
        // A takeover happens once, when the main admin's goodbye comes.
        if group.proposing() && resign.is_none() {
            return Err(ON_ITS_WAY.into());
        }
        let old = group.admin_keys();
        let since = roster.no;
        if let Some(members) = members {
            roster.members = members;
        }
        roster.no = roster
            .no
            .checked_add(1)
            .ok_or("the group cannot change any more")?;
        roster.admin = me;
        roster.signature = self.core().sign_roster(&roster.signed_bytes());
        let mut list = AdminList {
            group: group.id,
            no: roster.no,
            signer: me,
            admins,
            resign,
            signature: [0; 64],
        };
        list.signature = self.core().sign_admins(&list);
        // Our own rules hold for us too: the same check every member makes.
        check_admin_change(&group.id, &old, since, &list).map_err(|_| "not allowed")?;
        let moderator_list = moderators.map(|keys| {
            let mut ml = ModeratorList {
                group: group.id,
                no: list.no,
                signer: me,
                admin_signature: list.signature,
                moderators: keys,
                signature: [0; 64],
            };
            ml.signature = self.core().sign_moderators(&ml);
            ml
        });
        let before = group.roster.clone();
        self.data.groups[g].set_roster(roster.clone(), &me);
        self.data.groups[g].propose(before);
        if let Some(ml) = moderator_list.clone() {
            self.accept_moderator_list(g, ml);
        }
        let moves = self.take_admin_lists(g, vec![list], roster.no);
        let gid = self.data.groups[g].id;
        let chain = self.data.groups[g].admins.clone();
        self.persist();
        self.send_group_body(g, Body::GroupAdmins { group: gid, chain });
        if let Some(list) = moderator_list {
            self.send_group_body(g, Body::GroupModerators { group: gid, list });
        }
        self.send_group_body(g, Body::GroupRoster { roster });
        Ok(moves)
    }

    fn main_check(&self, g: usize) -> Result<(), String> {
        let group = self.data.groups.get(g).ok_or("no such group")?;
        if group.left || group.main_admin() != Some(self.me()) || !group.is_admin() {
            return Err("only the group's main admin does this".into());
        }
        if !self.is_primary() {
            return Err("do this on your main device".into());
        }
        if group.moving.is_some() {
            return Err("the group is moving to a new queue; try again in a moment".into());
        }
        Ok(())
    }

    /// ADR-042: the main admin makes member `who` an admin.
    pub fn make_admin(&mut self, g: usize, who: &Ed25519Key) -> Result<(), String> {
        self.main_check(g)?;
        let group = &self.data.groups[g];
        let mut admins = group.admin_keys();
        if *who == self.me() || !group.members().iter().any(|m| m.ed25519 == *who) {
            return Err("only another member can be made an admin".into());
        }
        if admins.contains(who) {
            return Err("already an admin".into());
        }
        if admins.len() >= proto::MAX_GROUP_ADMINS {
            return Err("a group has at most 4 admins".into());
        }
        if !self.admins_welcome(g) {
            return Err("every member's app must be updated first".into());
        }
        admins.push(*who);
        self.publish_admins(g, admins, None, None)?;
        self.send_admin_keys(g, who);
        Ok(())
    }

    /// ADR-042: the main admin takes the role from helper `who`; the group
    /// moves, so the token they knew opens nothing.
    pub fn remove_admin(&mut self, g: usize, who: &Ed25519Key) -> Result<(), String> {
        self.main_check(g)?;
        let mut admins = self.data.groups[g].admin_keys();
        if *who == self.me() || !admins.contains(who) {
            return Err("not a helper of this group".into());
        }
        admins.retain(|k| k != who);
        if self.publish_admins(g, admins, None, None)? {
            self.move_as_main(g);
        }
        Ok(())
    }

    /// ADR-042: a helper leaves the role; the main admin moves the group.
    pub fn step_down(&mut self, g: usize) -> Result<(), String> {
        let me = self.me();
        let group = self.data.groups.get(g).ok_or("no such group")?;
        let mut admins = group.admin_keys();
        if group.left || admins.first() == Some(&me) || !admins.contains(&me) {
            return Err("only a helper steps down; the main admin hands over".into());
        }
        if !self.is_primary() {
            return Err("do this on your main device".into());
        }
        admins.retain(|k| *k != me);
        self.publish_admins(g, admins, None, None)?;
        Ok(())
    }

    /// ADR-042: the main admin hands the group over to member `who`, and
    /// stays a member or leaves (`leave`). The successor moves the group.
    pub fn hand_over_group(
        &mut self,
        g: usize,
        who: &Ed25519Key,
        leave: bool,
    ) -> Result<(), String> {
        self.main_check(g)?;
        let me = self.me();
        let group = &self.data.groups[g];
        if *who == me || !group.members().iter().any(|m| m.ed25519 == *who) {
            return Err("hand over to another member".into());
        }
        if !self.admins_welcome(g) {
            return Err("every member's app must be updated first".into());
        }
        let old = group.admin_keys();
        let mut admins = vec![*who];
        admins.extend(old.iter().skip(1).filter(|k| *k != who));
        let members = leave.then(|| {
            group
                .members()
                .iter()
                .filter(|m| m.ed25519 != me)
                .cloned()
                .collect()
        });
        if group.proposing() {
            return Err(ON_ITS_WAY.into());
        }
        // A member who was no helper gets the token before the roster.
        if !old.contains(who) {
            self.send_admin_keys(g, who);
        }
        self.publish_admins(g, admins, None, members)?;
        if leave {
            self.leave_group(g)?;
        }
        Ok(())
    }

    /// ADR-042, section 4: the main admin left with their word; we are next.
    /// shortcut: a helper's roster that lands between the main admin's resign
    /// and goodbye makes the resign stale and nobody takes over; if that is
    /// ever seen, let helpers hold their rosters while a resign is known.
    fn take_over(&mut self, g: usize) {
        let group = &self.data.groups[g];
        let (Some(roster), Some(resign)) = (group.roster.as_ref(), group.resign.clone()) else {
            return;
        };
        let old = group.admin_keys();
        let Some(main) = old.first().copied() else {
            return;
        };
        if resign.roster_no != roster.no {
            return;
        }
        let members = roster
            .members
            .iter()
            .filter(|m| m.ed25519 != main)
            .cloned()
            .collect();
        let admins = old[1..].to_vec();
        self.data.groups[g]
            .member_devices
            .retain(|(m, ..)| *m != main);
        match self.publish_admins(g, admins, Some(resign), Some(members)) {
            Ok(true) => self.move_as_main(g),
            Ok(false) => {}
            Err(e) => self.note(e),
        }
    }

    /// ADR-042: the queue's admin token to admin `who`, from the main admin.
    fn send_admin_keys(&mut self, g: usize, who: &Ed25519Key) {
        let group = &self.data.groups[g];
        let (Some((queue, token)), Some(roster)) = (group.admin, group.roster.as_ref()) else {
            return;
        };
        let body = Body::GroupAdminKeys {
            group: group.id,
            roster_no: roster.no,
            grant: proto::AdminGrant { queue, token },
        };
        self.group_tell_in(g, who, body, None);
    }

    /// `body` to device `who` of group `g`: over a chat if we have one, else
    /// through their reader (ADR-042, amendment 2), at `at` when the roster
    /// no longer names it, as on a move.
    pub(super) fn group_tell_in(
        &mut self,
        g: usize,
        who: &Ed25519Key,
        body: Body,
        at: Option<QueueId>,
    ) {
        if self.has_chat(who) {
            return self.group_tell(who, body);
        }
        let Some(send_id) = at.or_else(|| {
            self.data.groups[g]
                .devices()
                .iter()
                .find(|m| m.ed25519 == *who)
                .map(|m| m.reader)
        }) else {
            return;
        };
        self.data.groups[g]
            .reader_outbox
            .push((*who, body, send_id));
        self.persist();
        if self.has_session(who) {
            self.flush_reader_outbox(g, who);
        } else {
            self.group_send(g, ClientFrame::ClaimKey { send_id });
        }
    }

    /// Whether we talk to device `who` over a chat: a contact on our main
    /// identity, or a contact's linked device.
    fn has_chat(&self, who: &Ed25519Key) -> bool {
        self.index(who)
            .is_some_and(|i| self.data.contacts[i].profile.is_none())
            || self.owner_of_device(who).is_some()
    }

    /// What waits for device `who`'s reader, now that we have a session.
    fn flush_reader_outbox(&mut self, g: usize, who: &Ed25519Key) {
        let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.data.groups[g].reader_outbox)
            .into_iter()
            .partition(|(k, ..)| k == who);
        self.data.groups[g].reader_outbox = rest;
        for (who, body, send_id) in mine {
            let Ok(envelope) = self.core().encrypt(&who, body) else {
                continue;
            };
            if !self.persist() {
                return;
            }
            let client_id = self.data.groups[g].next_client_id;
            self.data.groups[g].next_client_id += 1;
            self.group_send(
                g,
                ClientFrame::Send {
                    client_id,
                    send_id,
                    envelope,
                },
            );
        }
        self.persist();
    }

    /// ADR-042, amendment 3: `who` spoke on the new queue; the old one goes
    /// once nobody it was kept for is left.
    fn seen_on_new_queue(&mut self, g: usize, who: &Ed25519Key) {
        let Some(r) = self.data.groups[g].retiring.as_mut() else {
            return;
        };
        r.waiting.retain(|k| k != who);
        if r.waiting.is_empty() {
            self.retire_old_queue(g);
        }
    }

    fn retire_old_queue(&mut self, g: usize) {
        let Some(r) = self.data.groups[g].retiring.take() else {
            return;
        };
        let (group_id, token) = r.old;
        if !self.group_send(g, ClientFrame::DeleteGroup { group_id, token }) {
            self.data.groups[g].retiring = Some(r);
        }
        self.persist();
    }

    /// Old queues whose day is over (ADR-042, amendment 3).
    pub(super) fn retire_old_queues(&mut self) {
        let at = now();
        for g in 0..self.data.groups.len() {
            if self.data.groups[g]
                .retiring
                .as_ref()
                .is_some_and(|r| r.until <= at)
            {
                self.retire_old_queue(g);
            }
        }
    }
}

impl Group {
    /// ADR-042, section 6: we sent a roster that replaced `before`; it
    /// stands once it comes back from the queue. The oldest base is kept.
    fn propose(&mut self, before: Option<Roster>) {
        let admins_before = self.admin_keys();
        if let Some(u) = self.unconfirmed.as_mut() {
            // A roster that came in an invite does not block proposing (`at`
            // is 0), but the log still needs the verified local base this
            // proposal was built on. Race handling keeps using `before`.
            if u.at == 0 && u.log_before.is_none() {
                u.log_before = before;
                u.admins_before = admins_before;
            }
            return;
        }
        self.unconfirmed = Some(Unconfirmed {
            log_before: before.clone(),
            before,
            at: now(),
            admins_before,
        });
    }

    /// A roster of ours is on its way: the next waits for it, so it is never
    /// built on one that may lose its number to another admin's.
    /// shortcut: a roster the relay refused never comes back; after a
    /// minute we sign again anyway. Resend refused rosters if that is seen.
    fn proposing(&self) -> bool {
        self.unconfirmed
            .as_ref()
            .is_some_and(|u| u.at > 0 && now() < u.at + 60)
    }

    /// Ours, before the relay made it: we are its only roster entry's admin.
    fn is_admin_to_be(&self) -> bool {
        self.admin.is_none() && self.send_id == [0; 16] && self.reader.is_none()
    }
}

fn empty_roster(group: GroupId) -> Roster {
    Roster {
        group,
        no: 0,
        admin: [0; 32],
        name: String::new(),
        members: Vec::new(),
        expires_in: None,
        signature: [0; 64],
    }
}

pub(super) fn verify_roster(r: &Roster) -> Result<(), termchat_core::Error> {
    termchat_core::verify_roster(&r.admin, &r.signed_bytes(), &r.signature)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Setup;

    fn offline_engine(name: &str) -> (Box<Engine>, std::path::PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("termchat-group-{name}-{}", std::process::id()));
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

    fn member(byte: u8) -> RosterMember {
        RosterMember {
            ed25519: [byte; 32],
            curve25519: [byte; 32],
            nickname: byte.to_string(),
            reader: [byte; 16],
        }
    }

    fn roster(no: u64, admin: u8, members: &[u8]) -> Roster {
        Roster {
            group: [7; 16],
            no,
            admin: [admin; 32],
            name: "g".into(),
            members: members.iter().copied().map(member).collect(),
            expires_in: None,
            signature: [0; 64],
        }
    }

    /// Audit 2026-12-08: a profile write inside Megolm whose `device` is not
    /// the sender is ignored, as is one naming another group; the same write
    /// bound to its sender applies.
    #[test]
    fn a_profile_write_bound_to_another_device_is_dropped() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = rt.enter();
        let (mut e, _dir) = offline_engine("profile-bind");
        let me = e.identity_key();
        let mut group = Group {
            id: [7; 16],
            ..Group::default()
        };
        let mut r = roster(1, 9, &[2, 9]);
        r.members.push(RosterMember {
            ed25519: me,
            curve25519: me,
            nickname: "me".into(),
            reader: [5; 16],
        });
        group.set_roster(r, &me);
        e.data.groups.push(group);
        let forged = |device, gid| Body::GroupProfile {
            group: gid,
            seq: 5,
            device,
            nickname: Some("forged".into()),
            icon: Some(3),
        };
        // Bound to a device that is not the Megolm sender: dropped.
        e.group_body(0, [2; 32], forged([3; 32], [7; 16]));
        assert!(e.data.groups[0].profile_of(&[2; 32]).is_none());
        // Naming another group: dropped.
        e.group_body(0, [2; 32], forged([2; 32], [8; 16]));
        assert!(e.data.groups[0].profile_of(&[2; 32]).is_none());
        // Bound to its sender and this group: applies.
        e.group_body(0, [2; 32], forged([2; 32], [7; 16]));
        assert_eq!(
            e.data.groups[0]
                .profile_of(&[2; 32])
                .and_then(|w| w.nickname.as_deref()),
            Some("forged")
        );
    }

    fn pack_bytes(name: &str, version: u32, sprite: &str) -> Vec<u8> {
        let raw = format!(
            "termchat-emoji-pack 1\nname: {name}\nauthor: lin\nversion: {version}\n\n[{sprite}]\n1.\n.1\n"
        );
        crate::emoji::canonical(&crate::emoji::check_pack(raw.as_bytes()).unwrap())
    }

    /// An engine in a group whose main admin is member 9; we and member 2
    /// are plain members.
    fn pack_engine(name: &str) -> (Box<Engine>, std::path::PathBuf) {
        let (mut e, dir) = offline_engine(name);
        let me = e.identity_key();
        let mut group = Group {
            id: [7; 16],
            ..Group::default()
        };
        let mut r = roster(1, 9, &[2, 9]);
        r.members.push(RosterMember {
            ed25519: me,
            curve25519: me,
            nickname: "me".into(),
            reader: [5; 16],
        });
        group.set_roster(r, &me);
        e.data.groups.push(group);
        (e, dir)
    }

    fn pack_body(seq: u64, device: u8, pack: Option<Vec<u8>>) -> Body {
        Body::GroupPack {
            group: [7; 16],
            seq,
            device: [device; 32],
            pack,
        }
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    fn kept(e: &Engine) -> Option<String> {
        e.group_pack(0)
            .map(|p| format!("{} v{}", p.name, p.version))
    }

    /// Audit 2026-12-10 R8: the copy, then the same write from the group,
    /// stands against a later copy.
    #[test]
    fn a_copy_heard_again_from_the_group_counts_as_the_groups() {
        let rt = runtime();
        let _guard = rt.enter();
        let (mut e, _dir) = pack_engine("pack-copy-heard");
        let v = |n| pack_bytes("garden", n, "berry");
        e.take_group_pack(0, [9; 32], (5, [9; 32], Some(v(1))), false);
        e.group_body(0, [9; 32], pack_body(5, 9, Some(v(1))));
        assert!(e.data.groups[0].pack.as_ref().unwrap().broadcast);
        e.take_group_pack(0, [9; 32], (6, [9; 32], Some(v(2))), false);
        assert_eq!(kept(&e).as_deref(), Some("garden v1"));
    }

    /// Audit 2026-12-10 R3 and R5: our write goes again until its echo is
    /// heard, and a pack kept only as a write can still be taken off.
    #[test]
    fn our_unheard_write_goes_again_and_an_unkept_pack_comes_off() {
        let rt = runtime();
        let _guard = rt.enter();
        let (mut e, _dir) = offline_engine("pack-unheard");
        let g = e.create_group("ops").unwrap();
        let (info, _) = e
            .install_emoji_pack(&pack_bytes("garden", 1, "berry"))
            .unwrap();
        e.attach_group_pack(g, &info.hash).unwrap();
        let packs = |e: &Engine| {
            e.data.groups[g]
                .outbox
                .iter()
                .filter(|b| matches!(b, Body::GroupPack { .. }))
                .count()
        };
        // Handed to the transport, then the app closed.
        e.data.groups[g].outbox.clear();
        e.requeue_unheard_packs();
        assert_eq!(packs(&e), 1);
        e.requeue_unheard_packs();
        assert_eq!(packs(&e), 1, "once");
        let w = e.data.groups[g].pack.clone().unwrap();
        e.data.groups[g].outbox.clear();
        e.data.groups[g].pack_heard = Some((w.seq, w.device));
        e.requeue_unheard_packs();
        assert_eq!(packs(&e), 0, "heard: done");
        // No room here for the sprites, yet the main admin removes it.
        e.data.groups[g].pack = Some(crate::data::GroupPackWrite {
            pack: None,
            over_cap: true,
            ..w
        });
        e.data.groups[g].pack_changed_at = 0;
        assert!(e.group_pack_menu(g));
        e.detach_group_pack(g).unwrap();
    }

    /// ADR-069 tests: only the main admin of the accepted list writes, the
    /// bindings are checked, a bad or non-canonical pack changes nothing.
    #[test]
    fn only_the_main_admin_attaches_and_a_bad_pack_changes_nothing() {
        let rt = runtime();
        let _guard = rt.enter();
        let (mut e, _dir) = pack_engine("pack-admin");
        let good = pack_bytes("garden", 1, "berry");
        // A member and a helper are not the main admin.
        e.group_body(0, [2; 32], pack_body(5, 2, Some(good.clone())));
        assert!(kept(&e).is_none());
        // A device that is not the Megolm sender, and another group.
        e.group_body(0, [9; 32], pack_body(5, 8, Some(good.clone())));
        e.group_body(
            0,
            [9; 32],
            Body::GroupPack {
                group: [8; 16],
                seq: 5,
                device: [9; 32],
                pack: Some(good.clone()),
            },
        );
        assert!(kept(&e).is_none());
        e.group_body(0, [9; 32], pack_body(5, 9, Some(good.clone())));
        assert_eq!(kept(&e).as_deref(), Some("garden v1"));
        assert!(e.data.emoji_packs.is_empty(), "never one of our own");
        // Broken grid, extra character, not canonical, too many sprites.
        let mut wrong = good.clone();
        wrong.extend(b"junk\n");
        let crlf = String::from_utf8(good.clone())
            .unwrap()
            .replace('\n', "\r\n");
        let unsorted =
            b"termchat-emoji-pack 1\nname: garden\nauthor: lin\nversion: 9\n\n[b]\n1\n\n[a]\n1\n";
        for bad in [
            wrong,
            crlf.into_bytes(),
            unsorted.to_vec(),
            b"termchat-emoji-pack 1\nname: garden\nauthor: lin\nversion: 9\n\n[b]\n1.\n1\n"
                .to_vec(),
            vec![b'x'; proto::MAX_GROUP_PACK_BYTES + 1],
        ] {
            e.group_body(0, [9; 32], pack_body(50, 9, Some(bad)));
            assert_eq!(kept(&e).as_deref(), Some("garden v1"));
        }
        assert_eq!(
            e.data.groups[0].pack.as_ref().unwrap().seq,
            5,
            "no seq taken"
        );
    }

    /// ADR-069, section 4: `(seq, device)` order, repeats, the 24 hour bound
    /// and a removal that stays.
    #[test]
    fn pack_writes_follow_seq_and_device_and_a_removal_stays() {
        let rt = runtime();
        let _guard = rt.enter();
        let (mut e, _dir) = pack_engine("pack-order");
        let v = |n| pack_bytes("garden", n, "berry");
        e.group_body(0, [9; 32], pack_body(5, 9, Some(v(2))));
        assert_eq!(kept(&e).as_deref(), Some("garden v2"));
        // Older seq and an exact repeat do nothing.
        e.group_body(0, [9; 32], pack_body(4, 9, Some(v(1))));
        e.group_body(0, [9; 32], pack_body(5, 9, Some(v(3))));
        assert_eq!(kept(&e).as_deref(), Some("garden v2"));
        // Greater seq wins; equal seq goes by the device key.
        e.group_body(0, [9; 32], pack_body(6, 9, Some(v(3))));
        assert_eq!(kept(&e).as_deref(), Some("garden v3"));
        // A far-ahead seq is dropped.
        let far = now() + crate::engine::PIN_CLOCK_AHEAD + 60;
        e.group_body(0, [9; 32], pack_body(far, 9, Some(v(4))));
        assert_eq!(kept(&e).as_deref(), Some("garden v3"));
        // A removal is a write and is kept, so the old attach stays dead.
        e.group_body(0, [9; 32], pack_body(7, 9, None));
        assert!(kept(&e).is_none());
        e.group_body(0, [9; 32], pack_body(6, 9, Some(v(3))));
        assert!(kept(&e).is_none());
        assert_eq!(e.data.groups[0].pack.as_ref().unwrap().seq, 7);
        // Every verified write is a row; the repeat and old ones are not.
        let rows = e.group_modlog(0);
        let packs = rows
            .iter()
            .filter(|r| r.action.contains("group emoji pack"))
            .count();
        assert_eq!(packs, 3, "v2, v3, removal and nothing else: {rows:?}");
    }

    /// ADR-069: a catch-up copy (one to one) never replaces a broadcast
    /// write, from the main admin it may create or replace the register, and
    /// from anyone else it is dropped; it writes no log row.
    #[test]
    fn a_catchup_copy_never_replaces_a_broadcast_write() {
        let rt = runtime();
        let _guard = rt.enter();
        let (mut e, _dir) = pack_engine("pack-copy");
        let copy = |from: u8, seq, v| {
            (
                from,
                pack_body(seq, 9, Some(pack_bytes("garden", v, "berry"))),
            )
        };
        let (_, c) = copy(9, 5, 1);
        e.group_from([2; 32], None, c.clone());
        assert!(kept(&e).is_none(), "a member's copy is dropped");
        e.group_from([9; 32], None, c);
        assert_eq!(kept(&e).as_deref(), Some("garden v1"));
        assert!(!e.data.groups[0].pack.as_ref().unwrap().broadcast);
        assert!(
            e.group_modlog(0)
                .iter()
                .all(|r| !r.action.contains("emoji"))
        );
        // A newer copy may replace a copy; a broadcast write then stands.
        let (_, c) = copy(9, 6, 2);
        e.group_from([9; 32], None, c);
        assert_eq!(kept(&e).as_deref(), Some("garden v2"));
        e.group_body(
            0,
            [9; 32],
            pack_body(7, 9, Some(pack_bytes("garden", 3, "berry"))),
        );
        let (_, c) = copy(9, 8, 4);
        e.group_from([9; 32], None, c);
        assert_eq!(kept(&e).as_deref(), Some("garden v3"));
    }

    /// ADR-069, section 5: the group's pack draws first and falls through to
    /// ours for sprites it lacks; the room limit keeps the register only.
    #[test]
    fn the_group_pack_wins_by_name_and_falls_through_and_the_room_is_bounded() {
        let rt = runtime();
        let _guard = rt.enter();
        let (mut e, _dir) = pack_engine("pack-names");
        let theirs = "termchat-emoji-pack 1\nname: garden\nauthor: me\nversion: 1\n\n[berry]\n2\n\n[leaf]\n3\n";
        e.install_emoji_pack(theirs.as_bytes()).unwrap();
        e.group_body(
            0,
            [9; 32],
            pack_body(5, 9, Some(pack_bytes("garden", 1, "berry"))),
        );
        let rows = |s: Option<crate::emoji::Sprite>| s.map(|s| s.rows);
        assert_eq!(
            rows(e.emoji_sprite_in_group(0, ":garden/berry:")),
            Some(vec!["1.".to_string(), ".1".to_string()]),
            "the group's drawing wins"
        );
        assert_eq!(
            rows(e.emoji_sprite_in_group(0, ":garden/leaf:")),
            Some(vec!["3".to_string()]),
            "a sprite the group lacks comes from our pack"
        );
        assert_eq!(
            rows(e.emoji_sprite(":garden/berry:")),
            Some(vec!["2".to_string()])
        );
        let choices = e.emoji_choices_in_group(0);
        assert!(
            choices
                .iter()
                .any(|c| c.group && c.reference == ":garden/berry:")
        );
        assert!(
            choices
                .iter()
                .any(|c| !c.group && c.shadowed && c.reference == ":garden/berry:")
        );
        // Room: other groups already hold the whole allowance.
        let filler = crate::data::GroupPackWrite {
            seq: 1,
            device: [9; 32],
            pack: Some(crate::emoji::Pack {
                name: "big".into(),
                author: "x".into(),
                version: 1,
                sprites: vec![
                    crate::emoji::Sprite {
                        name: "a".into(),
                        rows: vec!["1".repeat(16); 16],
                    };
                    100
                ],
            }),
            broadcast: true,
            over_cap: false,
        };
        for n in 0..10 {
            let mut other = Group {
                id: [20 + n; 16],
                ..Group::default()
            };
            other.pack = Some(filler.clone());
            e.data.groups.push(other);
        }
        e.data.groups[0].pack = None;
        e.data.refresh_group_pack(0);
        e.group_body(
            0,
            [9; 32],
            pack_body(9, 9, Some(pack_bytes("garden", 2, "berry"))),
        );
        let w = e.data.groups[0].pack.as_ref().unwrap();
        assert!(w.over_cap && w.pack.is_none() && w.seq == 9);
        assert!(e.group_pack_not_kept(0));
        assert_eq!(
            rows(e.emoji_sprite_in_group(0, ":garden/berry:")),
            Some(vec!["2".to_string()])
        );
    }

    /// ADR-069, section 10: leaving erases the pack; an old file opens.
    #[test]
    fn leaving_erases_the_pack_and_an_old_group_opens() {
        let rt = runtime();
        let _guard = rt.enter();
        let (mut e, _dir) = pack_engine("pack-leave");
        e.group_body(
            0,
            [9; 32],
            pack_body(5, 9, Some(pack_bytes("garden", 1, "berry"))),
        );
        assert!(kept(&e).is_some());
        e.lose_group_access(0);
        assert!(kept(&e).is_none() && e.data.groups[0].pack.is_none());
        assert!(e.emoji_sprite_in_group(0, ":garden/berry:").is_none());
        let old: Group =
            serde_json::from_str(r#"{"id":[1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1]}"#).unwrap();
        assert!(old.pack.is_none() && old.packs_sent.is_empty() && old.drawable.is_empty());
        let json = serde_json::to_string(&old).unwrap();
        assert!(
            !json.contains("pack"),
            "a group without a pack is written as before"
        );
    }

    /// ADR-069, section 4 and 11: our attach is applied when queued, waits
    /// in the outbox, is refused twice within a minute, and a roster that
    /// takes the role from us puts the register back.
    #[test]
    fn our_attach_waits_in_the_outbox_and_a_lost_role_undoes_it() {
        let rt = runtime();
        let _guard = rt.enter();
        let (mut e, _dir) = offline_engine("pack-mine");
        let me = e.identity_key();
        let mut group = Group {
            id: [7; 16],
            ..Group::default()
        };
        group.set_roster(roster(1, 9, &[2, 9]), &me);
        let mut r = roster(1, 0, &[2]);
        r.admin = me;
        r.members.push(RosterMember {
            ed25519: me,
            curve25519: me,
            nickname: "me".into(),
            reader: [5; 16],
        });
        group.set_roster(r, &me);
        e.data.groups.push(group);
        let raw =
            "termchat-emoji-pack 1\nname: garden\nauthor: lin\nversion: 1\n\n[berry]\n1.\n.1\n";
        let (info, _) = e.install_emoji_pack(raw.as_bytes()).unwrap();
        assert!(e.group_pack_menu(0));
        e.attach_group_pack(0, &info.hash).unwrap();
        assert_eq!(kept(&e).as_deref(), Some("garden v1"));
        assert_eq!(e.data.groups[0].outbox.len(), 1);
        assert!(e.data.groups[0].pack_undo.is_some());
        let other = "termchat-emoji-pack 1\nname: other\nauthor: lin\nversion: 1\n\n[x]\n1\n";
        let (second, _) = e.install_emoji_pack(other.as_bytes()).unwrap();
        let wait = e.attach_group_pack(0, &second.hash).unwrap_err();
        assert!(wait.contains("wait a minute"), "{wait}");
        e.data.groups[0].pack_changed_at = 0;
        assert!(
            e.attach_group_pack(0, &info.hash).is_err(),
            "same pack again"
        );
        // The role goes to member 9 before the write was sent.
        let mut r = roster(2, 9, &[2, 9]);
        r.members.push(RosterMember {
            ed25519: me,
            curve25519: me,
            nickname: "me".into(),
            reader: [5; 16],
        });
        e.data.groups[0].set_roster(r, &me);
        e.drop_pack_if_not_main(0);
        assert!(kept(&e).is_none() && e.data.groups[0].outbox.is_empty());
        assert!(!e.group_pack_menu(0), "a member sees no item");
        assert!(e.attach_group_pack(0, &info.hash).is_err());
    }

    /// ADR-065, section 4: over a catch-up gap the net membership change is
    /// written once at the final roster number, with no guessed signer.
    #[test]
    fn a_catchup_gap_leaves_membership_rows_unattributed() {
        let before = roster(1, 9, &[1, 2]);
        let after = roster(3, 9, &[1, 3]);
        let events = settled_modlog_events(&before, &[[9; 32]], &after, &[]);
        assert_eq!(
            events,
            vec![
                ModLogEvent::Removed {
                    by: None,
                    member: [2; 32],
                    roster: Some(3),
                },
                ModLogEvent::Added {
                    by: None,
                    member: [3; 32],
                    roster: 3,
                },
            ]
        );
    }

    /// Audit 2026-12-07, finding 6: a handover, then a removal we skipped,
    /// stays two facts; the removal has no guessed signer.
    #[test]
    fn a_skipped_removal_after_a_handover_is_not_a_goodbye() {
        let before = roster(1, 9, &[1, 9]);
        let after = roster(3, 1, &[1]);
        let list = AdminList {
            group: [7; 16],
            no: 2,
            signer: [9; 32],
            admins: vec![[1; 32]],
            resign: None,
            signature: [1; 64],
        };
        let events = settled_modlog_events(&before, &[[9; 32]], &after, &[list]);
        assert_eq!(
            events,
            vec![
                ModLogEvent::AdminHandedOver {
                    by: [9; 32],
                    successor: [1; 32],
                    left_group: false,
                    roster: 2,
                },
                ModLogEvent::Removed {
                    by: None,
                    member: [9; 32],
                    roster: Some(3),
                },
            ]
        );
    }

    /// ADR-065, section 3: additions inside one list keep their order in the
    /// verified `admins` vector, after removals.
    #[test]
    fn role_rows_follow_the_verified_list_order() {
        let before = roster(1, 9, &[1, 2, 3, 9]);
        let after = roster(2, 9, &[1, 2, 3, 9]);
        let mut list = AdminList {
            group: [7; 16],
            no: 2,
            signer: [9; 32],
            admins: vec![[9; 32], [2; 32], [1; 32]],
            resign: None,
            signature: [0; 64],
        };
        list.signature = [1; 64];
        let events = settled_modlog_events(&before, &[[9; 32]], &after, &[list]);
        assert_eq!(
            events,
            vec![
                ModLogEvent::AdminMade {
                    by: [9; 32],
                    member: [2; 32],
                    roster: 2,
                },
                ModLogEvent::AdminMade {
                    by: [9; 32],
                    member: [1; 32],
                    roster: 2,
                },
            ]
        );
    }
    /// ADR-042, amendment 5: a sender's next write wins even inside one
    /// second; equal-time conflicts follow the wire ordering rule.
    #[tokio::test]
    async fn a_next_mute_write_wins_and_equal_time_follows_the_rule() {
        let (mut e, dir) = offline_engine("mute-order");
        let g = e.create_group("ops").unwrap();
        let me = e.me();
        let member = [7; 32];
        let row = |key: Ed25519Key, byte: u8| RosterMember {
            ed25519: key,
            curve25519: [byte; 32],
            nickname: byte.to_string(),
            reader: [byte; 16],
        };
        e.data.groups[g].roster.as_mut().unwrap().members = vec![row(me, 1), row(member, 7)];
        e.mute_member(g, &member, proto::MUTE_HOUR).unwrap();
        let first = e.data.groups[g].mute_of(&member).copied().unwrap();
        e.unmute_member(g, &member).unwrap();
        let lifted = e.data.groups[g].mute_of(&member).copied().unwrap();
        assert!(lifted.until.is_none() && lifted.at > first.at);

        let base = lifted.at + 1;
        e.apply_mod_mute(g, me, member, 0, base, Some(base + proto::MUTE_HOUR));
        e.apply_mod_mute(g, me, member, 0, base, Some(base + proto::MUTE_DAY));
        assert_eq!(
            e.data.groups[g].mute_of(&member).unwrap().until,
            Some(base + proto::MUTE_DAY)
        );
        e.apply_mod_mute(g, me, member, 0, base, None);
        assert_eq!(
            e.data.groups[g].mute_of(&member).unwrap().until,
            Some(base + proto::MUTE_DAY),
            "on one key and time a mute still beats an unmute"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// ADR-066: a verified removal wipes the event, its answers, reactions,
    /// queued writes and local reminder together.
    #[tokio::test]
    async fn event_removal_wipes_everything_that_belongs_to_it() {
        let (mut e, dir) = offline_engine("event-removal");
        let g = e.create_group("ops").unwrap();
        let author = [7; 32];
        let id = 77;
        let start = now() + 3600;
        e.data.groups[g].messages.push(Msg {
            text: "Picnic".into(),
            status: Status::Received,
            file: None,
            poll: None,
            event: Some(EventData::new(start, Some(1800), None, None)),
            author: Some(author),
            id: Some(id),
            once: None,
            ..Default::default()
        });
        e.data.groups[g].messages[0]
            .event
            .as_mut()
            .unwrap()
            .rsvps
            .push(Rsvp {
                member: [8; 32],
                device: [8; 32],
                seq: 1,
                answer: proto::RSVP_GOING,
            });
        e.data.groups[g].set_reaction(id, author, Some(0));
        e.data.groups[g].outbox.push(Body::Rsvp {
            target: Ref { id, theirs: true },
            author,
            answer: proto::RSVP_GOING,
            seq: 1,
        });
        e.data.groups[g].outbox.push(Body::EventChange {
            id,
            seq: 1,
            change: EventUpdate::Cancel,
        });
        e.data.groups[g].later.push(crate::data::Later {
            at: start - 900,
            remind: true,
            of: Some(id),
            author: Some(author),
            event_offset: Some(900),
            ..Default::default()
        });

        assert!(e.apply_mod_delete(g, [9; 32], Ref { id, theirs: true }, author, 1));
        let group = &e.data.groups[g];
        assert!(group.messages[0].event.is_none());
        assert!(group.messages[0].removed_by.is_some());
        assert!(group.reactions.is_empty());
        assert!(group.later.is_empty());
        assert!(
            !group
                .outbox
                .iter()
                .any(|body| matches!(body, Body::Rsvp { .. } | Body::EventChange { .. }))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Audit 2026-12-08, finding 4: two authors' events with one id; moving
    /// ours moves our reminder, not by the first row with that id.
    #[tokio::test]
    async fn a_moved_event_moves_its_own_reminder_when_ids_collide() {
        let (mut e, dir) = offline_engine("event-same-id");
        let g = e.create_group("ops").unwrap();
        let (id, start) = (77, now() + 7200);
        let event = |author, mine| {
            let mut m = Msg::default();
            m.text = "Picnic".into();
            m.status = Status::Received;
            m.event = Some(EventData::new(start, None, None, None));
            m.author = author;
            m.mine = mine;
            m.id = Some(id);
            m
        };
        e.data.groups[g].messages.push(event(Some([7; 32]), false));
        e.data.groups[g].messages.push(event(None, true));
        e.data.groups[g].later.push(crate::data::Later {
            at: start - 900,
            remind: true,
            of: Some(id),
            author_mine: true,
            event_offset: Some(900),
            ..Default::default()
        });
        let moved = start + 3600;
        if let Some(ev) = e.data.groups[g].messages[1].event.as_mut() {
            ev.starts_at = moved;
        }
        e.sync_event_reminders(g, id, None);
        assert_eq!(e.data.groups[g].later[0].at, moved - 900);
        // Deleting it takes the reminder in the same save (finding 3).
        e.data.groups[g].messages[1].status = Status::Sent;
        e.delete_group_message(g, 1).unwrap();
        assert!(e.data.groups[g].later.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// ADR-042, amendment 5: an action naming the next admin list waits for
    /// it; one naming a list already passed over is dropped.
    #[tokio::test]
    async fn a_removal_ahead_of_its_admin_list_waits_for_it() {
        let (mut e, dir) = offline_engine("remove-ahead");
        let g = e.create_group("ops").unwrap();
        let me = e.me();
        let moderator = [9; 32];
        let author = [7; 32];
        let member = |key: Ed25519Key, byte: u8| RosterMember {
            ed25519: key,
            curve25519: [byte; 32],
            nickname: byte.to_string(),
            reader: [byte; 16],
        };
        e.data.groups[g].roster.as_mut().unwrap().members =
            vec![member(me, 1), member(moderator, 9), member(author, 7)];
        for id in [77, 78] {
            e.data.groups[g].messages.push(Msg {
                text: "paper".into(),
                status: Status::Received,
                file: None,
                poll: None,
                event: None,
                author: Some(author),
                id: Some(id),
                once: None,
                ..Default::default()
            });
        }
        e.make_moderator(g, &moderator).unwrap();
        let no = e.data.groups[g].current_admin_no();
        let target = |id| Ref { id, theirs: true };
        // Stand-in for the next admin lists: same signature, so the
        // moderator set stays bound to them.
        let next = |e: &mut Engine, n: u64| {
            let mut list = e.data.groups[g].admins.last().unwrap().clone();
            list.no = n;
            e.data.groups[g].admins.push(list);
        };

        e.hear_mod_delete(g, moderator, target(77), author, no + 1);
        e.hear_mod_delete(g, moderator, target(77), author, no + 1);
        assert!(!e.data.groups[g].messages[0].deleted);
        assert_eq!(
            e.data.groups[g].pending_mod.len(),
            1,
            "a repeat is held once"
        );
        next(&mut e, no + 1);
        e.take_mod_actions(g);
        assert!(e.data.groups[g].messages[0].deleted);
        assert!(e.data.groups[g].pending_mod.is_empty());

        e.hear_mod_delete(g, moderator, target(78), author, no + 2);
        next(&mut e, no + 3);
        e.take_mod_actions(g);
        assert!(
            !e.data.groups[g].messages[1].deleted,
            "revoked by a newer list"
        );
        assert!(e.data.groups[g].pending_mod.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// ADR-042, amendment 5: the direction bit is part of the target, so a
    /// forged opposite-direction reference cannot remove the author's line.
    #[tokio::test]
    async fn a_removal_needs_the_target_direction() {
        let (mut e, dir) = offline_engine("remove-direction");
        let g = e.create_group("ops").unwrap();
        let me = e.me();
        let moderator = [9; 32];
        let author = [7; 32];
        let member = |key: Ed25519Key, byte: u8| RosterMember {
            ed25519: key,
            curve25519: [byte; 32],
            nickname: byte.to_string(),
            reader: [byte; 16],
        };
        e.data.groups[g].roster.as_mut().unwrap().members =
            vec![member(me, 1), member(moderator, 9), member(author, 7)];
        e.data.groups[g].messages.push(Msg {
            text: "paper".into(),
            status: Status::Received,
            file: None,
            poll: None,
            event: None,
            author: Some(author),
            id: Some(77),
            once: None,
            ..Default::default()
        });
        e.make_moderator(g, &moderator).unwrap();
        let list_no = e.data.groups[g].current_admin_no();
        e.hear_mod_delete(
            g,
            moderator,
            Ref {
                id: 77,
                theirs: false,
            },
            author,
            list_no,
        );
        assert!(!e.data.groups[g].messages[0].deleted);
        e.hear_mod_delete(
            g,
            moderator,
            Ref {
                id: 77,
                theirs: true,
            },
            author,
            list_no,
        );
        assert!(e.data.groups[g].messages[0].deleted);
        assert_eq!(e.data.groups[g].messages[0].removed_by, Some(moderator));

        // A removal heard before its message: the late message arrives wiped,
        // unread and silent.
        let late = Ref {
            id: 78,
            theirs: true,
        };
        e.hear_mod_delete(g, moderator, late, author, list_no);
        e.happened.clear();
        let unread = e.data.groups[g].unread;
        e.group_body(
            g,
            author,
            Body::Message {
                id: 78,
                sent_at: 0,
                expires_in: None,
                reply_to: None,
                text: "late".into(),
            },
        );
        let row = e.data.groups[g].messages.last().unwrap();
        assert_eq!(row.id, Some(78));
        assert!(row.deleted && row.text.is_empty());
        assert_eq!(row.removed_by, Some(moderator));
        assert_eq!(e.data.groups[g].unread, unread);
        assert!(e.happened.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// ADR-042, amendment 5: clock skew uses the same 24-hour bound as a
    /// pin; only farther future writes are dropped.
    #[tokio::test]
    async fn a_mute_write_is_accepted_within_the_pin_clock_bound() {
        let (mut e, dir) = offline_engine("mute-clock");
        let g = e.create_group("ops").unwrap();
        let me = e.me();
        let moderator = [9; 32];
        let member = |key: Ed25519Key, byte: u8| RosterMember {
            ed25519: key,
            curve25519: [byte; 32],
            nickname: byte.to_string(),
            reader: [byte; 16],
        };
        let near = [7; 32];
        let far = [6; 32];
        e.data.groups[g].roster.as_mut().unwrap().members = vec![
            member(me, 1),
            member(moderator, 9),
            member(near, 7),
            member(far, 6),
        ];
        e.make_moderator(g, &moderator).unwrap();
        let list_no = e.data.groups[g].current_admin_no();
        // Wall seconds move while the test runs: stay clearly inside and
        // clearly outside the bound instead of exactly on either edge.
        let at = now() + crate::engine::PIN_CLOCK_AHEAD - 2;
        e.hear_mod_mute(g, me, near, list_no, at, Some(at + proto::MUTE_HOUR));
        assert!(e.data.groups[g].mute_of(&near).is_some());
        let at = now() + crate::engine::PIN_CLOCK_AHEAD + 60;
        e.hear_mod_mute(g, me, far, list_no, at, Some(at + proto::MUTE_HOUR));
        assert!(e.data.groups[g].mute_of(&far).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// ADR-042, amendment 5: because the companion names one exact admin
    /// list, the main admin reissues even an unchanged moderator set on each
    /// fresh list. Otherwise eight bounded chain entries would hide it.
    #[tokio::test]
    async fn moderator_companion_is_reissued_on_nine_admin_lists() {
        let (mut e, dir) = offline_engine("moderator-chain");
        let g = e.create_group("ops").unwrap();
        let me = e.me();
        let moderator = [9; 32];
        let helper = [8; 32];
        let member = |key: Ed25519Key, byte: u8| RosterMember {
            ed25519: key,
            curve25519: [byte; 32],
            nickname: byte.to_string(),
            reader: [byte; 16],
        };
        e.data.groups[g].roster.as_mut().unwrap().members =
            vec![member(me, 1), member(moderator, 9), member(helper, 8)];
        e.make_moderator(g, &moderator).unwrap();
        for round in 0..9 {
            let mut admins = vec![me];
            if round % 2 == 0 {
                admins.push(helper);
            }
            // The echo that would settle a roster online is not part of this
            // state-machine test.
            e.data.groups[g].unconfirmed = None;
            e.publish_admins(g, admins, None, None).unwrap();
        }
        let group = &e.data.groups[g];
        assert_eq!(group.admins.len(), proto::MAX_ADMIN_CHAIN);
        let latest = group.admins.last().unwrap();
        let companion = group.moderator_list().unwrap();
        assert_eq!(companion.no, latest.no);
        assert_eq!(companion.admin_signature, latest.signature);
        assert_eq!(group.moderator_keys(), vec![moderator]);
        let _ = std::fs::remove_dir_all(dir);
    }

    // S5 (audit 2026-12-08): model tests over the post-Megolm seam. Every
    // `Wire` is exactly what `group_receive` hands to `group_body` after the
    // ciphertext authenticated its sender device; the tests choose the order.
    #[derive(Clone)]
    struct Wire {
        label: &'static str,
        device: Ed25519Key,
        body: Body,
    }

    struct EngineSnap {
        core: String,
        data: crate::data::Data,
    }

    struct ModelWorld {
        engines: Vec<Engine>,
        snaps: Vec<EngineSnap>,
        dir: std::path::PathBuf,
        gid: GroupId,
        admin: Client,
        helper: Client,
        moderator: Client,
        target: Client,
        multi: Client,
        multi2: Client,
        initial: Roster,
    }

    fn key(client: &Client) -> Ed25519Key {
        client.identity().ed25519
    }

    fn roster_member(identity: &proto::Identity, n: u8, nickname: &str) -> RosterMember {
        RosterMember {
            ed25519: identity.ed25519,
            curve25519: identity.curve25519,
            nickname: nickname.into(),
            reader: [n; 16],
        }
    }

    fn signed_roster(
        signer: &Client,
        group: GroupId,
        no: u64,
        members: Vec<RosterMember>,
    ) -> Roster {
        let mut roster = Roster {
            group,
            no,
            admin: key(signer),
            name: "model".into(),
            members,
            expires_in: None,
            signature: [0; 64],
        };
        roster.signature = signer.sign_roster(&roster.signed_bytes());
        roster
    }

    fn signed_admins(
        signer: &Client,
        group: GroupId,
        no: u64,
        admins: Vec<Ed25519Key>,
        resign: Option<proto::Resign>,
    ) -> AdminList {
        let mut list = AdminList {
            group,
            no,
            signer: key(signer),
            admins,
            resign,
            signature: [0; 64],
        };
        list.signature = signer.sign_admins(&list);
        list
    }

    fn signed_moderators(
        signer: &Client,
        admin: &AdminList,
        moderators: Vec<Ed25519Key>,
    ) -> ModeratorList {
        let mut list = ModeratorList {
            group: admin.group,
            no: admin.no,
            signer: key(signer),
            admin_signature: admin.signature,
            moderators,
            signature: [0; 64],
        };
        list.signature = signer.sign_moderators(&list);
        list
    }

    fn signed_devices(owner: &Client, linked: &[&Client], no: u64) -> proto::DeviceList {
        let identity = owner.identity();
        let mut devices = vec![proto::Device {
            ed25519: identity.ed25519,
            curve25519: identity.curve25519,
            proof: owner.device_proof(&identity.ed25519),
        }];
        for device in linked {
            let id = device.identity();
            devices.push(proto::Device {
                ed25519: id.ed25519,
                curve25519: id.curve25519,
                proof: device.device_proof(&identity.ed25519),
            });
        }
        let mut list = proto::DeviceList {
            identity: identity.ed25519,
            no,
            devices,
            signature: [0; 64],
        };
        list.signature = owner.sign_devices(&list).unwrap();
        list
    }

    fn bare_engine(tag: &str, n: usize, dir: &std::path::Path) -> Engine {
        std::fs::create_dir_all(dir).unwrap();
        let key = termchat_core::create_file_key(
            b"group model tests",
            termchat_core::KdfParams {
                m_kib: 8,
                t: 1,
                p: 1,
            },
        )
        .unwrap();
        let data = crate::data::Data {
            nickname: tag.into(),
            news_seen: env!("CARGO_PKG_VERSION").into(),
            understands_resent: true,
            levels_handed: true,
            ..crate::data::Data::default()
        };
        let mut engine = Engine::open(
            Client::default(),
            key,
            data,
            dir.join(format!("state-{n}")),
            None,
            None,
            true,
        )
        .unwrap();
        engine.memory_only = true;
        *engine
    }

    fn model_world(tag: &str) -> ModelWorld {
        let dir =
            std::env::temp_dir().join(format!("termchat-group-model-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut engines: Vec<Engine> = ["one", "two", "three"]
            .iter()
            .enumerate()
            .map(|(n, name)| bare_engine(name, n, &dir))
            .collect();
        let (admin, helper, moderator, target, multi, multi2) = (
            Client::default(),
            Client::default(),
            Client::default(),
            Client::default(),
            Client::default(),
            Client::default(),
        );
        let gid = [23; 16];
        let mut rows = Vec::new();
        for (n, (client, name)) in [
            (&admin, "admin"),
            (&helper, "helper"),
            (&moderator, "moder"),
            (&target, "target"),
            (&multi, "multi"),
        ]
        .into_iter()
        .enumerate()
        {
            rows.push(roster_member(&client.identity(), n as u8 + 1, name));
        }
        for (n, engine) in engines.iter().enumerate() {
            let id = engine.core().identity();
            rows.push(roster_member(&id, n as u8 + 20, &format!("observer{n}")));
        }
        let initial = signed_roster(&admin, gid, 1, rows);
        let devices = signed_devices(&multi, &[&multi2], 1);
        let readers = vec![(key(&multi2), [30; 16])];
        for engine in &mut engines {
            let me = engine.me();
            let mut group = Group {
                id: gid,
                relay_url: "ws://127.0.0.1:9/".into(),
                send_id: [77; 16],
                ..Group::default()
            };
            group.set_roster(initial.clone(), &me);
            group
                .member_devices
                .push((key(&multi), devices.clone(), readers.clone()));
            engine.data.groups.push(group);
            engine.start_group_session(0);
        }
        let snaps = engines
            .iter()
            .map(|engine| EngineSnap {
                core: engine.core().export().unwrap().as_str().to_owned(),
                data: engine.data.clone(),
            })
            .collect();
        ModelWorld {
            engines,
            snaps,
            dir,
            gid,
            admin,
            helper,
            moderator,
            target,
            multi,
            multi2,
            initial,
        }
    }

    impl ModelWorld {
        fn keys(&self) -> [Ed25519Key; 5] {
            [
                key(&self.admin),
                key(&self.helper),
                key(&self.moderator),
                key(&self.target),
                key(&self.multi),
            ]
        }

        fn recapture(&mut self) {
            self.snaps = self
                .engines
                .iter()
                .map(|engine| EngineSnap {
                    core: engine.core().export().unwrap().as_str().to_owned(),
                    data: engine.data.clone(),
                })
                .collect();
        }

        fn reset(&mut self) {
            for (engine, snap) in self.engines.iter_mut().zip(&self.snaps) {
                let core = Client::import(&snap.core).unwrap();
                {
                    let mut guard = engine.core();
                    *guard = core;
                }
                engine.data = snap.data.clone();
                engine.links.clear();
                engine.group_writes.clear();
                engine.group_move_retries.clear();
                engine.group_read.clear();
                engine.group_subscribing.clear();
                engine.retiring.clear();
                while engine.events.try_recv().is_ok() {}
                engine.connected = false;
                engine.update = None;
                engine.open = None;
                engine.open_group = None;
                engine.happened.clear();
                engine.leaving = None;
                engine.gone = false;
                engine.unsaved.clear();
                engine.held = None;
                engine.chunks.clear();
                engine.parts_out.clear();
                engine.acks_out.clear();
                engine.status_out.clear();
                engine.observing = false;
                engine.saves = 0;
                engine.saved_at = Instant::now();
                engine.save_failed = false;
                engine.broken_disk = false;
                engine.memory_only = true;
                engine.heartbeat = None;
                engine.unreachable.clear();
                engine.reclaim = None;
                engine.claiming.clear();
                while engine.ai_results.try_recv().is_ok() {}
                engine.ai_in_flight.clear();
                engine.ai_cancel.clear();
                engine.ai_generations.clear();
                engine.ai_pending.clear();
                engine.ai_payloads.clear();
                engine.ai_finished = 0;
            }
        }

        fn deliver(&mut self, orders: &[Vec<usize>], wires: &[Wire], twice: bool) {
            for (engine, order) in self.engines.iter_mut().zip(orders) {
                for &n in order {
                    let wire = &wires[n];
                    engine.group_body(0, wire.device, wire.body.clone());
                    if twice {
                        engine.group_body(0, wire.device, wire.body.clone());
                    }
                }
            }
        }
    }

    impl Drop for ModelWorld {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn permutations(n: usize) -> Vec<Vec<usize>> {
        if n == 0 {
            return vec![Vec::new()];
        }
        let mut out = Vec::new();
        for mut prefix in permutations(n - 1) {
            for at in 0..n {
                let mut one = prefix.clone();
                one.insert(at, n - 1);
                out.push(one);
            }
            prefix.clear();
        }
        out
    }

    struct XorShift(u64);

    impl XorShift {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    fn shuffled(n: usize, seed: u64) -> Vec<usize> {
        let mut order: Vec<usize> = (0..n).collect();
        let mut random = XorShift(seed.max(1));
        for n in (1..n).rev() {
            let at = (random.next() % (n as u64 + 1)) as usize;
            order.swap(n, at);
        }
        order
    }

    fn lane_order(order: &[usize], lane: usize) -> Vec<usize> {
        match lane {
            0 => order.to_vec(),
            1 => order.iter().rev().copied().collect(),
            _ => {
                let cut = order.len() / 2;
                order[cut..].iter().chain(&order[..cut]).copied().collect()
            }
        }
    }

    fn order_context(seed: u64, orders: &[Vec<usize>], wires: &[Wire]) -> String {
        let lanes = orders
            .iter()
            .map(|order| {
                order
                    .iter()
                    .map(|&n| wires[n].label)
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .collect::<Vec<_>>()
            .join(" | ");
        format!("seed {seed}; lanes [{lanes}]")
    }

    /// Moderation model on an already settled role state: deletes may reach
    /// the tombstone register before their target, mutes form one register,
    /// forged actions never apply, and repeats do not duplicate log rows.
    #[tokio::test]
    async fn model_moderation_actions_converge_under_permutations() {
        let mut world = model_world("moderation");
        let [admin, _, moderator, target, _] = world.keys();
        let a2 = signed_admins(&world.admin, world.gid, 2, vec![admin], None);
        let r2 = signed_roster(&world.admin, world.gid, 2, world.initial.members.clone());
        let mods = signed_moderators(&world.admin, &a2, vec![moderator]);
        for engine in &mut world.engines {
            let me = engine.me();
            let group = &mut engine.data.groups[0];
            group.set_roster(r2.clone(), &me);
            group.admins = vec![a2.clone()];
            group.admin_no = 2;
            group.moderators = vec![mods.clone()];
        }
        world.recapture();
        let at = now() + 10;
        let wires = vec![
            Wire {
                label: "target-message",
                device: target,
                body: Body::Message {
                    id: 42,
                    sent_at: now(),
                    expires_in: None,
                    reply_to: None,
                    text: "target wrote".into(),
                },
            },
            Wire {
                label: "mod-delete",
                device: moderator,
                body: Body::ModDelete {
                    target: Ref {
                        id: 42,
                        theirs: true,
                    },
                    author: target,
                    list_no: 2,
                },
            },
            Wire {
                label: "mod-mute",
                device: moderator,
                body: Body::ModMute {
                    member: target,
                    list_no: 2,
                    at,
                    until: Some(at + proto::MUTE_HOUR),
                },
            },
            Wire {
                label: "forged-delete",
                device: target,
                body: Body::ModDelete {
                    target: Ref {
                        id: 42,
                        theirs: false,
                    },
                    author: moderator,
                    list_no: 2,
                },
            },
        ];
        for (seed, permutation) in permutations(wires.len()).into_iter().enumerate() {
            world.reset();
            let orders: Vec<Vec<usize>> = (0..world.engines.len())
                .map(|lane| lane_order(&permutation, lane))
                .collect();
            world.deliver(&orders, &wires, true);
            let context = order_context(seed as u64 + 1, &orders, &wires);
            let mut expected_log = None;
            for engine in &world.engines {
                let group = &engine.data.groups[0];
                assert_eq!(group.moderator_keys(), vec![moderator], "{context}");
                assert!(group.pending_mod.is_empty(), "{context}");
                if let Some(row) = group.messages.iter().find(|m| m.id == Some(42)) {
                    assert!(row.deleted, "{context}");
                    assert_eq!(row.removed_by, Some(moderator), "{context}");
                }
                assert_eq!(
                    group.mute_of(&target).map(|m| (m.at, m.until)),
                    Some((at, Some(at + proto::MUTE_HOUR))),
                    "{context}"
                );
                let mut log: Vec<String> = group
                    .modlog
                    .iter()
                    .map(|row| format!("{:?}", row.event))
                    .collect();
                log.sort();
                if let Some(previous) = expected_log.take() {
                    assert_eq!(previous, log, "moderation logs diverged: {context}");
                } else {
                    expected_log = Some(log);
                }
            }
            let log = expected_log.unwrap();
            assert_eq!(
                log.iter()
                    .filter(|event| event.contains("MessageRemoved"))
                    .count(),
                1,
                "duplicate or forged removal rows: {context}"
            );
            assert_eq!(
                log.iter()
                    .filter(|event| event.contains("MemberMuted"))
                    .count(),
                1,
                "duplicate mute rows: {context}"
            );
        }
    }

    /// `(seq, device)` and clock registers that have no roster dependency:
    /// all participants reach the same final pin, group profile and group
    /// pack state, however the writes are ordered or repeated.
    #[tokio::test]
    async fn model_pin_profile_and_pack_registers_converge() {
        let mut world = model_world("registers");
        let [admin, _, _, target, multi] = world.keys();
        let multi2 = key(&world.multi2);
        let base = now();
        let target_ref = Ref {
            id: 70,
            theirs: true,
        };
        let wires = vec![
            Wire {
                label: "pin",
                device: admin,
                body: Body::Pin {
                    target: Some(target_ref),
                    author: Some(target),
                    at: base + 10,
                },
            },
            Wire {
                label: "unpin-newer",
                device: admin,
                body: Body::Pin {
                    target: None,
                    author: None,
                    at: base + 20,
                },
            },
            Wire {
                label: "profile-primary",
                device: multi,
                body: Body::GroupProfile {
                    group: world.gid,
                    seq: base + 10,
                    device: multi,
                    nickname: Some("primary".into()),
                    icon: Some(1),
                },
            },
            Wire {
                label: "profile-linked-newer",
                device: multi2,
                body: Body::GroupProfile {
                    group: world.gid,
                    seq: base + 20,
                    device: multi2,
                    nickname: Some("linked".into()),
                    icon: Some(2),
                },
            },
            Wire {
                label: "pack-attach",
                device: admin,
                body: Body::GroupPack {
                    group: world.gid,
                    seq: base + 30,
                    device: admin,
                    pack: Some(pack_bytes("garden", 1, "berry")),
                },
            },
            Wire {
                label: "pack-detach-newer",
                device: admin,
                body: Body::GroupPack {
                    group: world.gid,
                    seq: base + 40,
                    device: admin,
                    pack: None,
                },
            },
        ];
        for (seed, permutation) in permutations(wires.len()).into_iter().enumerate() {
            world.reset();
            let orders: Vec<Vec<usize>> = (0..world.engines.len())
                .map(|lane| lane_order(&permutation, lane))
                .collect();
            world.deliver(&orders, &wires, true);
            let context = order_context(seed as u64 + 1, &orders, &wires);
            let mut expected = None;
            for engine in &world.engines {
                let group = &engine.data.groups[0];
                let got = (
                    group.pin,
                    group.pin_heard,
                    group
                        .profile_of(&multi)
                        .map(|p| (p.seq, p.device, p.nickname.clone(), p.icon, p.broadcast)),
                    group
                        .pack
                        .as_ref()
                        .map(|w| (w.seq, w.device, w.pack.is_some(), w.broadcast, w.over_cap)),
                    group.pack_heard,
                );
                if let Some(previous) = expected.take() {
                    assert_eq!(previous, got, "register states diverged: {context}");
                } else {
                    expected = Some(got);
                }
            }
            let (pin, pin_heard, profile, pack, pack_heard) = expected.unwrap();
            assert_eq!(
                pin.map(|p| (p.at, p.target)),
                Some((base + 20, None)),
                "{context}"
            );
            assert_eq!(
                pin_heard.map(|p| (p.at, p.target)),
                Some((base + 20, None)),
                "{context}"
            );
            let profile = profile.unwrap();
            assert_eq!(
                (profile.0, profile.1, profile.2.as_deref(), profile.3),
                (base + 20, multi2, Some("linked"), Some(2)),
                "{context}"
            );
            assert_eq!(
                pack,
                Some((base + 40, admin, false, true, false)),
                "{context}"
            );
            assert_eq!(pack_heard, Some((base + 40, admin)), "{context}");
        }
    }

    /// Poll ballots, event RSVPs and event-time writes converge for the
    /// orders ADR-057/ADR-066 actually define. Poll close is deliberately not
    /// in the write set: the ADR names its race with a vote order-dependent.
    #[tokio::test]
    async fn model_poll_votes_and_event_rsvps_converge() {
        let mut world = model_world("votes");
        let [_, _, moderator, target, multi] = world.keys();
        let multi2 = key(&world.multi2);
        let create = vec![
            Wire {
                label: "poll",
                device: target,
                body: Body::Poll {
                    id: 50,
                    sent_at: now(),
                    expires_in: None,
                    question: "when".into(),
                    options: vec!["one".into(), "two".into()],
                    multi: false,
                },
            },
            Wire {
                label: "event",
                device: target,
                body: Body::Event {
                    id: 60,
                    sent_at: now(),
                    expires_in: None,
                    title: "walk".into(),
                    starts_at: now() + 3600,
                    duration: Some(1800),
                    place: None,
                },
            },
        ];
        let order = vec![vec![0, 1], vec![0, 1], vec![0, 1]];
        world.deliver(&order, &create, false);
        world.recapture();
        let wires = vec![
            Wire {
                label: "vote-one",
                device: moderator,
                body: Body::Vote {
                    target: Ref {
                        id: 50,
                        theirs: true,
                    },
                    author: target,
                    choices: vec![0],
                    seq: 10,
                },
            },
            Wire {
                label: "vote-two-newer",
                device: moderator,
                body: Body::Vote {
                    target: Ref {
                        id: 50,
                        theirs: true,
                    },
                    author: target,
                    choices: vec![1],
                    seq: 20,
                },
            },
            Wire {
                label: "linked-vote",
                device: multi2,
                body: Body::Vote {
                    target: Ref {
                        id: 50,
                        theirs: true,
                    },
                    author: target,
                    choices: vec![1],
                    seq: 15,
                },
            },
            Wire {
                label: "rsvp-going",
                device: moderator,
                body: Body::Rsvp {
                    target: Ref {
                        id: 60,
                        theirs: true,
                    },
                    author: target,
                    answer: 1,
                    seq: 10,
                },
            },
            Wire {
                label: "rsvp-maybe-newer",
                device: moderator,
                body: Body::Rsvp {
                    target: Ref {
                        id: 60,
                        theirs: true,
                    },
                    author: target,
                    answer: 2,
                    seq: 20,
                },
            },
            Wire {
                label: "event-change",
                device: target,
                body: Body::EventChange {
                    id: 60,
                    seq: 30,
                    change: EventUpdate::Time {
                        starts_at: now() + 7200,
                        duration: Some(3600),
                    },
                },
            },
        ];
        for seed in [3_u64, 11, 42, 77, 12345, 0x5eed] {
            world.reset();
            let orders: Vec<Vec<usize>> = (0..world.engines.len())
                .map(|lane| shuffled(wires.len(), seed ^ (0x9e37_79b9 * (lane as u64 + 1))))
                .collect();
            world.deliver(&orders, &wires, true);
            let context = order_context(seed, &orders, &wires);
            let mut expected = None;
            for engine in &world.engines {
                let group = &engine.data.groups[0];
                let poll = group
                    .messages
                    .iter()
                    .find_map(|m| m.poll.as_ref())
                    .unwrap_or_else(|| panic!("poll missing: {context}"));
                let event = group
                    .messages
                    .iter()
                    .find_map(|m| m.event.as_ref())
                    .unwrap_or_else(|| panic!("event missing: {context}"));
                let mut ballots = poll
                    .ballots
                    .iter()
                    .map(|b| (b.member, b.device, b.seq, b.choices.clone()))
                    .collect::<Vec<_>>();
                ballots.sort();
                let mut rsvps = event
                    .rsvps
                    .iter()
                    .map(|r| (r.member, r.device, r.seq, r.answer))
                    .collect::<Vec<_>>();
                rsvps.sort();
                let got = (
                    ballots,
                    rsvps,
                    (
                        event.starts_at,
                        event.duration,
                        event.change_seq,
                        event.change_device,
                    ),
                );
                if let Some(previous) = expected.take() {
                    assert_eq!(previous, got, "vote states diverged: {context}");
                } else {
                    expected = Some(got);
                }
            }
            let (ballots, rsvps, change) = expected.unwrap();
            let mut want = vec![
                (moderator, moderator, 20, vec![1]),
                (multi, multi2, 15, vec![1]),
            ];
            want.sort();
            assert_eq!(ballots, want, "{context}");
            assert_eq!(rsvps, vec![(moderator, moderator, 20, 2)], "{context}");
            assert_eq!(change.2, 30, "{context}");
            assert_eq!(change.3, target, "{context}");
        }
    }
}
