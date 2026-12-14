//! ADR-078: joining a group with a one-time code, no contact either way.
//!
//! The issuer's primary device makes a code; the applicant's primary device
//! asks with it on the issuer's invite queue, in a pre-key message like a
//! contact request. A live code spends once. The answer — full, or the
//! roster that already names the applicant — comes on a reply queue the
//! applicant made for this alone. Neither side ever gets a contact row,
//! and the exchange leaves nothing in backups or on other devices (slice A).

use std::time::{Duration, Instant};

use subtle::ConstantTimeEq;
use termchat_proto::{
    self as proto, Body, ClientFrame, Ed25519Key, GroupCode, GroupId, GroupJoinInvite, QueueId,
};

use termchat_proto::ServerFrame;

use crate::data::{JoiningGroup, Queue};
use crate::engine::group::FULL;
use crate::engine::{Link, new_code, now};
use crate::{Engine, Happened, data};

/// A live code is good for a day at most (ADR-078).
pub const CODE_TTL: u64 = 24 * 3600;
/// Live codes one device holds at a time, over all groups.
pub const MAX_LIVE_CODES: usize = 5;
/// Issues per device and rolling 24 hours, spent or not.
pub const MAX_ISSUES_PER_DAY: usize = 10;
/// An admission or an outgoing join waits this long, then lapses.
const JOIN_TTL: u64 = 24 * 3600;

/// The exact slice-A line in the joined group (ADR-078, owner amendment 2).
pub const ONLY_THIS_DEVICE: &str =
    "Only this device joined. Your other devices will follow in a later version.";

/// The synthetic owner of a join link, the way groups key theirs: distinct
/// from every identity and contact, so no frame of either is ever mixed up.
pub fn join_who(invite_send_id: &QueueId) -> Ed25519Key {
    let mut who = [0x6a; 32];
    who[..16].copy_from_slice(invite_send_id);
    who
}

impl Engine {
    /// True while the link belongs to the join in flight, if any.
    pub(super) fn join_of_link(&self, link: &Link) -> bool {
        self.data
            .joining
            .as_ref()
            .is_some_and(|j| join_who(&j.invite_send_id) == link.who && j.relay_url == link.relay)
    }

    pub(super) fn join_links(&self) -> Vec<(Link, Option<String>)> {
        self.data
            .joining
            .as_ref()
            .map(|j| {
                let link = Link {
                    who: join_who(&j.invite_send_id),
                    relay: j.relay_url.clone(),
                };
                vec![(link, j.onion_url.clone())]
            })
            .unwrap_or_default()
    }

    // ===== Issuing (the main admin's primary device) =====

    /// ADR-078: a one-time code into group `g`, or why not. The string is
    /// what the applicant pastes; it carries no group id and no member list.
    pub fn issue_group_code(&mut self, g: usize) -> Result<String, String> {
        self.sweep_group_codes();
        let me = self.identity_key();
        let Some(group) = self.data.groups.get(g) else {
            return Err("no such group".into());
        };
        if group.left {
            return Err("you left this group".into());
        }
        if group.main_admin() != Some(me) {
            return Err("only the group's main admin issues codes".into());
        }
        if !self.is_primary() {
            return Err("only your primary device issues codes".into());
        }
        if group.moving.is_some() || group.waiting_for_move {
            return Err("the group is moving to a new queue; try again in a moment".into());
        }
        let id = group.id;
        if self.data.group_join_codes.iter().any(|c| c.group == id)
            || self.data.join_admissions.iter().any(|a| a.group == id)
        {
            return Err("this group has a live code already".into());
        }
        if self.data.group_join_codes.len() >= MAX_LIVE_CODES {
            return Err("too many live codes; revoke one first".into());
        }
        if self.reader_room(g) == 0 {
            return Err(FULL.into());
        }
        let t = now();
        self.data
            .group_code_issues
            .retain(|at| t.saturating_sub(*at) < CODE_TTL);
        if self.data.group_code_issues.len() >= MAX_ISSUES_PER_DAY {
            return Err("too many codes issued today; try again tomorrow".into());
        }
        if self.data.invite_queue.is_none() {
            return Err("no invite queue yet; try again in a moment".into());
        }
        self.data.group_code_issues.push(t);
        let code = new_code();
        let queue = self
            .data
            .invite_queue
            .as_ref()
            .map(|q| q.send_id)
            .unwrap_or([0; 16]);
        self.data.group_join_codes.push(data::GroupJoinCode {
            group: id,
            code,
            queue,
            issued_at: t,
            expires_at: t + CODE_TTL,
        });
        self.persist();
        self.encode_group_code(id, code)
            .ok_or_else(|| "no invite queue yet; try again in a moment".into())
    }

