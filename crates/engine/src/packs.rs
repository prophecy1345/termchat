use super::*;

pub type PackInstall = (crate::emoji::PackInfo, bool);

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
