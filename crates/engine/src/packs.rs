use super::*;

pub type PackInstall = (crate::emoji::PackInfo, bool);

/// ADR-069: the least time between two pack changes made here, seconds.
const GROUP_PACK_WAIT: u64 = 60;

impl Engine {
    fn pack_at(&self, hash: &[u8; 64]) -> Result<usize, String> {
        self.data
            .emoji_packs
            .iter()
            .position(|pack| crate::emoji::pack_hash(pack) == *hash)
            .ok_or_else(|| "no such emoji pack".into())
    }

    fn checked_pack(&self, hash: &[u8; 64]) -> Result<&crate::emoji::Pack, String> {
        let pack = &self.data.emoji_packs[self.pack_at(hash)?];
        if !crate::emoji::pack_valid(pack) {
            return Err("this emoji pack is invalid; delete it or replace the state backup".into());
        }
        Ok(pack)
    }

    pub fn emoji_packs(&self) -> Vec<crate::emoji::PackInfo> {
        self.data
            .emoji_packs
            .iter()
            .map(crate::emoji::pack_info)
            .collect()
    }

    pub fn install_emoji_pack(&mut self, bytes: &[u8]) -> Result<PackInstall, String> {
        let pack = crate::emoji::check_pack(bytes).map_err(|e| e.to_string())?;
        let info = crate::emoji::pack_info(&pack);
        if let Some(old) = self
            .data
            .emoji_packs
            .iter()
            .find(|old| crate::emoji::pack_hash(old) == info.hash)
        {
            return Ok((crate::emoji::pack_info(old), false));
        }
        if self.data.emoji_packs.len() >= crate::emoji::MAX_PACKS {
            return Err(format!(
                "at most {} emoji packs can be installed",
                crate::emoji::MAX_PACKS
            ));
        }
        let used = self.data.emoji_packs.iter().fold(0usize, |sum, pack| {
            sum.saturating_add(crate::emoji::canonical_size(pack))
        });
        if used.saturating_add(info.canonical_size) > crate::emoji::MAX_PACKS_BYTES {
            return Err(format!(
                "emoji packs are limited to {} KiB together",
                crate::emoji::MAX_PACKS_BYTES / 1024
            ));
        }
        self.data.emoji_packs.push(pack);
        self.data.refresh_packs();
        self.persist();
        Ok((info, true))
    }

    pub fn delete_emoji_pack(&mut self, hash: &[u8; 64]) -> Result<(), String> {
        let at = self.pack_at(hash)?;
        self.data.emoji_packs.remove(at);
        self.data.refresh_packs();
        self.persist();
        Ok(())
    }

    pub fn emoji_pack_file(&self, hash: &[u8; 64]) -> Result<(String, Vec<u8>), String> {
        let pack = self.checked_pack(hash)?;
        Ok((
            crate::emoji::pack_file_name(&pack.name),
            crate::emoji::canonical(pack),
        ))
    }

    pub fn forward_emoji_pack(&mut self, hash: &[u8; 64], contact: usize) -> Result<(), String> {
        let (name, bytes) = self.emoji_pack_file(hash)?;
        self.send_file(contact, &name, bytes)
    }

    pub fn forward_emoji_pack_group(
        &mut self,
        hash: &[u8; 64],
        group: usize,
    ) -> Result<(), String> {
        let (name, bytes) = self.emoji_pack_file(hash)?;
        self.send_group_file(group, &name, bytes)
    }

    pub fn missing_emoji_pack(&self, text: &str) -> Option<crate::emoji::Reference> {
        crate::emoji::missing_pack_reference(text, &self.data.drawable_packs)
    }

    pub fn ask_emoji_pack(&mut self, contact: usize, pack: &str, name: &str) -> Result<(), String> {
        let text = format!(":{pack}/{name}:");
        if crate::emoji::parse_reference(&text)
            .and_then(|r| r.pack)
            .is_none()
        {
            return Err("no such emoji reference".into());
        }
        self.send(contact, &crate::emoji::ask_text(pack, name))
    }