    /// The encoded code string: relay, identity, invite queue and the secret.
    fn encode_group_code(&self, group: GroupId, code: proto::InviteCode) -> Option<String> {
        let invite = self.data.invite_queue.clone()?;
        if !self
            .data
            .group_join_codes
            .iter()
            .any(|c| c.group == group && c.code == code)
        {
            return None;
        }
        Some(
            GroupCode {
                version: proto::GROUP_CODE_VERSION,
                relay_url: self.data.relay_url.clone(),
                onion_url: self.data.onion_url.clone(),
                identity: self.core().identity(),
                queue: invite.send_id,
                code,
            }
            .encode(),
        )
    }

    /// The live code of group `g`, encoded, and when it lapses; for display.
    pub fn group_join_code(&self, g: usize) -> Option<(String, u64)> {
        let id = self.data.groups.get(g)?.id;
        let state = self.data.group_join_codes.iter().find(|c| c.group == id)?;
        let encoded = self.encode_group_code(id, state.code)?;
        Some((encoded, state.expires_at))
    }

    /// Revokes group `g`'s live code. `false` if there was none.
    pub fn revoke_group_code(&mut self, g: usize) -> bool {
        let Some(id) = self.data.groups.get(g).map(|g| g.id) else {
            return false;
        };
        let before = self.data.group_join_codes.len();
        self.zeroize_codes(|c| c.group != id);
        let gone = self.data.group_join_codes.len() != before;
        if gone {
            self.persist();
        }
        gone
    }

    /// ADR-078: codes are zeroized where they are dropped, not only erased.
    fn zeroize_codes(&mut self, keep: impl Fn(&data::GroupJoinCode) -> bool) {
        use zeroize::Zeroize;
        let mut out = Vec::new();
        for mut c in self.data.group_join_codes.drain(..) {
            if keep(&c) {
                out.push(c);
            } else {
                c.code.zeroize();
            }
        }
        self.data.group_join_codes = out;
    }

    /// Drops codes whose time ran out, whose group moved or is gone, whose
    /// issuer stopped being the group's main admin or primary device, or
    /// whose issue time is in the future (a clock rollback: a code must not
    /// live past its day). Admissions lapse on the same grounds.
    pub(super) fn sweep_group_codes(&mut self) {
        let t = now();
        let me = self.identity_key();
        let primary = self.is_primary();
        let before = self.data.group_join_codes.len();
        use zeroize::Zeroize;
        let invite_send = self
            .data
            .invite_queue
            .as_ref()
            .map(|q| q.send_id)
            .unwrap_or([0; 16]);
        let mut out = Vec::new();
        for mut c in std::mem::take(&mut self.data.group_join_codes) {
            let alive = t < c.expires_at
                && t >= c.issued_at
                && primary
                && c.queue == invite_send
                && self.data.groups.iter().any(|g| {
                    g.id == c.group
                        && !g.left
                        && g.moving.is_none()
                        && !g.waiting_for_move
                        && g.main_admin() == Some(me)
                });
            if alive {
                out.push(c);
            } else {
                c.code.zeroize();
            }
        }
        self.data.group_join_codes = out;
        let mut changed = before != self.data.group_join_codes.len();
        let mut lapsed = Vec::new();
        let mut keep = Vec::new();
        for a in self.data.join_admissions.drain(..) {
            let live = t < a.deadline
                && primary
                && self.data.groups.iter().any(|g| {
                    g.id == a.group
                        && !g.left
                        && g.moving.is_none()
                        && !g.waiting_for_move
                        && g.main_admin() == Some(me)
                });
            if live { keep.push(a) } else { lapsed.push(a) }
        }
        self.data.join_admissions = keep;
        for a in lapsed {
            changed = true;
            if let Some(g) = self.data.groups.iter().position(|x| x.id == a.group) {
                self.data.groups[g].asking.retain(|k| *k != a.applicant);
                self.data.groups[g]
                    .member_levels
                    .retain(|(k, _)| *k != a.applicant);
                self.data.groups[g]
                    .readers
                    .retain(|(k, _)| *k != a.applicant);
                if let Some(grant) = &a.grant {
                    self.remove_reader(g, grant.recv_id);
                }
            }
            self.evict_joiner(&a.applicant);
        }
        if changed {
            self.persist();
        }
    }

    // ===== The join request (issuer side) =====

