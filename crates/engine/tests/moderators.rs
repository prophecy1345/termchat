//! Group moderators through a real relay (ADR-042, amendment 5).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use termchat_engine::data::ModLogEvent;
use termchat_engine::{Engine, Setup};
use termchat_relay::{Config, Limits};
use tokio::net::TcpListener;

const PASSWORD: &str = "correct horse battery staple violin";
const ALICE: usize = 0;
const BOB: usize = 1;
const CAROL: usize = 2;

async fn start_relay() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://127.0.0.1:{}/", listener.local_addr().unwrap().port());
    tokio::spawn(termchat_relay::serve(
        listener,
        None,
        Config {
            trust_proxy: false,
            trusted_proxies: Vec::new(),
            db: None,
            reports: None,
            limits: Limits::default(),
        },
    ));
    url
}

fn engine(dir: &Path, name: &str, url: &str) -> Box<Engine> {
    Engine::setup(
        &dir.join(name),
        &Setup {
            relay_url: url,
            onion_url: None,
            tor: false,
            nickname: name,
            password: PASSWORD,
        },
    )
    .unwrap()
}

async fn pump(e: &mut [Box<Engine>], done: impl Fn(&[Box<Engine>]) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(40);
    while !done(e) {
        assert!(Instant::now() < deadline, "timed out");
        let mut any = false;
        for x in e.iter_mut() {
            while let Ok(ev) = x.events.try_recv() {
                x.on_relay(ev);
                any = true;
            }
            x.tick();
            x.happened.clear();
        }
        if !any {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

async fn settle(e: &mut [Box<Engine>]) {
    let until = Instant::now() + Duration::from_millis(500);
    pump(e, |_| Instant::now() > until).await;
}

async fn befriend(e: &mut [Box<Engine>], a: usize, b: usize) {
    let invite = e[b].invite().unwrap();
    e[a].add(&invite, false).unwrap();
    pump(e, |e| {
        e[b].data.contacts.iter().any(|c| e[b].is_request(&c.key))
    })
    .await;
    let i = e[b]
        .data
        .contacts
        .iter()
        .position(|c| e[b].is_request(&c.key))
        .unwrap();
    e[b].accept(i);
    let (ka, kb) = (e[a].me(), e[b].me());
    pump(e, |e| {
        let rich = |x: &Engine, k| {
            x.index(&k)
                .is_some_and(|i| x.rich(i) && x.data.contacts[i].understands >= 12)
        };
        rich(&e[a], kb) && rich(&e[b], ka)
    })
    .await;
}

async fn invite(e: &mut [Box<Engine>], who: usize, invitee: usize) {
    let n = e[who].data.groups[0].members().len();
    let i = e[who].index(&e[invitee].me()).unwrap();
    e[who].invite_to_group(0, i).unwrap();
    pump(e, |e| e[invitee].data.group_invites.len() == 1).await;
    e[invitee].accept_group(0).unwrap();
    pump(e, |e| {
        e[who].data.groups[0].members().len() == n + 1
            && e[invitee].data.groups[0].members().len() == n + 1
    })
    .await;
}

async fn world(name: &str) -> (Vec<Box<Engine>>, PathBuf) {
    let url = start_relay().await;
    let dir =
        std::env::temp_dir().join(format!("termchat-moderators-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e: Vec<Box<Engine>> = ["alice", "bob", "carol"]
        .iter()
        .map(|n| engine(&dir, n, &url))
        .collect();
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    befriend(&mut e, BOB, ALICE).await;
    befriend(&mut e, CAROL, ALICE).await;
    e[ALICE].create_group("family").unwrap();
    pump(&mut e, |e| e[ALICE].data.groups[0].reader.is_some()).await;
    invite(&mut e, ALICE, BOB).await;
    invite(&mut e, ALICE, CAROL).await;
    (e, dir)
}

fn row_with_text(e: &Engine, text: &str) -> usize {
    e.data.groups[0]
        .messages
        .iter()
        .position(|m| m.text == text)
        .unwrap()
}

fn visible(e: &Engine, text: &str) -> bool {
    e.data.groups[0]
        .messages
        .iter()
        .any(|m| m.text == text && !m.deleted)
}

#[tokio::test]
async fn a_moderator_removes_an_ordinary_members_message_once() {
    let (mut e, _dir) = world("delete").await;
    let carol = e[CAROL].me();
    e[ALICE].make_moderator(0, &carol).unwrap();
    pump(&mut e, |e| {
        e.iter()
            .all(|x| x.data.groups[0].moderator_keys() == vec![carol])
    })
    .await;

    e[BOB].send_group(0, "ordinary words").unwrap();
    pump(&mut e, |e| visible(&e[CAROL], "ordinary words")).await;
    let row = row_with_text(&e[CAROL], "ordinary words");
    assert!(e[CAROL].can_mod_delete(0, row));
    e[CAROL].mod_delete_message(0, row).unwrap();
    pump(&mut e, |e| {
        e.iter().all(|x| {
            x.data.groups[0]
                .messages
                .iter()
                .any(|m| m.deleted && m.removed_by == Some(carol))
        })
    })
    .await;
    settle(&mut e).await;
    for x in &e {
        let rows: Vec<_> = x.data.groups[0]
            .modlog
            .iter()
            .filter(|row| matches!(row.event, ModLogEvent::MessageRemoved { .. }))
            .collect();
        assert_eq!(rows.len(), 1);
    }
}

#[tokio::test]
async fn a_non_moderator_cannot_remove_or_mute_and_admins_are_safe() {
    let (mut e, _dir) = world("rights").await;
    let carol = e[CAROL].me();
    e[ALICE].make_moderator(0, &carol).unwrap();
    pump(&mut e, |e| {
        e[BOB].data.groups[0].moderator_keys() == vec![carol]
    })
    .await;

    e[CAROL].send_group(0, "moderator words").unwrap();
    pump(&mut e, |e| visible(&e[BOB], "moderator words")).await;
    let row = row_with_text(&e[BOB], "moderator words");
    assert!(!e[BOB].can_mod_delete(0, row));
    assert_eq!(e[BOB].mod_delete_message(0, row), Err("not allowed".into()));
    let alice = e[ALICE].me();
    assert!(!e[CAROL].can_mute_member(0, &alice));
    assert_eq!(
        e[CAROL].mute_member(0, &alice, termchat_proto::MUTE_HOUR),
        Err("not allowed".into())
    );
}

#[tokio::test]
async fn a_mute_hides_new_content_and_unmute_lets_it_through() {
    let (mut e, _dir) = world("mute").await;
    let carol = e[CAROL].me();
    let bob = e[BOB].me();
    e[ALICE].make_moderator(0, &carol).unwrap();
    pump(&mut e, |e| {
        e[CAROL].data.groups[0].moderator_keys() == vec![carol]
    })
    .await;

    e[CAROL]
        .mute_member(0, &bob, termchat_proto::MUTE_HOUR)
        .unwrap();
    pump(&mut e, |e| {
        e.iter().all(|x| {
            x.data.groups[0]
                .mute_of(&bob)
                .and_then(|m| m.until)
                .is_some()
        })
    })
    .await;
    assert!(e[BOB].send_group(0, "while muted").is_err());

    // A copy already queued before the sender learned the mute is not shown
    // when it is first read during the term.
    e[BOB].data.groups[0].mutes.clear();
    e[BOB].send_group(0, "late while muted").unwrap();
    pump(&mut e, |e| {
        !visible(&e[ALICE], "late while muted") && !visible(&e[CAROL], "late while muted")
    })
    .await;
    settle(&mut e).await;
    assert!(!visible(&e[ALICE], "late while muted"));

    e[CAROL].unmute_member(0, &bob).unwrap();
    pump(&mut e, |e| {
        e.iter().all(|x| {
            x.data.groups[0]
                .mute_of(&bob)
                .is_some_and(|m| m.until.is_none())
        })
    })
    .await;
    e[BOB].send_group(0, "after unmute").unwrap();
    pump(&mut e, |e| visible(&e[ALICE], "after unmute")).await;
    assert!(visible(&e[CAROL], "after unmute"));
}

#[tokio::test]
async fn removing_a_moderator_from_the_group_ends_the_role() {
    let (mut e, _dir) = world("remove").await;
    let carol = e[CAROL].me();
    e[ALICE].make_moderator(0, &carol).unwrap();
    pump(&mut e, |e| {
        e[BOB].data.groups[0].moderator_keys() == vec![carol]
    })
    .await;
    e[ALICE].remove_from_group(0, &carol).unwrap();
    pump(&mut e, |e| {
        e[BOB].data.groups[0].members().len() == 2
            && e[BOB].data.groups[0].moderator_keys().is_empty()
    })
    .await;
    assert!(e[BOB].data.groups[0].modlog.iter().any(
        |row| matches!(row.event, ModLogEvent::ModeratorRemoved { member, .. } if member == carol)
    ));
}

#[tokio::test]
async fn a_held_edit_does_not_hold_back_a_muted_members_own_delete() {
    let (mut e, _dir) = world("held").await;
    let carol = e[CAROL].me();
    let bob = e[BOB].me();
    e[ALICE].make_moderator(0, &carol).unwrap();
    pump(&mut e, |e| {
        e[CAROL].data.groups[0].moderator_keys() == vec![carol]
    })
    .await;
    e[BOB].send_group(0, "to edit").unwrap();
    e[BOB].send_group(0, "to delete").unwrap();
    pump(&mut e, |e| {
        visible(&e[ALICE], "to edit") && visible(&e[ALICE], "to delete")
    })
    .await;

    e[CAROL]
        .mute_member(0, &bob, termchat_proto::MUTE_HOUR)
        .unwrap();
    pump(&mut e, |e| {
        e[BOB].data.groups[0]
            .mute_of(&bob)
            .is_some_and(|m| m.until.is_some())
    })
    .await;
    let row = row_with_text(&e[BOB], "to edit");
    e[BOB].edit_group_message(0, row, "edited").unwrap();
    let row = row_with_text(&e[BOB], "to delete");
    e[BOB].delete_group_message(0, row).unwrap();
    pump(&mut e, |e| !visible(&e[ALICE], "to delete")).await;
    settle(&mut e).await;
    assert!(visible(&e[ALICE], "to edit"));
    assert_eq!(e[BOB].data.groups[0].outbox.len(), 1);

    e[CAROL].unmute_member(0, &bob).unwrap();
    pump(&mut e, |e| visible(&e[ALICE], "edited")).await;
}