    /// ADR-061 §9: in a group the request goes to the author of message
    /// `m` directly, and only when they are an accepted contact.
    pub fn ask_emoji_pack_group(
        &mut self,
        group: usize,
        m: usize,
        pack: &str,
        name: &str,
    ) -> Result<(), String> {
        let contact = self.pack_author(group, m)?;
        self.ask_emoji_pack(contact, pack, name)
    }

    /// The chat that gets a group's pack request: its author's, if accepted.
    fn pack_author(&self, group: usize, m: usize) -> Result<usize, String> {
        let author = self
            .data
            .groups
            .get(group)
            .and_then(|g| g.messages.get(m))
            .filter(|msg| !msg.mine)
            .and_then(|msg| msg.author)
            .ok_or("no author to ask")?;
        self.index(&author)
            .filter(|&i| {
                let c = &self.data.contacts[i];
                !c.blocked && !c.left && !c.own && !c.ai && !c.request_pending
            })
            .ok_or_else(|| {
                "the author is not your contact: a pack can be asked for only in a direct chat"
                    .into()
            })
    }

    /// ADR-069: the packs group `g` draws with: its own first, then ours.
    pub fn group_packs(&self, g: usize) -> &[crate::emoji::Pack] {
        self.data.packs_in_group(g)
    }

    /// ADR-069: the group's pack, when one is attached and kept here.
    pub fn group_pack(&self, g: usize) -> Option<crate::emoji::PackInfo> {
        let pack = self.data.groups.get(g)?.pack.as_ref()?.pack.as_ref()?;
        Some(crate::emoji::pack_info(pack))
    }

    /// ADR-069: a pack was attached but is not kept for want of room.
    pub fn group_pack_not_kept(&self, g: usize) -> bool {
        self.data
            .groups
            .get(g)
            .and_then(|x| x.pack.as_ref())
            .is_some_and(|w| w.over_cap)
    }

    /// ADR-069, rule 18: only the main admin sees the menu item, and only
    /// with something to attach or detach.
    pub fn group_pack_menu(&self, g: usize) -> bool {
        self.can_pin_group(g)
            && (self.group_pack(g).is_some()
                || self.group_pack_not_kept(g)
                || self.data.emoji_packs.iter().any(crate::emoji::pack_valid))
    }

    pub fn emoji_sprite_in_group(&self, g: usize, reference: &str) -> Option<crate::emoji::Sprite> {
        crate::emoji::resolve_reference(self.group_packs(g), reference)
    }

    pub fn emoji_choices_in_group(&self, g: usize) -> Vec<crate::emoji::EmojiChoice> {
        match self.data.groups.get(g).map(|x| x.drawable.as_slice()) {
            Some([own, ..]) => crate::emoji::emoji_choices_in_group(self.group_packs(g), own),
            _ => self.emoji_choices(),
        }
    }

    pub fn parse_markdown_in_group(
        &self,
        g: usize,
        text: &str,
    ) -> Option<Vec<crate::markdown::Block>> {
        crate::markdown::parse_with_packs(text, self.group_packs(g))
    }

    /// ADR-069, section 3: the file is read by the one checker, and must be
    /// the canonical form its own pack rebuilds to.
    fn parse_group_pack(bytes: &[u8]) -> Result<crate::emoji::Pack, String> {
        if bytes.len() > proto::MAX_GROUP_PACK_BYTES {
            return Err("too large".into());
        }
        let pack = crate::emoji::check_pack(bytes).map_err(|e| e.to_string())?;
        match crate::emoji::canonical(&pack) == bytes {
            true => Ok(pack),
            false => Err("not in the canonical form".into()),
        }
    }

    /// ADR-069, section 1: the main admin attaches pack `hash`, one of ours,
    /// to group `g`. Returns how many members are known to be on an older
    /// app, and how many are not known.
    pub fn attach_group_pack(
        &mut self,
        g: usize,
        hash: &[u8; 64],
    ) -> Result<(usize, usize), String> {
        if !self.can_pin_group(g) {
            return Err("only the group's main admin does this".into());
        }
        let pack = self.checked_pack(hash)?.clone();
        let bytes = crate::emoji::canonical(&pack);
        if bytes.len() > proto::MAX_GROUP_PACK_BYTES {
            return Err(format!(
                "this pack is {} bytes; a group pack is at most {}",
                bytes.len(),
                proto::MAX_GROUP_PACK_BYTES
            ));
        }
        let group = &self.data.groups[g];
        if group
            .pack
            .as_ref()
            .and_then(|w| w.pack.as_ref())
            .is_some_and(|old| crate::emoji::pack_hash(old) == *hash)
        {
            return Err("this pack is already attached".into());
        }
        self.queue_group_pack(g, Some((pack, bytes)))?;
        Ok(self.older_members(g, proto::GROUP_PACK_LEVEL))
    }