    /// A join request body, straight off the invite queue. Silent drops are
    /// the rule: an open endpoint must not leak what codes exist (ADR-078).
    pub(super) fn join_request(
        &mut self,
        slot: usize,
        sender: Ed25519Key,
        identity: proto::Identity,
        code: proto::InviteCode,
        level: u16,
        reply_send_id: QueueId,
    ) {
        if slot != 0 || level < proto::GROUP_JOIN_LEVEL {
            self.evict_joiner(&sender);
            return;
        }
        self.sweep_group_codes();
        let found = self.data.group_join_codes.iter().find(|c| {
            let a: &[u8] = &c.code;
            let b: &[u8] = &code;
            a.ct_eq(b).into()
        });
        let Some(state) = found.map(|c| c.group) else {
            self.evict_joiner(&sender);
            return;
        };
        let Some(g) = self.data.groups.iter().position(|x| x.id == state) else {
            self.evict_joiner(&sender);
            return;
        };
        // The code spends on use, valid or not (ADR-078).
        self.zeroize_codes(|c| c.group != state);
        // Everything checkable is checked before the key is even kept:
        // an invalid ask leaves no trace of the applicant here.
        let me = self.identity_key();
        let known = self.index(&sender).is_some() || self.member_of_group(&sender);
        let group = &self.data.groups[g];
        let valid = !group.left
            && group.main_admin() == Some(me)
            && group.moving.is_none()
            && !group.waiting_for_move
            && !group.members().iter().any(|m| m.ed25519 == sender)
            && !group.asking.contains(&sender)
            && !self
                .data
                .join_admissions
                .iter()
                .any(|a| a.applicant == sender)
            && !self.data.rejected.contains(&sender)
            && !self.data.group_blocked.contains(&sender);
        if !valid {
            if !known {
                self.evict_joiner(&sender);
            }
            self.persist();
            return;
        }
        // Valid: the key stays as a known non-contact, for the answer and
        // the group keys; the session their request opened does the rest.
        if self.core().add_contact(&identity).is_err() {
            self.persist();
            return;
        }
        if self.reader_room(g) == 0 {
            self.send_join_answer(sender, reply_send_id, true, None);
            if !known {
                self.evict_joiner(&sender);
            }
            self.persist();
            return;
        }
        let t = now();
        self.data.join_admissions.push(data::JoinAdmission {
            group: state,
            applicant: sender,
            reply_send_id,
            deadline: t + JOIN_TTL,
            grant: None,
            answer: None,
        });
        self.data.groups[g].asking.push(sender);
        let levels = &mut self.data.groups[g].member_levels;
        levels.retain(|(k, _)| *k != sender);
        levels.push((sender, level));
        // ADR-078 2.3: persisted first; a failed save stops the work.
        if !self.persist() {
            return;
        }
        if let Some((group_id, token)) = self.data.groups[g].admin {
            self.group_send(g, ClientFrame::AddReader { group_id, token });
        }
    }

    /// The relay gave a reader for an admission's applicant: keep it and go
    /// on. The roster and the answer follow in `advance_admissions`, now or
    /// once the group settles.
    pub(super) fn admit_with_grant(&mut self, who: Ed25519Key, grant: proto::ReaderGrant) {
        let Some(a) = self
            .data
            .join_admissions
            .iter_mut()
            .find(|a| a.applicant == who && a.grant.is_none())
        else {
            return;
        };
        a.grant = Some(grant);
        self.persist();
        self.advance_admissions();
    }

