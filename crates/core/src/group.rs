//! Group sessions (ADR-027): Megolm from vodozemac, as Matrix uses it. Each
//! member sends with an outbound session of their own; its key reaches the
//! others over Olm, one to one, and becomes their inbound session for that
//! member. No new cryptography: the caller moves the keys, this module keeps
//! the sessions and checks who wrote what.

use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use vodozemac::megolm::{
    ExportedSessionKey, GroupSession, GroupSessionPickle, InboundGroupSession,
    InboundGroupSessionPickle, MegolmMessage, SessionConfig, SessionKey,
};
use zeroize::Zeroizing;

use crate::Error;
use crate::proto::{Body, Ed25519Key, GroupCiphertext, GroupId, GroupInner};

/// Sessions kept per member: the newest few, so messages sent just before a
/// rotation still read.
const SESSIONS_PER_MEMBER: usize = 4;
/// ADR-027: a new outbound session after this many messages or this long.
const ROTATE_AFTER_MESSAGES: u32 = 100;
const ROTATE_AFTER_SECS: u64 = 7 * 86_400;
/// Message indexes remembered per inbound session, to refuse replays.
const SEEN_PER_SESSION: usize = 1000;

/// One group's sessions. No `Debug`: holds secret keys.
pub(crate) struct Group {
    outbound: GroupSession,
    /// When `outbound` was made (unix seconds, from the caller).
    made_at: u64,
    sent: u32,
    inbound: Vec<Inbound>,
    /// ADR-030 amendment 1: messages that came, authentic, but this version
    /// could not read.
    unreadable: u64,
}

struct Inbound {
    member: Ed25519Key,
    session: InboundGroupSession,
    seen: BTreeSet<u32>,
}

impl Group {
    fn new(now: u64) -> Self {
        Self {
            outbound: GroupSession::new(SessionConfig::version_1()),
            made_at: now,
            sent: 0,
            inbound: Vec::new(),
            unreadable: 0,
        }
    }

    /// Our current session key, to share with members over Olm. Only what is
    /// sent from now on reads with it: no history (ADR-027).
    fn key(&self) -> Zeroizing<Vec<u8>> {
        Zeroizing::new(self.outbound.session_key().to_bytes())
    }

    /// Our session's key from message `index` on: a member gets it from the
    /// message they joined at, so nothing before is theirs (ADR-027).
    fn key_at(&mut self, me: &Ed25519Key, index: u32) -> Option<Zeroizing<Vec<u8>>> {
        let id = self.outbound.session_id();
        let own = self
            .inbound
            .iter_mut()
            .find(|s| &s.member == me && s.session.session_id() == id)?;
        Some(Zeroizing::new(own.session.export_at(index)?.to_bytes()))
    }

    fn has(&self, member: &Ed25519Key, id: &str) -> bool {
        self.inbound
            .iter()
            .any(|s| &s.member == member && s.session.session_id() == id)
    }

    fn add(&mut self, member: Ed25519Key, key: &[u8]) -> Result<(), Error> {
        let session = inbound(key)?;
        // Review 2026-11d, finding 4: kept per member and id, so a key one
        // member passes on as theirs never hides the owner's.
        if self.has(&member, &session.session_id()) {
            return Ok(());
        }
        self.inbound.push(Inbound {
            member,
            session,
            seen: BTreeSet::new(),
        });
        let theirs = self.inbound.iter().filter(|s| s.member == member).count();
        if theirs > SESSIONS_PER_MEMBER
            && let Some(oldest) = self.inbound.iter().position(|s| s.member == member)
        {
            self.inbound.remove(oldest);
        }
        Ok(())
    }
}

/// A member's session from the key they handed us: a fresh one or an export.
fn inbound(key: &[u8]) -> Result<InboundGroupSession, Error> {
    Ok(match SessionKey::from_bytes(key) {
        Ok(key) => InboundGroupSession::new(&key, SessionConfig::version_1()),
        Err(_) => {
            let key = ExportedSessionKey::from_bytes(key)
                .map_err(|_| Error::Proto(crate::proto::Error::Malformed))?;
            InboundGroupSession::import(&key, SessionConfig::version_1())
        }
    })
}

/// Every group of this identity, by its id.
#[derive(Default)]
pub(crate) struct Groups(HashMap<GroupId, Group>);

impl Groups {
    /// A new outbound session for `group` (a new group, or a rotation), our
    /// own key added to read our messages when they come back. Returns the
    /// key to share.
    pub(crate) fn start(
        &mut self,
        group: GroupId,
        me: Ed25519Key,
        now: u64,
    ) -> Result<Zeroizing<Vec<u8>>, Error> {
        let inbound = self.0.remove(&group).map(|g| g.inbound).unwrap_or_default();
        let mut g = Group::new(now);
        g.inbound = inbound;
        let key = g.key();
        g.add(me, &key)?;
        self.0.insert(group, g);
        Ok(key)
    }