    /// ADR-069: the main admin takes the group's pack off.
    pub fn detach_group_pack(&mut self, g: usize) -> Result<(), String> {
        if !self.can_pin_group(g) {
            return Err("only the group's main admin does this".into());
        }
        // Audit 2026-12-10 R5: a pack kept only as a write, for want of
        // room here, is still the group's to take off.
        if self.group_pack(g).is_none() && !self.group_pack_not_kept(g) {
            return Err("the group has no pack".into());
        }
        self.queue_group_pack(g, None)
    }

    /// Members who are contacts and report a level below `level`, and
    /// members whose level we do not know (ADR-069, section 9).
    pub(super) fn older_members(&self, g: usize, level: u16) -> (usize, usize) {
        let me = self.identity_key();
        let (mut older, mut unknown) = (0, 0);
        for m in self.data.groups[g]
            .members()
            .iter()
            .filter(|m| m.ed25519 != me)
        {
            match self
                .index(&m.ed25519)
                .map(|i| self.data.contacts[i].understands)
            {
                Some(l) if l >= level => {}
                Some(l) if l > 0 => older += 1,
                _ => unknown += 1,
            }
        }
        (older, unknown)
    }

    /// The write is applied here when queued and goes to the group; the undo
    /// is the register before the oldest write still waiting, so a roster
    /// taking the role from us can put it back (ADR-069, section 4).
    fn queue_group_pack(
        &mut self,
        g: usize,
        attach: Option<(crate::emoji::Pack, Vec<u8>)>,
    ) -> Result<(), String> {
        let at = now();
        let group = &self.data.groups[g];
        if at < group.pack_changed_at.saturating_add(GROUP_PACK_WAIT) {
            return Err("wait a minute before changing the group pack again".into());
        }
        if let Some((pack, _)) = &attach {
            let room = data::MAX_GROUP_PACKS_BYTES
                .saturating_sub(data::Group::pack_bytes_except(&self.data.groups, g));
            if crate::emoji::canonical_size(pack) > room {
                return Err("your group packs are limited to 256 KiB together".into());
            }
        }
        let best = group.pack.as_ref().map_or(0, |w| w.seq);
        let seq = best
            .checked_add(1)
            .ok_or("the group pack ordering is exhausted")?
            .max(at);
        let device = self.me();
        let write = data::GroupPackWrite {
            seq,
            device,
            pack: attach.as_ref().map(|(p, _)| p.clone()),
            broadcast: true,
            over_cap: false,
        };
        let body = Body::GroupPack {
            group: group.id,
            seq,
            device,
            pack: attach.map(|(_, bytes)| bytes),
        };
        let group = &mut self.data.groups[g];
        if !group
            .outbox
            .iter()
            .any(|b| matches!(b, Body::GroupPack { .. }))
        {
            group.pack_undo = Some(group.pack.clone());
        }
        group.pack = Some(write);
        group.pack_changed_at = at;
        group.outbox.push(body);
        self.data.refresh_group_pack(g);
        self.persist();
        self.flush_group(g);
        Ok(())
    }

    /// ADR-069, section 5: copy the group's pack into our own list. Nothing
    /// is added by itself; a second press changes nothing (the hash).
    /// `seen`: the pack the person looked at; a newer one is not copied
    /// in its place (audit 2026-12-10 R7).
    pub fn add_group_pack_to_mine(
        &mut self,
        g: usize,
        seen: &[u8; 64],
    ) -> Result<PackInstall, String> {
        let pack = self
            .data
            .groups
            .get(g)
            .and_then(|x| x.pack.as_ref()?.pack.as_ref())
            .ok_or("the group has no pack here")?;
        if crate::emoji::pack_hash(pack) != *seen {
            return Err("the group pack has changed; look at it again".into());
        }
        if !crate::emoji::pack_valid(pack) {
            return Err("this emoji pack is invalid".into());
        }
        let bytes = crate::emoji::canonical(pack);
        self.install_emoji_pack(&bytes)
    }