    /// Moves every admission as far as the group's state allows: roster
    /// first, then the encrypted answer, then the relay's acceptance. Safe
    /// to call at any time; each step is taken once.
    pub(super) fn advance_admissions(&mut self) {
        // One clock for every unaccepted answer, read once: each of them is
        // resent in the same pass, none waits behind another.
        let due = self
            .admissions_resent
            .is_none_or(|at| at.elapsed() > Duration::from_secs(30));
        for a in 0..self.data.join_admissions.len() {
            let Some(ad) = self.data.join_admissions.get(a).cloned() else {
                continue;
            };
            let Some(grant) = ad.grant.clone() else {
                continue;
            };
            // Sent but unaccepted: the frame may have died with a link or a
            // crash after persisting. Send it again, at most every 30 s; a
            // duplicate of it reads once, the seq deduplicates the rest.
            if let Some((client_id, envelope)) = ad.answer.clone() {
                if due {
                    let me = self.me();
                    let home = self.home();
                    if self.live(&me, &home).is_some_and(|l| l.connected) {
                        self.admissions_resent = Some(Instant::now());
                        self.send_home(
                            &me,
                            ClientFrame::Send {
                                client_id,
                                send_id: ad.reply_send_id,
                                envelope,
                            },
                        );
                    }
                }
                continue;
            }
            let Some(g) = self.data.groups.iter().position(|x| x.id == ad.group) else {
                continue;
            };
            // A roster on its way or a move in progress: the join waits in
            // line, as contact invites do (ADR-042, implementation notes).
            if self.data.groups[g].unconfirmed.is_some() || self.group_moving(g) {
                continue;
            }
            let me = self.identity_key();
            if self.data.groups[g].main_admin() != Some(me) {
                continue;
            }
            if !self.data.groups[g]
                .members()
                .iter()
                .any(|m| m.ed25519 == ad.applicant)
            {
                self.add_to_roster(g, ad.applicant, grant.send_id);
            }
            let Some(group) = self.data.groups.get(g) else {
                continue;
            };
            let Some(roster) = group.roster.clone() else {
                continue;
            };
            let invite = GroupJoinInvite {
                admins: group.admins.clone(),
                moderators: group.moderator_list().cloned(),
                roster,
                relay_url: group.relay_url.clone(),
                onion_url: group.onion_url.clone(),
                send_id: group.send_id,
                reader: grant,
            };
            let body = Body::GroupJoinResult {
                full: false,
                invite: Some(Box::new(invite)),
            };
            let envelope = {
                let mut core = self.core();
                core.encrypt(&ad.applicant, body)
            };
            let Ok(envelope) = envelope else {
                continue;
            };
            let client_id = getrandom::u64().unwrap_or(0) >> 2;
            if let Some(a) = self.data.join_admissions.get_mut(a) {
                a.answer = Some((client_id, envelope.clone()));
            }
            if !self.persist() {
                continue;
            }
            let me = self.me();
            self.send_home(
                &me,
                ClientFrame::Send {
                    client_id,
                    send_id: ad.reply_send_id,
                    envelope,
                },
            );
        }
    }

    /// The only early answer: `full` spends the code without a roster. It
    /// travels over the session the request opened, like any answer.
    fn send_join_answer(
        &mut self,
        applicant: Ed25519Key,
        reply_send_id: QueueId,
        full: bool,
        invite: Option<Box<GroupJoinInvite>>,
    ) {
        let envelope = {
            let mut core = self.core();
            core.encrypt(&applicant, Body::GroupJoinResult { full, invite })
        };
        let Ok(envelope) = envelope else {
            return;
        };
        if !self.persist() {
            return;
        }
        let me = self.me();
        self.send_home(
            &me,
            ClientFrame::Send {
                client_id: getrandom::u64().unwrap_or(0) >> 2,
                send_id: reply_send_id,
                envelope,
            },
        );
    }

    /// The relay answered an answer's send. Accepted: the admission is over.
    /// Refused: the roster already names them, so they are a member whose
    /// invite never arrived — the issuer is told (ADR-078).
    pub(super) fn admission_answered(&mut self, client_id: u64, failed: Option<String>) -> bool {
        let Some(a) = self
            .data
            .join_admissions
            .iter()
            .position(|a| a.answer.as_ref().is_some_and(|(id, _)| *id == client_id))
        else {
            return false;
        };
        let ad = self.data.join_admissions.remove(a);
        if let Some(why) = failed {
            let name = self
                .core()
                .nickname(&ad.applicant)
                .map(str::to_owned)
                .unwrap_or_else(|| "someone".into());
            self.note(format!(
                "{name} joined but their invite could not be sent: {why}"
            ));
        }
        self.persist();
        true
    }

    /// Forgets a joiner whose ask ended nowhere: never a contact row, and no
    /// leftover key material for invalid asks (ADR-078). A key in real use —
    /// a contact, a member anywhere, a live admission — stays, of course.
    pub(super) fn evict_joiner(&mut self, who: &Ed25519Key) {
        if self.index(who).is_some()
            || self.member_of_group(who)
            || self
                .data
                .join_admissions
                .iter()
                .any(|a| a.applicant == *who)
        {
            return;
        }
        if self.core().curve_of(who).is_some() {
            self.core().remove_contact(who);
            self.persist();
        }
    }

    fn member_of_group(&self, who: &Ed25519Key) -> bool {
        self.data
            .groups
            .iter()
            .any(|g| !g.left && g.members().iter().any(|m| m.ed25519 == *who))
    }

    // ===== Joining (the applicant's primary device) =====

