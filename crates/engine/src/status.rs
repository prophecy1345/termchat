//! Own status (ADR-068): "do not disturb" and a short line, to the people who
//! know our main identity and to our own devices. A change goes to each
//! contact with the next thing we send them or at its own random moment, so
//! the relay sees no burst across queues. Off by default and mutual.

use super::*;
use crate::data::{StatusWrite, apply_status};
use termchat_core::proto::{STATUS_LEVEL, check_status};

/// Seconds a changed status waits for a contact, at random within.
const WAIT_MIN: u64 = 60;
const WAIT_MAX: u64 = 600;
/// At most one status per contact in this many seconds.
const GAP: u64 = 60;

/// ADR-068, section 7: the ends the forms offer, in seconds from now.
pub const STATUS_DURATIONS: [(&str, Option<u64>); 5] = [
    ("No end", None),
    ("1 hour", Some(3600)),
    ("8 hours", Some(8 * 3600)),
    ("1 day", Some(86_400)),
    ("1 week", Some(7 * 86_400)),
];

/// The text as the apps show it: cleaned, `None` when nothing is left.
pub fn status_text(w: &StatusWrite) -> Option<String> {
    let text = clean(w.text.as_deref()?);
    (!text.trim().is_empty()).then_some(text)
}

/// One line for a header or a list: "do not disturb · text", either alone.
pub fn status_label(w: &StatusWrite) -> String {
    match (w.dnd, status_text(w)) {
        (true, Some(t)) => format!("do not disturb · {t}"),
        (true, None) => "do not disturb".into(),
        (false, t) => t.unwrap_or_default(),
    }
}

fn wait() -> u64 {
    WAIT_MIN + getrandom::u64().unwrap_or(0) % (WAIT_MAX - WAIT_MIN + 1)
}

impl Engine {
    pub fn status_enabled(&self) -> bool {
        self.status_on
    }

    /// Off clears our status for everyone it went to, and forgets the
    /// contacts' and the "notify during do not disturb" marks.
    pub fn set_status_enabled(&mut self, on: bool) {
        if on == self.status_on {
            return;
        }
        if !on {
            self.write_status(false, None, None);
            for c in &mut self.data.contacts {
                c.status = None;
                c.dnd_notify = false;
            }
        }
        self.status_on = on;
        self.persist();
    }

    /// Ours as shown: nothing while off, after a reset or past its end.
    pub fn my_status(&self) -> Option<&StatusWrite> {
        let w = self.data.status.as_ref()?;
        (self.status_on && w.shown(now())).then_some(w)
    }