    /// ADR-069: a write for group `g`, read inside Megolm (`broadcast`) or as
    /// the main admin's one-to-one catch-up copy. Nothing from it reaches the
    /// feed; a pack that fails the check says so in one status line.
    pub(crate) fn take_group_pack(
        &mut self,
        g: usize,
        sender: Ed25519Key,
        write: (u64, Ed25519Key, Option<Vec<u8>>),
        broadcast: bool,
    ) {
        let (seq, device, bytes) = write;
        let group = &self.data.groups[g];
        if seq == 0
            || group.left
            || group.main_admin() != Some(sender)
            || seq.saturating_sub(now()) > crate::engine::PIN_CLOCK_AHEAD
        {
            return;
        }
        let pack = match bytes.as_deref().map(Self::parse_group_pack).transpose() {
            Ok(pack) => pack,
            Err(_) => {
                self.happened.push(Happened::Notice(
                    "a group emoji pack was not accepted".into(),
                ));
                return;
            }
        };
        if broadcast {
            self.modlog_heard_pack(g, sender, seq, device, pack.as_ref());
            // Audit 2026-12-10 R8: the copy we hold, now heard from the
            // group, is no longer one a later copy may replace.
            if let Some(old) = &mut self.data.groups[g].pack
                && (old.seq, old.device) == (seq, device)
                && !old.broadcast
            {
                old.broadcast = true;
                self.persist();
                return;
            }
        }
        let mut write = data::GroupPackWrite {
            seq,
            device,
            pack,
            broadcast,
            over_cap: false,
        };
        if !self.data.groups[g].pack_wins(&write) {
            return;
        }
        if let Some(pack) = &write.pack {
            let room = data::MAX_GROUP_PACKS_BYTES
                .saturating_sub(data::Group::pack_bytes_except(&self.data.groups, g));
            if crate::emoji::canonical_size(pack) > room {
                write.pack = None;
                write.over_cap = true;
                self.happened.push(Happened::Notice(
                    "a group emoji pack is not shown: too many group packs".into(),
                ));
            }
        }
        self.data.groups[g].pack = Some(write);
        self.data.refresh_group_pack(g);
        self.persist();
    }

    /// ADR-069, section 7: a verified write is logged once it is the highest
    /// heard from the queue. Catch-up copies are not history.
    pub(crate) fn modlog_heard_pack(
        &mut self,
        g: usize,
        by: Ed25519Key,
        seq: u64,
        device: Ed25519Key,
        pack: Option<&crate::emoji::Pack>,
    ) {
        let group = &mut self.data.groups[g];
        if group.pack_heard.is_some_and(|heard| heard >= (seq, device)) {
            return;
        }
        group.pack_heard = Some((seq, device));
        let event = match pack {
            Some(p) => {
                let info = crate::emoji::pack_info(p);
                data::ModLogEvent::GroupPackSet {
                    by,
                    name: info.name,
                    version: info.version,
                    short_hash: info.short_hash,
                    seq,
                }
            }
            None => data::ModLogEvent::GroupPackRemoved { by, seq },
        };
        group.modlog_push(now(), event);
    }

    /// Our own write, back from the queue: it counts for the log once.
    pub(crate) fn own_pack_echo(&mut self, g: usize, write: (u64, Ed25519Key, Option<Vec<u8>>)) {
        let (seq, device, bytes) = write;
        let me = self.identity_key();
        let group = &self.data.groups[g];
        if seq == 0
            || group.main_admin() != Some(me)
            || seq.saturating_sub(now()) > crate::engine::PIN_CLOCK_AHEAD
        {
            return;
        }
        let Ok(pack) = bytes.as_deref().map(Self::parse_group_pack).transpose() else {
            return;
        };
        self.modlog_heard_pack(g, me, seq, device, pack.as_ref());
    }