    /// ADR-078: asks to join with the pasted code. The nickname is the
    /// applicant's choice in the group; nothing about the group is learned
    /// until the answer comes. One join at a time; slice A: primary only.
    pub fn join_group_with_code(&mut self, text: &str, nickname: &str) -> Result<(), String> {
        if self.data.joining.is_some() {
            return Err("a join is already in progress".into());
        }
        if !self.is_primary() {
            return Err(
                "join from your primary device; the others follow in a later version".into(),
            );
        }
        let code = GroupCode::decode(text).map_err(|_| "not a group join code".to_string())?;
        if code.identity.ed25519 == self.identity_key() {
            return Err("your own code is for someone else".into());
        }
        let nickname = crate::clean(nickname);
        if nickname.is_empty() {
            return Err("a nickname is needed".into());
        }
        if self.data.rejected.contains(&code.identity.ed25519)
            || self.data.group_blocked.contains(&code.identity.ed25519)
            || self
                .index(&code.identity.ed25519)
                .is_some_and(|i| self.data.contacts[i].blocked)
        {
            return Err("you blocked this issuer".into());
        }
        if !self.peer_addr_ok(&code.relay_url, code.onion_url.as_deref()) {
            return Err("the code's relay cannot be reached from here".into());
        }
        // Key conflict: the key is already someone else here (ADR-078).
        if let Some(curve) = self.core().curve_of(&code.identity.ed25519)
            && curve != code.identity.curve25519
        {
            return Err("this key is already known as someone else".into());
        }
        self.core()
            .add_contact(&code.identity)
            .map_err(|_| "the code's key does not check out")?;
        let t = now();
        self.data.joining = Some(JoiningGroup {
            issuer: code.identity.ed25519,
            relay_url: code.relay_url,
            onion_url: code.onion_url,
            invite_send_id: code.queue,
            code: code.code,
            reply: None,
            asked: false,
            nickname,
            deadline: t + JOIN_TTL,
        });
        self.persist();
        if let Err(e) = self.sync_links() {
            self.note(format!("join: {e}"));
        }
        Ok(())
    }

    /// The join in flight, for the status line; `None` once it ends either way.
    pub fn joining_group(&self) -> Option<&JoiningGroup> {
        self.data.joining.as_ref()
    }

    /// Drops the join in flight and its reply queue.
    pub fn cancel_group_join(&mut self) {
        self.end_joining(None);
    }

    /// Ends the join: the reply queue dies at the relay, and the issuer's
    /// bootstrap session is forgotten unless they are known otherwise.
    pub(super) fn end_joining(&mut self, notice: Option<String>) {
        use zeroize::Zeroize;
        let Some(mut j) = self.data.joining.take() else {
            return;
        };
        j.code.zeroize();
        if let Some(q) = &j.reply {
            let who = join_who(&j.invite_send_id);
            let q = q.clone();
            self.delete_queue(&who, &q);
        }
        self.evict_joiner(&j.issuer);
        if let Some(text) = notice {
            self.happened.push(Happened::Notice(text));
        }
        self.persist();
        let _ = self.sync_links();
    }

    /// The join link came up: the reply queue first, then the request.
    pub(super) fn join_connected(&mut self, link: &Link) {
        let Some(j) = self.data.joining.clone() else {
            return;
        };
        match &j.reply {
            Some(q) => {
                if let Some(l) = self.links.get_mut(link)
                    && !l.subscribing.contains(&q.recv_id)
                {
                    l.subscribing.push(q.recv_id);
                    let _ = l.relay.send(ClientFrame::Subscribe {
                        recv_id: q.recv_id,
                        token: q.token,
                    });
                }
                if !j.asked {
                    self.claim_join_key();
                }
            }
            None => {
                let who = join_who(&j.invite_send_id);
                if let Some(l) = self.links.get_mut(link)
                    && l.connected
                    && !l.creating.contains(&who)
                {
                    l.creating.push(who);
                    let ask = crate::engine::ask_queue(l.create_wait, l.tor, l.version);
                    let _ = l.relay.send(ask);
                }
            }
        }
    }

    /// Asks the issuer's invite queue for a prekey to open the session with.
    fn claim_join_key(&mut self) {
        let Some(j) = self.data.joining.clone() else {
            return;
        };
        let link = Link {
            who: join_who(&j.invite_send_id),
            relay: j.relay_url.clone(),
        };
        if let Some(l) = self.links.get(&link) {
            let _ = l.relay.send(ClientFrame::ClaimKey {
                send_id: j.invite_send_id,
            });
        }
    }