    pub(crate) fn key(&self, group: &GroupId) -> Option<Zeroizing<Vec<u8>>> {
        self.0.get(group).map(Group::key)
    }

    /// The index of the next message we send in `group`.
    pub(crate) fn index(&self, group: &GroupId) -> Option<u32> {
        self.0.get(group).map(|g| g.sent)
    }

    pub(crate) fn key_at(
        &mut self,
        group: &GroupId,
        me: &Ed25519Key,
        index: u32,
    ) -> Option<Zeroizing<Vec<u8>>> {
        self.0.get_mut(group)?.key_at(me, index)
    }

    /// Whether our session is due for rotation (ADR-027).
    pub(crate) fn due(&self, group: &GroupId, now: u64) -> bool {
        self.0.get(group).is_some_and(|g| {
            g.sent >= ROTATE_AFTER_MESSAGES || now.saturating_sub(g.made_at) >= ROTATE_AFTER_SECS
        })
    }

    pub(crate) fn add_member_key(
        &mut self,
        group: &GroupId,
        member: Ed25519Key,
        key: &[u8],
    ) -> Result<(), Error> {
        self.0
            .get_mut(group)
            .ok_or(Error::NoSession)?
            .add(member, key)
    }

    /// We already hold this session of `member` (ADR-073: a key handed
    /// again answers our restart, it does not report theirs).
    pub(crate) fn has_member_key(&self, group: &GroupId, member: &Ed25519Key, key: &[u8]) -> bool {
        let Ok(session) = inbound(key) else {
            return false;
        };
        self.0
            .get(group)
            .is_some_and(|g| g.has(member, &session.session_id()))
    }

    /// Forgets a member's sessions: nothing they send reads any more.
    pub(crate) fn forget_member(&mut self, group: &GroupId, member: &Ed25519Key) {
        if let Some(g) = self.0.get_mut(group) {
            g.inbound.retain(|s| &s.member != member);
        }
    }

    pub(crate) fn forget(&mut self, group: &GroupId) {
        self.0.remove(group);
    }

    pub(crate) fn encrypt(
        &mut self,
        group: GroupId,
        me: Ed25519Key,
        body: Body,
    ) -> Result<Vec<u8>, Error> {
        let g = self.0.get_mut(&group).ok_or(Error::NoSession)?;
        let plain = GroupInner {
            sender: me,
            group,
            body,
        }
        .to_padded()?;
        let message = g.outbound.encrypt(&plain);
        g.sent = g.sent.saturating_add(1);
        Ok(GroupCiphertext {
            session_id: g.outbound.session_id(),
            message: message.to_bytes(),
        }
        .encode())
    }

    /// The sender and what they wrote. The sender is the member whose session
    /// it is; a message naming anyone else, another group, or one read
    /// before, is refused.
    pub(crate) fn decrypt(
        &mut self,
        group: &GroupId,
        bytes: &[u8],
    ) -> Result<(Ed25519Key, Body), Error> {
        let wire = GroupCiphertext::decode(bytes)?;
        let g = self.0.get_mut(group).ok_or(Error::NoSession)?;
        let message = MegolmMessage::from_bytes(&wire.message).map_err(|_| Error::DecryptFailed)?;
        // The session of this id whose member is the sender the plaintext
        // names (review 2026-11d, finding 4); another member's copy of the
        // same key does not count.
        let mut why = Error::UnknownSender;
        let mut found = None;
        for (n, s) in g.inbound.iter_mut().enumerate() {
            if s.session.session_id() != wire.session_id {
                continue;
            }
            let Ok(plain) = s.session.decrypt(&message) else {
                why = Error::DecryptFailed;
                continue;
            };
            let plain = Zeroizing::new(plain.plaintext);
            // ADR-030 amendment 1: authentic but unreadable marks its index
            // read, counts apart, and goes on as a body of unknown kind.
            let (inner, unreadable) = match GroupInner::from_padded(&plain) {
                Ok(inner) => (inner, false),
                Err(e) => match GroupInner::head(&plain) {
                    Some((sender, group)) => {
                        let body = Body::Unknown;
                        (
                            GroupInner {
                                sender,
                                group,
                                body,
                            },
                            true,
                        )
                    }
                    None => return Err(e.into()),
                },
            };
            if inner.sender != s.member || inner.group != *group {
                why = Error::SenderMismatch;
                continue;
            }
            found = Some((n, inner, unreadable));
            break;
        }
        let (n, inner, unreadable) = found.ok_or(why)?;
        let s = &mut g.inbound[n];
        let index = message.message_index();
        if (s.seen.len() >= SEEN_PER_SESSION
            && s.seen.first().is_some_and(|oldest| index < *oldest))
            || !s.seen.insert(index)
        {
            return Err(Error::Duplicate);
        }
        if s.seen.len() > SEEN_PER_SESSION {
            s.seen.pop_first();
        }
        if unreadable {
            g.unreadable += 1;
        }
        Ok((inner.sender, inner.body))
    }