    /// Audit 2026-12-10 R3: a pack write of ours leaves the outbox when the
    /// transport takes it, before the relay has it. Until its echo is heard
    /// from the group, it goes again; the same `(seq, device)` changes
    /// nothing for those who have it.
    pub(crate) fn requeue_unheard_packs(&mut self) {
        let (me, own) = (self.me(), self.identity_key());
        let mut changed = false;
        for group in &mut self.data.groups {
            let Some(w) = group.pack.as_ref() else {
                continue;
            };
            let unheard = !group.left
                && group.main_admin() == Some(own)
                && w.device == me
                && w.broadcast
                && group.pack_heard.is_none_or(|h| h < (w.seq, w.device))
                && !group
                    .outbox
                    .iter()
                    .any(|b| matches!(b, Body::GroupPack { .. }));
            if unheard {
                let body = Body::GroupPack {
                    group: group.id,
                    seq: w.seq,
                    device: w.device,
                    pack: w.pack.as_ref().map(crate::emoji::canonical),
                };
                group.outbox.push(body);
                changed = true;
            }
        }
        if changed {
            self.persist();
        }
    }

    /// ADR-069, section 10: the pack goes with the group.
    pub(crate) fn erase_group_pack(&mut self, g: usize) {
        let group = &mut self.data.groups[g];
        group.pack = None;
        group.pack_undo = None;
        group.pack_heard = None;
        group.packs_sent.clear();
        group
            .outbox
            .retain(|b| !matches!(b, Body::GroupPack { .. }));
        self.data.refresh_group_pack(g);
    }

    /// ADR-069, section 4: a roster we accepted took the main admin's role
    /// from us, so pack writes of ours still unsent go nowhere.
    pub(crate) fn drop_pack_if_not_main(&mut self, g: usize) {
        let own = self.identity_key();
        let group = &mut self.data.groups[g];
        if group.main_admin() == Some(own) {
            return;
        }
        let before = group.outbox.len();
        group
            .outbox
            .retain(|b| !matches!(b, Body::GroupPack { .. }));
        if group.outbox.len() != before
            && let Some(undo) = group.pack_undo.take()
        {
            group.pack = undo;
            self.data.refresh_group_pack(g);
        }
    }

    pub fn emoji_sprite(&self, reference: &str) -> Option<crate::emoji::Sprite> {
        crate::emoji::resolve_reference(&self.data.drawable_packs, reference)
    }

    pub fn emoji_choices(&self) -> Vec<crate::emoji::EmojiChoice> {
        crate::emoji::emoji_choices(&self.data.drawable_packs)
    }