    /// Frames of the join link: the queue, the key, the answer, nothing else.
    pub(super) fn on_join_frame(&mut self, link: &Link, frame: ServerFrame) {
        let Some(j) = self.data.joining.clone() else {
            return;
        };
        match frame {
            ServerFrame::QueueCreated {
                recv_id,
                send_id,
                token,
            } => {
                if j.reply.is_some() {
                    return;
                }
                let who = join_who(&j.invite_send_id);
                if let Some(l) = self.links.get_mut(link) {
                    l.creating.retain(|w| *w != who);
                }
                let q = Queue {
                    relay_url: j.relay_url.clone(),
                    onion_url: j.onion_url.clone(),
                    recv_id,
                    send_id,
                    token,
                };
                if let Some(j) = self.data.joining.as_mut() {
                    j.reply = Some(q);
                }
                self.persist();
                self.join_connected(link);
            }
            ServerFrame::ClaimedKey { send_id, key } => {
                if send_id != j.invite_send_id || j.asked {
                    return;
                }
                let Some(reply) = j.reply.as_ref().map(|q| q.send_id) else {
                    return;
                };
                let body = Body::GroupJoinRequest {
                    identity: self.core().identity(),
                    code: j.code,
                    nickname: j.nickname.clone(),
                    level: proto::UNDERSTANDS,
                    reply_send_id: reply,
                };
                let envelope = {
                    let mut core = self.core();
                    if !core.has_session(&j.issuer) && core.start_session(&j.issuer, &key).is_err()
                    {
                        return;
                    }
                    core.encrypt(&j.issuer, body)
                };
                let Ok(envelope) = envelope else {
                    return;
                };
                if let Some(j) = self.data.joining.as_mut() {
                    j.asked = true;
                }
                if !self.persist() {
                    return;
                }
                if let Some(l) = self.links.get(link) {
                    let _ = l.relay.send(ClientFrame::Send {
                        client_id: getrandom::u64().unwrap_or(0) >> 2,
                        send_id: j.invite_send_id,
                        envelope,
                    });
                }
            }
            ServerFrame::Deliver {
                recv_id,
                relay_id,
                envelope,
            } => {
                if j.reply.as_ref().is_none_or(|q| q.recv_id != recv_id) {
                    return;
                }
                self.join_read(&envelope);
                if let Some(l) = self.links.get(link) {
                    let _ = l.relay.send(ClientFrame::Ack { recv_id, relay_id });
                }
            }
            _ => {}
        }
    }

    /// The answer to our join: full, or the roster that already names us.
    fn join_read(&mut self, envelope: &proto::Envelope) {
        let Some(j) = self.data.joining.clone() else {
            return;
        };
        let got = {
            let mut core = self.core();
            core.decrypt(Some(&j.issuer), envelope)
        };
        let Ok(got) = got else {
            return;
        };
        let Body::GroupJoinResult { full, invite } = got.body else {
            return;
        };
        if full {
            self.end_joining(Some("the group is full; ask the admin to make room".into()));
            return;
        }
        let Some(invite) = invite else {
            return;
        };
        if self.finish_join(&j, *invite) {
            use zeroize::Zeroize;
            if let Some(j) = &mut self.data.joining {
                j.code.zeroize();
            }
            self.data.joining = None;
            if let Some(q) = &j.reply {
                let who = join_who(&j.invite_send_id);
                let q = q.clone();
                self.delete_queue(&who, &q);
            }
            self.persist();
            let _ = self.sync_links();
        }
    }

    /// Validates the answer the way a contact invite is validated, plus what
    /// only a join answer can prove: the roster names us with this reader
    /// and the issuer is the main admin (ADR-078). The group may live on
    /// another relay than the invite queue: the issuer took it over.
    fn finish_join(&mut self, j: &JoiningGroup, invite: GroupJoinInvite) -> bool {
        let me = self.identity_key();
        let ours = invite.roster.members.iter().find(|m| m.ed25519 == me);
        let main_ok = match invite.admins.last() {
            None => invite.roster.admin == j.issuer,
            Some(l) => l.admins.first() == Some(&j.issuer),
        };
        let reader_ok = ours.is_some_and(|m| m.reader == invite.reader.send_id);
        if !main_ok || !reader_ok {
            self.end_joining(Some("the group's answer did not check out".into()));
            return false;
        }
        self.data.group_invites.push(data::GroupInvite {
            from: j.issuer,
            admins: invite.admins.clone(),
            roster: invite.roster.clone(),
            relay_url: invite.relay_url.clone(),
            onion_url: invite.onion_url.clone(),
            send_id: invite.send_id,
            reader: invite.reader.clone(),
        });
        let n = self.data.group_invites.len() - 1;
        match self.take_group_invite(n, false) {
            Ok(g) => {
                self.data.groups[g].joined_by_code = true;
                if let Some(list) = invite.moderators {
                    self.hear_moderators(g, j.issuer, list);
                }
                // Slice A: the line is exact, and only we ever write it.
                self.group_system(g, ONLY_THIS_DEVICE.into());
                self.persist();
                true
            }
            Err(e) => {
                self.end_joining(Some(format!("could not join: {e}")));
                false
            }
        }
    }