    /// A contact's as shown, likewise.
    pub fn status_of<'a>(&self, c: &'a Contact) -> Option<&'a StatusWrite> {
        let w = c.status.as_ref()?;
        (self.status_on && w.shown(now())).then_some(w)
    }

    /// Our own notifications are quiet (section 6).
    pub fn dnd(&self) -> bool {
        self.my_status().is_some_and(|w| w.dnd)
    }

    /// Sets ours; an empty text is none, an end only with something to end.
    pub fn set_my_status(
        &mut self,
        dnd: bool,
        text: Option<&str>,
        until: Option<u64>,
    ) -> Result<(), String> {
        if !self.status_on {
            return Err("status is off in the settings".into());
        }
        let text = text.map(str::trim).filter(|t| !t.is_empty());
        let until = until.filter(|_| dnd || text.is_some());
        check_status(1, dnd, text, until).map_err(|e| match e {
            proto::Error::TooLarge => {
                format!("a status is at most {} characters", proto::MAX_STATUS_CHARS)
            }
            _ => "a status is one line of text".into(),
        })?;
        if until.is_some_and(|t| t <= now()) {
            return Err("that time has passed".into());
        }
        self.write_status(dnd, text.map(String::from), until);
        match self.persist() {
            true => Ok(()),
            false => Err(self.take_note()),
        }
    }

    pub fn clear_my_status(&mut self) -> Result<(), String> {
        self.set_my_status(false, None, None)
    }

    /// ADR-068, section 6: contact `i` notifies through "do not disturb".
    pub fn set_dnd_notify(&mut self, i: usize, on: bool) {
        if let Some(c) = self.data.contacts.get_mut(i) {
            c.dnd_notify = on && self.status_on;
            self.persist();
        }
    }

    /// A new write of ours; a reset only if something is shown now.
    fn write_status(&mut self, dnd: bool, text: Option<String>, until: Option<u64>) {
        let current = self.data.status.as_ref();
        if !dnd && text.is_none() && current.is_none_or(|w| !w.shown(now())) {
            return;
        }
        // ADR-067's rule: a restored backup cannot leave us behind.
        let seq = current.map_or(0, |w| w.seq).saturating_add(1).max(now());
        self.data.status = Some(StatusWrite {
            seq,
            device: self.me(),
            dnd,
            text,
            until,
        });
    }

    /// Contact `i` takes our status: one of our devices, or a person who
    /// knows our main identity, accepted, not blocked, new enough.
    fn takes_status(&self, i: usize) -> bool {
        let c = &self.data.contacts[i];
        c.understands >= STATUS_LEVEL
            && !c.left
            && !c.notes
            && !c.ai
            && !c.blocked
            && (c.own || (c.profile.is_none() && !self.is_request(&c.key)))
    }

    /// What contact `i` is owed: our current write, if they have not had
    /// it. A reset only to someone who got a status; with ours off, only a
    /// reset. To our devices, only the writer's own, or from the primary
    /// when the writer is no longer one of ours.
    fn status_owed(&self, i: usize) -> Option<&StatusWrite> {
        let w = self.data.status.as_ref()?;
        let c = &self.data.contacts[i];
        let owed = c.status_sent != Some(w.key())
            && (c.status_sent.is_some() || !w.is_reset())
            && (self.status_on || w.is_reset())
            && (!c.own || w.device == self.me() || (self.is_primary() && !self.lists(&w.device)));
        (owed && self.takes_status(i)).then_some(w)
    }

    /// Sends what contact `i` is owed if its moment came, or `busy`:
    /// something else goes to them now. Our devices get it at once.
    pub(super) fn send_status(&mut self, i: usize, busy: bool) {
        let Some(body) = self.status_owed(i).map(StatusWrite::body) else {
            self.data.contacts[i].status_due = None;
            return;
        };
        let t = now();
        let c = &mut self.data.contacts[i];
        if !(c.own || busy || c.status_due.is_some_and(|d| d <= t)) {
            return;
        }
        let next = c.status_sent_at.saturating_add(GAP);
        if t < next {
            c.status_due = Some(next);
            return;
        }
        let (key, own) = (c.key, c.own);
        let sent = match own {
            true => self.transmit(&key, body.clone()),
            // To their devices only: never a copy to ours (proto refuses it).
            false => self.transmit_each(&key, body.clone(), false),
        };
        // Audit 2026-12-10 R2: sent once the relay has it; until then the
        // gap paces a retry, so a close before the answer loses nothing.
        if let Ok(id) = sent
            && let Body::Status { seq, device, .. } = body
        {
            self.status_out.insert(id, (key, (seq, device)));
            let c = &mut self.data.contacts[i];
            (c.status_sent_at, c.status_due) = (t, None);
        }
    }

    /// The relay took status `sent` for contact `key`.
    pub(super) fn status_accepted(&mut self, key: &Ed25519Key, sent: (u64, Ed25519Key)) {
        if let Some(i) = self.index(key) {
            self.data.contacts[i].status_sent = Some(sent);
            self.persist();
        }
    }

    /// Timers: ends that passed, contacts that became owed get a moment,
    /// moments that came go.
    pub(super) fn status_due(&mut self) {
        let t = now();
        let mut dirty = false;
        let ours = self.data.status.iter_mut();
        for w in ours.chain(
            self.data
                .contacts
                .iter_mut()
                .filter_map(|c| c.status.as_mut()),
        ) {
            dirty |= w.expire(t);
        }
        for i in 0..self.data.contacts.len() {
            if self.status_owed(i).is_none() {
                dirty |= self.data.contacts[i].status_due.take().is_some();
                continue;
            }
            let c = &mut self.data.contacts[i];
            if !c.own && c.status_due.is_none() {
                c.status_due = Some(t + wait());
                dirty = true;
                continue;
            }
            let go = c.own || c.status_due.is_some_and(|d| d <= t);
            if go && self.out_addr(i).is_some() && self.has_session(&self.data.contacts[i].key) {
                let before = self.data.contacts[i].status_sent_at;
                self.send_status(i, false);
                dirty |= self.data.contacts[i].status_sent_at != before;
            }
        }
        if dirty {
            self.persist();
        }
    }

    /// At unlock: a moment that passed while we were away is drawn again,
    /// so a device opened after a week sends no burst in its first second.
    pub(super) fn redraw_status_waits(&mut self) {
        let t = now();
        for c in &mut self.data.contacts {
            if c.status_due.is_some_and(|d| d <= t) {
                c.status_due = Some(t + wait());
            }
        }
    }

    /// A status from contact `i`: theirs, or from one of our devices ours.
    pub(super) fn take_status(&mut self, i: usize, w: StatusWrite) {
        if !self.status_on {
            return;
        }
        let c = &self.data.contacts[i];
        if c.own {
            if !self.lists(&w.device) {
                return;
            }
            let key = w.key();
            if apply_status(&mut self.data.status, w) {
                // The writer tells everyone it can reach; we tell only those
                // who become owed here later.
                for j in 0..self.data.contacts.len() {
                    if self.takes_status(j) {
                        let c = &mut self.data.contacts[j];
                        (c.status_sent, c.status_due) = (Some(key), None);
                    }
                }
            }
            return;
        }
        // ADR-014: an incognito contact gets none of ours and shows none.
        if c.notes || c.ai || c.profile.is_some() {
            return;
        }
        apply_status(&mut self.data.contacts[i].status, w);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{contact, offline};
    use super::*;
    use crate::data::apply_status;

    fn write(seq: u64, device: u8, dnd: bool, text: Option<&str>) -> StatusWrite {
        StatusWrite {
            seq,
            device: [device; 32],
            dnd,
            text: text.map(String::from),
            until: None,
        }
    }

    #[test]
    fn the_register_takes_only_a_greater_seq_and_device() {
        let mut r = None;
        assert!(apply_status(&mut r, write(5, 1, true, None)));
        assert!(
            !apply_status(&mut r, write(5, 1, false, Some("again"))),
            "repeat"
        );
        assert!(
            !apply_status(&mut r, write(4, 9, false, Some("old"))),
            "older"
        );
        assert!(r.as_ref().is_some_and(|w| w.dnd));
        assert!(
            apply_status(&mut r, write(5, 2, false, Some("tie"))),
            "device decides"
        );
        assert!(!apply_status(&mut r, write(5, 1, true, None)));
        assert_eq!(r.unwrap().text.as_deref(), Some("tie"));
    }

    #[test]
    fn the_label_is_plain_clean_text() {
        assert_eq!(status_label(&write(1, 1, true, None)), "do not disturb");
        assert_eq!(
            status_label(&write(1, 1, true, Some("away"))),
            "do not disturb · away"
        );
        let label = status_label(&write(1, 1, false, Some("a\u{202e}b\u{1b}[2J")));
        assert!(
            !label.contains('\u{202e}') && !label.contains('\u{1b}'),
            "{label:?}"
        );
        // Nothing left after cleaning is no text.
        assert_eq!(status_text(&write(1, 1, false, Some("\u{202e}"))), None);
        assert_eq!(STATUS_DURATIONS[0], ("No end", None));
    }

    #[test]
    fn an_end_erases_the_content_and_keeps_the_key() {
        let mut w = write(3, 1, true, Some("away"));
        w.until = Some(now() + 60);
        assert!(w.shown(now()) && !w.expire(now()));
        w.until = Some(now() - 1);
        assert!(!w.shown(now()));
        assert!(w.expire(now()) && w.is_reset() && w.key() == (3, [1; 32]));
        let mut r = Some(w);
        assert!(!apply_status(&mut r, write(2, 1, true, Some("back?"))));
    }

    #[tokio::test]
    async fn statuses_come_only_from_people_while_on() {
        let (mut e, dir) = offline("status-take");
        e.data.push_person(contact(1, "ann"));
        let mut incognito = contact(2, "bo");
        incognito.profile = Some([7; 32]);
        e.data.push_person(incognito);
        let mut own = contact(3, "laptop");
        own.own = true;
        e.data.contacts.push(own);
        let (ann, bo) = (e.index(&[1; 32]).unwrap(), e.index(&[2; 32]).unwrap());
        let laptop = e.index(&[3; 32]).unwrap();

        // Off: nothing is kept.
        e.take_status(ann, write(1, 1, true, None));
        assert!(e.data.contacts[ann].status.is_none());
        e.set_status_enabled(true);
        e.take_status(ann, write(1, 1, true, Some("away")));
        let c = &e.data.contacts[ann];
        assert_eq!(e.status_of(c).and_then(|w| w.text.as_deref()), Some("away"));
        // ADR-014: an incognito contact shows none.
        e.take_status(bo, write(1, 2, true, None));
        assert!(e.data.contacts[bo].status.is_none());
        // A device not on our list does not write ours.
        e.take_status(laptop, write(9, 3, true, None));
        assert!(e.data.status.is_none() && !e.dnd());
        // Off again forgets theirs.
        e.data.contacts[ann].dnd_notify = true;
        e.set_status_enabled(false);
        let c = &e.data.contacts[ann];
        assert!(c.status.is_none() && !c.dnd_notify);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn ours_is_owed_to_people_who_read_it() {
        let (mut e, dir) = offline("status-owed");
        for (k, name) in [(1, "ann"), (2, "bo"), (3, "cy")] {
            e.data.push_person(contact(k, name));
        }
        let (ann, bo, cy) = (0, 1, 2);
        assert_eq!(e.data.contacts[cy].key, [3; 32]);
        e.data.contacts[ann].understands = STATUS_LEVEL;
        e.data.contacts[bo].understands = STATUS_LEVEL - 1;
        e.data.contacts[cy].understands = STATUS_LEVEL;
        e.data.contacts[cy].profile = Some([7; 32]);
        assert!(e.set_my_status(true, None, None).is_err(), "off");
        e.set_status_enabled(true);
        // Nothing to clear: no write at all.
        e.clear_my_status().unwrap();
        assert!(e.data.status.is_none());

        // Taken before: `now()` after the write may be a second later.
        let before = now();
        e.set_my_status(true, Some("  on holiday  "), Some(now() + 3600))
            .unwrap();
        let mine = e.my_status().unwrap();
        assert_eq!(mine.text.as_deref(), Some("on holiday"));
        assert!(mine.seq >= before && e.dnd());
        assert!(e.status_owed(ann).is_some());
        assert!(e.status_owed(bo).is_none(), "below the level");
        assert!(e.status_owed(cy).is_none(), "incognito");
        // The tick gives each owed contact its own moment.
        e.tick();
        let due = e.data.contacts[ann].status_due.unwrap() - now();
        assert!((WAIT_MIN - 1..=WAIT_MAX).contains(&due), "{due}");
        assert!(e.data.contacts[bo].status_due.is_none());
        // A moment that passed while locked is drawn again.
        e.data.contacts[ann].status_due = Some(1);
        e.redraw_status_waits();
        assert!(e.data.contacts[ann].status_due.unwrap() >= now() + WAIT_MIN);

        // A reset goes only to someone who had a status.
        e.clear_my_status().unwrap();
        assert!(e.status_owed(ann).is_none() && e.my_status().is_none());
        e.data.contacts[ann].status_sent = Some((1, [0; 32]));
        assert!(e.status_owed(ann).is_some());
        // Bad input never becomes a write.
        for text in ["two\nlines", &"a".repeat(proto::MAX_STATUS_CHARS + 1)] {
            assert!(e.set_my_status(false, Some(text), None).is_err());
        }
        assert!(e.set_my_status(true, None, Some(now() - 1)).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_restored_older_seq_still_wins() {
        let (mut e, dir) = offline("status-seq");
        e.set_status_enabled(true);
        e.data.status = Some(write(5, 0, true, None));
        let before = now();
        e.set_my_status(false, Some("back"), None).unwrap();
        assert!(e.data.status.as_ref().unwrap().seq >= before);
        // Another device's far write is passed by one.
        e.data.status = Some(write(u64::MAX - 1, 0, true, None));
        e.set_my_status(false, Some("later"), None).unwrap();
        assert_eq!(e.data.status.as_ref().unwrap().seq, u64::MAX);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn do_not_disturb_quiets_all_but_marked_chats() {
        let (mut e, dir) = offline("status-dnd");
        e.data.push_person(contact(1, "ann"));
        e.data.push_person(contact(2, "pager"));
        let g = e.create_group("ops").unwrap();
        let group = e.data.groups[g].id;
        let mut m = data::Msg::default();
        (m.text, m.status) = ("@me look".into(), Status::Received);
        e.data.groups[g].messages.push(m);
        let alerts = || {
            vec![
                Happened::Alert {
                    key: [1; 32],
                    request: false,
                },
                Happened::Alert {
                    key: [2; 32],
                    request: false,
                },
                Happened::GroupAlert {
                    group,
                    in_view: false,
                },
            ]
        };
        e.set_status_enabled(true);
        e.set_dnd_notify(1, true);
        e.happened = alerts();
        e.quiet_muted(0);
        assert_eq!(e.happened.len(), 3, "no status, no quiet");

        e.set_my_status(true, None, Some(now() + 60)).unwrap();
        e.happened = alerts();
        e.quiet_muted(0);
        let pager = Happened::Alert {
            key: [2; 32],
            request: false,
        };
        assert_eq!(e.happened, [pager], "a mention too is quiet");
        // A chat's own mute still holds for the marked one.
        e.data.contacts[1].muted_until = Some(u64::MAX);
        e.happened = alerts();
        e.quiet_muted(0);
        assert!(e.happened.is_empty());
        e.data.contacts[1].muted_until = None;

        // A status without "do not disturb" is quiet about nothing.
        e.set_my_status(false, Some("reading"), None).unwrap();
        e.happened = alerts();
        e.quiet_muted(0);
        assert_eq!(e.happened.len(), 3);
        // The end of "do not disturb" ends the quiet.
        e.set_my_status(true, None, Some(now() + 60)).unwrap();
        e.data.status.as_mut().unwrap().until = Some(now() - 1);
        e.tick();
        assert!(e.data.status.as_ref().unwrap().is_reset());
        e.happened = alerts();
        e.quiet_muted(0);
        assert_eq!(e.happened.len(), 3);
        // The mark goes with the setting.
        e.set_status_enabled(false);
        assert!(!e.data.contacts[1].dnd_notify);
        e.set_dnd_notify(1, true);
        assert!(!e.data.contacts[1].dnd_notify, "no mark while off");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_file_from_before_opens_and_writes_no_new_fields() {
        let (e, dir) = offline("status-file");
        let json = serde_json::to_string(&e.data).unwrap();
        assert!(!json.contains("status") && !json.contains("dnd_notify"));
        let back: Data = serde_json::from_str(&json).unwrap();
        assert!(back.status.is_none() && back.contacts.iter().all(|c| c.status.is_none()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