    /// ADR-030 amendment 1: authentic group messages this version could not read.
    pub(crate) fn unreadable(&self, group: &GroupId) -> u64 {
        self.0.get(group).map_or(0, |g| g.unreadable)
    }

    /// ADR-030, section 6: group messages we never got, over every member's
    /// session, as a chat counts its `seq`: indexes skipped between the first
    /// one we can read and the newest we read. Messages at the end are not
    /// seen as missing until a later one comes.
    pub(crate) fn missed(&self, group: &GroupId) -> u64 {
        let Some(g) = self.0.get(group) else {
            return 0;
        };
        g.inbound
            .iter()
            .map(|s| {
                let Some(&newest) = s.seen.last() else {
                    return 0;
                };
                // Past the window only the window counts.
                let from = match s.seen.len() >= SEEN_PER_SESSION {
                    true => s.seen.first().copied().unwrap_or(newest),
                    false => s.session.first_known_index(),
                };
                let span = u64::from(newest.saturating_sub(from)) + 1;
                span.saturating_sub(s.seen.len() as u64)
            })
            .sum()
    }

    pub(crate) fn pickle(&self) -> Vec<GroupState> {
        self.0
            .iter()
            .map(|(id, g)| GroupState {
                id: *id,
                outbound: g.outbound.pickle(),
                made_at: g.made_at,
                sent: g.sent,
                inbound: g
                    .inbound
                    .iter()
                    .map(|s| (s.member, s.session.pickle(), s.seen.clone()))
                    .collect(),
                unreadable: g.unreadable,
            })
            .collect()
    }

    pub(crate) fn from_pickle(state: Vec<GroupState>) -> Self {
        Self(
            state
                .into_iter()
                .map(|g| {
                    let inbound = g
                        .inbound
                        .into_iter()
                        .map(|(member, p, seen)| Inbound {
                            member,
                            session: InboundGroupSession::from_pickle(p),
                            seen,
                        })
                        .collect();
                    let group = Group {
                        outbound: GroupSession::from_pickle(g.outbound),
                        made_at: g.made_at,
                        sent: g.sent,
                        inbound,
                        unreadable: g.unreadable,
                    };
                    (g.id, group)
                })
                .collect(),
        )
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct GroupState {
    id: GroupId,
    outbound: GroupSessionPickle,
    made_at: u64,
    sent: u32,
    inbound: Vec<(Ed25519Key, InboundGroupSessionPickle, BTreeSet<u32>)>,
    #[serde(default)]
    unreadable: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ADR-075 amendment 1: the largest group write, a full 16 KiB bucket,
    /// fits under the relay's cap, so the cap cannot drift below the format.
    #[test]
    fn the_largest_group_write_fits_the_relay_cap() {
        const G: GroupId = [7; 16];
        let me = [1; 32];
        let mut groups = Groups::default();
        groups.start(G, me, 0).unwrap();
        let body = Body::Message {
            id: u64::MAX,
            sent_at: u64::MAX,
            expires_in: Some(u32::MAX),
            reply_to: None,
            text: "a".repeat(crate::proto::MAX_TEXT_BYTES),
        };
        let wire = groups.encrypt(G, me, body).unwrap();
        assert!(wire.len() > 16 * 1024, "the largest bucket: {}", wire.len());
        assert!(
            wire.len() <= crate::proto::MAX_GROUP_BODY_BYTES,
            "{}",
            wire.len()
        );
    }

    /// ADR-030 amendment 1: an authentic group message this version cannot
    /// read marks its index read and counts apart; it is no gap.
    #[test]
    fn an_unreadable_group_message_is_no_gap() {
        const G: GroupId = [7; 16];
        let me = [1; 32];
        let mut groups = Groups::default();
        groups.start(G, me, 0).unwrap();
        let first = groups.encrypt(G, me, Body::Delete { id: 1 }).unwrap();
        groups.decrypt(&G, &first).unwrap();
        let inner = GroupInner {
            sender: me,
            group: G,
            body: Body::Delete { id: 2 },
        };
        let plain = crate::tests::break_after(inner.to_padded().unwrap());
        let g = groups.0.get_mut(&G).unwrap();
        let message = g.outbound.encrypt(&plain);
        g.sent += 1;
        let broken = GroupCiphertext {
            session_id: g.outbound.session_id(),
            message: message.to_bytes(),
        }
        .encode();
        assert_eq!(groups.decrypt(&G, &broken).unwrap(), (me, Body::Unknown));
        let next = groups.encrypt(G, me, Body::Delete { id: 3 }).unwrap();
        groups.decrypt(&G, &next).unwrap();
        assert_eq!((groups.missed(&G), groups.unreadable(&G)), (0, 1));
    }
}