    /// A join that outlives its day lapses (ADR-078).
    pub(super) fn sweep_joining(&mut self) {
        let overdue = self
            .data
            .joining
            .as_ref()
            .is_some_and(|j| now() >= j.deadline);
        if overdue {
            self.end_joining(Some("No confirmation; check with the admin".into()));
        }
    }
}

impl Engine {
    /// ADR-078: blocks `who` in every group of ours, or lifts it. Their new
    /// posts never land (the first-read rule, as a moderation mute), and
    /// nothing of theirs can open a private request. Keys and membership
    /// keep working: a block is a filter, never a removal.
    pub fn block_in_group(&mut self, who: Ed25519Key, on: bool) {
        let known = self.data.group_blocked.contains(&who);
        if on == known {
            return;
        }
        if on {
            self.data.group_blocked.push(who);
        } else {
            self.data.group_blocked.retain(|k| *k != who);
        }
        self.persist();
    }

    /// True while `who` is blocked in groups here; for the member actions.
    pub fn blocked_in_group(&self, who: &Ed25519Key) -> bool {
        self.data.group_blocked.contains(who)
    }

    /// ADR-078: sends `text` (shown to the user first, with where it goes)
    /// to the relay of group `g` and blocks the author here, sent or not.
    /// The report carries only our reader's credentials: the relay learns
    /// the text, never who wrote it or whom it is about.
    pub fn report_in_group(&mut self, g: usize, who: Ed25519Key, text: String) {
        let Some(group) = self.data.groups.get(g) else {
            return;
        };
        let reader = group.reader.clone();
        if let Some(reader) = reader {
            let frame = ClientFrame::Report {
                recv_id: reader.recv_id,
                token: reader.token,
                text,
            };
            self.group_send(g, frame);
        }
        self.block_in_group(who, true);
    }

    /// ADR-078: we are out of group `g`, by our own choice or not: every
    /// member who is no contact of ours leaves no pairwise key material
    /// here either, once nothing of ours still waits for them (the sweep).
    pub(super) fn evict_group_keys(&mut self, g: usize) {
        let until = now() + crate::engine::group::EVICT_WINDOW;
        let me = self.identity_key();
        let keys: Vec<_> = self.data.groups[g]
            .members()
            .iter()
            .map(|m| m.ed25519)
            .collect();
        for who in keys {
            if who == me {
                continue;
            }
            if !self.data.evict_pending.iter().any(|(k, _)| *k == who) {
                self.data.evict_pending.push((who, until));
            }
        }
    }