    pub fn parse_markdown(&self, text: &str) -> Option<Vec<crate::markdown::Block>> {
        crate::markdown::parse_with_packs(text, &self.data.drawable_packs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::{Block, Span};

    fn valid(version: u32) -> Vec<u8> {
        format!(
            "termchat-emoji-pack 1\nname: garden\nauthor: lin\nversion: {version}\n\n[berry]\n1.\n.1\n"
        )
        .into_bytes()
    }

    fn offline(name: &str) -> (Box<Engine>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("termchat-{name}-{}", std::process::id()));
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

    #[tokio::test]
    async fn identical_pack_changes_nothing_but_same_name_coexists() {
        let (mut e, dir) = offline("emoji-packs");
        let (one, added) = e.install_emoji_pack(&valid(1)).unwrap();
        assert!(added);
        let saves = e.saves;
        let (again, added) = e.install_emoji_pack(&valid(1)).unwrap();
        assert!(!added && again.hash == one.hash);
        assert_eq!(e.saves, saves);
        assert_eq!(e.data.emoji_packs.len(), 1);
        let (two, added) = e.install_emoji_pack(&valid(2)).unwrap();
        assert!(added && two.hash != one.hash);
        assert_eq!(e.data.emoji_packs.len(), 2);
        assert_eq!(
            e.emoji_packs()
                .iter()
                .filter(|p| p.name == "garden")
                .count(),
            2
        );
        e.delete_emoji_pack(&one.hash).unwrap();
        assert_eq!(e.data.emoji_packs.len(), 1);
        assert!(e.emoji_pack_file(&two.hash).is_ok());
        assert_eq!(e.data.drawable_packs.len(), 1);
        assert!(e.ask_emoji_pack_group(0, 0, "garden", "berry").is_err());
        assert!(e.ask_emoji_pack(0, "garden", "Berry").is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn pack_file_is_canonical_and_markdown_uses_installed_pack() {
        let (mut e, dir) = offline("emoji-pack-markdown");
        let (info, _) = e.install_emoji_pack(&valid(1)).unwrap();
        let (name, bytes) = e.emoji_pack_file(&info.hash).unwrap();
        assert_eq!(name, "garden.emoji.txt");
        assert_eq!(
            crate::emoji::check_pack(&bytes).unwrap(),
            e.data.emoji_packs[0]
        );
        assert_eq!(
            e.parse_markdown(":garden/berry: :smile: :garden/missing:"),
            Some(vec![Block::Line {
                spans: vec![
                    Span::Emoji {
                        reference: ":garden/berry:".into(),
                        name: "berry".into(),
                        pack: Some("garden".into())
                    },
                    Span::Plain { text: " ".into() },
                    Span::Emoji {
                        reference: ":smile:".into(),
                        name: "smile".into(),
                        pack: None
                    },
                    Span::Plain {
                        text: " :garden/missing:".into()
                    },
                ]
            }])
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn pack_count_limit_and_invalid_saved_pack() {
        let (mut e, dir) = offline("emoji-pack-limits");
        for n in 0..crate::emoji::MAX_PACKS {
            e.data.emoji_packs.push(crate::emoji::Pack {
                name: format!("p{n}"),
                author: "a".into(),
                version: 1,
                sprites: vec![crate::emoji::Sprite {
                    name: "x".into(),
                    rows: vec!["1".into()],
                }],
            });
        }
        assert!(e.install_emoji_pack(&valid(1)).is_err());
        e.data.emoji_packs.clear();
        e.data.emoji_packs.push(crate::emoji::Pack {
            name: "bad".into(),
            author: "a".into(),
            version: 1,
            sprites: vec![],
        });
        let hash = crate::emoji::pack_hash(&e.data.emoji_packs[0]);
        assert!(e.emoji_pack_file(&hash).is_err());
        assert!(e.persist());
        drop(e);
        let opened =
            Engine::unlock(&dir.join("state"), b"correct horse battery staple violin").unwrap();
        let Unlocked::Open(e) = opened else {
            panic!("state opens");
        };
        assert!(
            e.happened
                .iter()
                .any(|h| matches!(h, Happened::Notice(text) if text.contains("bad")))
        );
        assert_eq!(e.data.emoji_packs.len(), 1, "an invalid pack is kept");
        assert!(e.data.drawable_packs.is_empty(), "and never drawn");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn group_pack_request_goes_only_to_an_accepted_author() {
        let (mut e, dir) = offline("emoji-pack-ask");
        let friend = [7u8; 32];
        let stranger = [8u8; 32];
        let blocked = [9u8; 32];
        for (key, block) in [(friend, false), (blocked, true)] {
            e.data.contacts.push(crate::data::Contact {
                key,
                blocked: block,
                ..Default::default()
            });
        }
        let msg = |author| {
            let mut m = crate::data::Msg::default();
            m.author = Some(author);
            m.text = ":garden/berry:".into();
            m
        };
        e.data.groups.push(crate::data::Group {
            messages: vec![msg(friend), msg(stranger), msg(blocked)],
            ..Default::default()
        });
        let friend_at = e.index(&friend).unwrap();
        assert_eq!(e.pack_author(0, 0), Ok(friend_at));
        assert!(e.pack_author(0, 1).is_err(), "not a contact");
        assert!(e.pack_author(0, 2).is_err(), "blocked");
        assert!(e.pack_author(0, 3).is_err(), "no such message");
        e.data.groups[0].messages[0].mine = true;
        assert!(e.pack_author(0, 0).is_err(), "our own message");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn old_state_without_packs_uses_empty_list() {
        let data = crate::data::Data::from_json("{}").unwrap();
        assert!(data.emoji_packs.is_empty());
    }
}