    /// ADR-078: forgets what is left of members gone from every group, once
    /// no goodbye of theirs still waits for a key or a reader anywhere.
    pub(super) fn sweep_evictions(&mut self) {
        if self.data.evict_pending.is_empty() {
            return;
        }
        let t = now();
        let pending = std::mem::take(&mut self.data.evict_pending);
        let len_before = pending.len();
        let mut still = Vec::new();
        let mut changed = false;
        for (who, until) in pending {
            // A contact keeps key material by design; nothing is owed here.
            if self.index(&who).is_some() {
                changed = true;
                continue;
            }
            // Still a member of a group of ours: the removal is in flight
            // (or they are back); the purge waits for the roster.
            if self.member_of_group(&who) && t < until {
                still.push((who, until));
                continue;
            }
            // Past the window a goodbye could still arrive in, what waits is
            // undeliverable: dropped here, so the purge can happen (ADR-078).
            if t >= until {
                changed = true;
                for g in &mut self.data.groups {
                    g.asking.retain(|k| *k != who);
                    g.reader_outbox.retain(|(k, ..)| *k != who);
                }
            }
            let busy = self.data.groups.iter().any(|g| {
                g.asking.contains(&who) || g.reader_outbox.iter().any(|(k, ..)| *k == who)
            });
            if busy {
                still.push((who, until));
            } else {
                self.evict_joiner(&who);
                changed = true;
            }
        }
        changed = changed || still.len() != len_before;
        self.data.evict_pending = still;
        if changed {
            self.persist();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Setup;
    use crate::data::Group;
    use termchat_proto::Roster;

    fn engine(name: &str) -> Box<Engine> {
        let dir =
            std::env::temp_dir().join(format!("termchat-joinunit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let setup = Setup {
            relay_url: "wss://relay.example/",
            onion_url: None,
            tor: false,
            nickname: "me",
            password: "correct horse battery staple violin",
        };
        Engine::setup(&dir, &setup).unwrap()
    }

    fn queue() -> Queue {
        Queue {
            relay_url: "wss://relay.example/".into(),
            onion_url: None,
            recv_id: [1; 16],
            send_id: [2; 16],
            token: [3; 32],
        }
    }

    /// A group the engine's own key mains, with the roster signers faked:
    /// the sweep reads the roles, never the signatures.
    fn our_group(e: &Engine, id: u8) -> Group {
        let mut g = Group::default();
        g.id = [id; 16];
        g.roster = Some(Roster {
            group: g.id,
            no: 1,
            admin: e.identity_key(),
            name: "g".into(),
            members: Vec::new(),
            expires_in: None,
            signature: [0; 64],
        });
        g
    }

    /// ADR-078: one live code per group, five per device, ten issues a day.
    #[tokio::test]
    async fn issue_limits_hold() {
        let mut e = engine("limits");
        for id in 0..=(MAX_LIVE_CODES as u8) {
            e.data.groups.push(our_group(&e, id));
        }
        e.data.invite_queue = Some(queue());
        // No second code for the same group, whatever else is true.
        assert!(e.issue_group_code(0).is_ok());
        let again = e.issue_group_code(0).unwrap_err();
        assert!(again.contains("live code already"), "{again}");
        // One per group up to five a device; the sixth finds no room.
        for i in 1..MAX_LIVE_CODES {
            assert!(e.issue_group_code(i).is_ok(), "{i}");
        }
        let over = e.issue_group_code(MAX_LIVE_CODES).unwrap_err();
        assert!(over.contains("too many live codes"), "{over}");
        // Ten issues a rolling day, spent or not: six issued, four revoked
        // and reissued, the eleventh is refused.
        for i in 0..MAX_LIVE_CODES {
            assert!(e.revoke_group_code(i));
        }
        for _ in 0..MAX_ISSUES_PER_DAY - MAX_LIVE_CODES - 1 {
            assert!(e.issue_group_code(0).is_ok());
            assert!(e.revoke_group_code(0));
        }
        assert!(e.issue_group_code(0).is_ok());
        assert!(e.revoke_group_code(0));
        let over = e.issue_group_code(0).unwrap_err();
        assert!(over.contains("too many codes issued"), "{over}");
    }

    /// ADR-078: a code dies with its day, with a clock rollback, with the
    /// queue replaced, when the group moves or we stop being its main admin.
    #[tokio::test]
    async fn sweep_kills_dead_codes() {
        let mut e = engine("sweep");
        e.data.groups.push(our_group(&e, 1));
        e.data.invite_queue = Some(queue());
        let live = |e: &Engine| !e.data.group_join_codes.is_empty();
        let again = |e: &mut Engine| {
            if !live(e) {
                assert!(e.issue_group_code(0).is_ok());
            }
        };
        again(&mut e);
        // Forward past the day.
        e.data.group_join_codes[0].expires_at = now() - 1;
        e.sweep_group_codes();
        assert!(!live(&e));
        // A rollback: issued in the future, dead at once.
        again(&mut e);
        e.data.group_join_codes[0].issued_at = now() + 60;
        e.sweep_group_codes();
        assert!(!live(&e));
        // The invite queue it names was replaced.
        again(&mut e);
        e.data.invite_queue.as_mut().unwrap().send_id = [9; 16];
        e.sweep_group_codes();
        assert!(!live(&e));
        // The group is moving.
        again(&mut e);
        e.data.groups[0].waiting_for_move = true;
        e.sweep_group_codes();
        assert!(!live(&e));
        e.data.groups[0].waiting_for_move = false;
        // We are no longer the main admin.
        again(&mut e);
        e.data.groups[0].roster.as_mut().unwrap().admin = [3; 32];
        e.sweep_group_codes();
        assert!(!live(&e));
    }

    /// ADR-078: not ours to issue — no group, a group we left, a group we
    /// only help with — and the applicant's side refuses its own code.
    #[tokio::test]
    async fn issue_refuses_non_mains_and_joining_refuses_our_own() {
        let mut e = engine("roles");
        e.data.groups.push(our_group(&e, 1));
        e.data.invite_queue = Some(queue());
        assert!(e.issue_group_code(7).is_err());
        e.data.groups[0].left = true;
        assert!(e.issue_group_code(0).is_err());
        e.data.groups[0].left = false;
        e.data.groups[0].roster.as_mut().unwrap().admin = [3; 32];
        assert!(e.issue_group_code(0).is_err());
        // Our own code is for someone else.
        e.data.groups[0].roster.as_mut().unwrap().admin = e.identity_key();
        assert!(e.issue_group_code(0).is_ok());
        let (code, _) = e.group_join_code(0).unwrap();
        let err = e.join_group_with_code(&code, "me").unwrap_err();
        assert!(err.contains("someone else"), "{err}");
    }
}
