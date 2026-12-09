//! Own status between engines through a real relay (ADR-068).
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only file

use std::path::Path;
use std::time::{Duration, Instant};

use termchat_core::proto::STATUS_LEVEL;
use termchat_engine::{Engine, Setup};
use termchat_relay::{Config, Limits, Rate};
use tokio::net::TcpListener;

const PASSWORD: &str = "correct horse battery staple violin";

async fn start_relay() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://127.0.0.1:{}/", listener.local_addr().unwrap().port());
    let config = Config {
        trust_proxy: false,
        trusted_proxies: Vec::new(),
        db: None,
        reports: None,
        limits: Limits {
            queues_per_ip: Rate::per(1000.0, 3600.0),
            ..Limits::default()
        },
    };
    tokio::spawn(termchat_relay::serve(listener, None, config));
    url
}

fn engine(dir: &Path, name: &str, url: &str) -> Box<Engine> {
    let setup = Setup {
        relay_url: url,
        onion_url: None,
        tor: false,
        nickname: name,
        password: PASSWORD,
    };
    let mut e = Engine::setup(&dir.join(name), &setup).unwrap();
    e.set_status_enabled(true);
    e
}

async fn pump(e: &mut [Box<Engine>], done: impl Fn(&[Box<Engine>]) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done(e) {
        assert!(Instant::now() < deadline, "timed out");
        for x in e.iter_mut() {
            while let Ok(ev) = x.events.try_recv() {
                x.on_relay(ev);
            }
            x.tick();
            x.happened.clear();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn settle(e: &mut [Box<Engine>], ms: u64) {
    let until = Instant::now() + Duration::from_millis(ms);
    pump(e, |_| Instant::now() > until).await;
}

/// `b` accepts `a`; both have heard each other's level.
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
        let knows = |x: &Engine, k| {
            x.index(&k).is_some_and(|i| {
                x.data.contacts[i].understands >= termchat_core::proto::UNDERSTANDS
            })
        };
        knows(&e[a], kb) && knows(&e[b], ka)
    })
    .await;
    // A level said twice must not undo `reads_status`.
    settle(e, 1000).await;
}

/// A peer's level said by hand, where no real exchange would say it:
/// before acceptance, or for an app older or newer than ours.
fn reads_status_at(e: &mut Engine, who: [u8; 32], level: u16) {
    let i = e.index(&who).unwrap();
    e.data.contacts[i].understands = level;
}

/// The random wait for `who` is over now.
fn hurry(e: &mut Engine, who: [u8; 32]) {
    let i = e.index(&who).unwrap();
    e.data.contacts[i].status_due = Some(0);
}

fn text_at(e: &Engine, who: [u8; 32]) -> Option<String> {
    let c = &e.data.contacts[e.index(&who)?];
    e.status_of(c).map(|w| w.text.clone().unwrap_or_default())
}

fn dir_for(label: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("termchat-status-{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[tokio::test(flavor = "multi_thread")]
async fn a_status_travels_waits_its_turn_and_resets() {
    let url = start_relay().await;
    let dir = dir_for("travel");
    let mut e = vec![engine(&dir, "alice", &url), engine(&dir, "bob", &url)];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;

    // A stranger's status is not kept: bob writes before alice accepts.
    let invite = e[1].invite().unwrap();
    e[0].add(&invite, false).unwrap();
    pump(&mut e, |e| {
        e[1].data.contacts.iter().any(|c| e[1].is_request(&c.key))
    })
    .await;
    let (alice, bob) = (e[0].me(), e[1].me());
    let i = e[1].index(&alice).unwrap();
    e[1].set_my_status(true, Some("stranger"), None).unwrap();
    // Alice has heard no level yet: acceptance is what starts the exchange.
    // Say it here so her side would send at all.
    reads_status_at(&mut e[0], bob, STATUS_LEVEL);
    e[0].set_my_status(true, Some("knock"), None).unwrap();
    hurry(&mut e[0], bob);
    pump(&mut e, |e| {
        let j = e[0].index(&bob).unwrap();
        e[0].data.contacts[j].status_sent.is_some()
    })
    .await;
    settle(&mut e, 500).await;
    assert!(
        e[1].data.contacts[i].status.is_none(),
        "a request writes none"
    );

    e[1].accept(i);
    pump(&mut e, |e| {
        let j = e[0].index(&bob).unwrap();
        e[0].data.contacts[j].understands >= termchat_core::proto::UNDERSTANDS
    })
    .await;
    settle(&mut e, 1000).await;

    // Five changes in a minute: one send with the last value.
    for text in ["one", "two", "three", "four", "five"] {
        e[0].set_my_status(true, Some(text), None).unwrap();
    }
    settle(&mut e, 300).await;
    let j = e[0].index(&bob).unwrap();
    // The knock went to bob already: the last one waits out the minute.
    let due = e[0].data.contacts[j].status_due.unwrap();
    assert!(due > termchat_engine::engine::now() + 30, "the gap holds");
    e[0].data.contacts[j].status_sent_at = 0;
    hurry(&mut e[0], bob);
    pump(&mut e, |e| text_at(&e[1], alice).as_deref() == Some("five")).await;
    let c = &e[1].data.contacts[e[1].index(&alice).unwrap()];
    assert!(e[1].status_of(c).unwrap().dnd);
    assert!(e[0].data.contacts[j].status_due.is_none());

    // A change rides with our next message, without the wait.
    e[0].data.contacts[j].status_sent_at = 0;
    e[0].set_my_status(false, Some("reading"), None).unwrap();
    e[0].send(j, "hello").unwrap();
    pump(&mut e, |e| {
        text_at(&e[1], alice).as_deref() == Some("reading")
    })
    .await;

    // The reset takes it away.
    e[0].data.contacts[j].status_sent_at = 0;
    e[0].clear_my_status().unwrap();
    hurry(&mut e[0], bob);
    pump(&mut e, |e| {
        let c = &e[1].data.contacts[e[1].index(&alice).unwrap()];
        c.status.as_ref().is_some_and(|w| w.is_reset())
    })
    .await;
    assert!(text_at(&e[1], alice).is_none());

    // Bob turns the setting off: what alice sends is not kept.
    e[1].set_status_enabled(false);
    e[0].data.contacts[j].status_sent_at = 0;
    e[0].set_my_status(true, None, None).unwrap();
    hurry(&mut e[0], bob);
    pump(&mut e, |e| {
        let j = e[0].index(&bob).unwrap();
        e[0].data.contacts[j].status_due.is_none()
    })
    .await;
    settle(&mut e, 500).await;
    assert!(
        e[1].data.contacts[e[1].index(&alice).unwrap()]
            .status
            .is_none()
    );
    // And bob, with it off, sends nothing.
    let k = e[1].index(&alice).unwrap();
    assert!(e[1].set_my_status(true, None, None).is_err());
    assert!(e[1].data.contacts[k].status_due.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn turning_it_off_clears_ours_and_a_new_contact_gets_it_late_older_none() {
    let url = start_relay().await;
    let dir = dir_for("contacts");
    let mut e = vec![
        engine(&dir, "alice", &url),
        engine(&dir, "bob", &url),
        engine(&dir, "carol", &url),
        engine(&dir, "dan", &url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    befriend(&mut e, 1, 0).await;
    befriend(&mut e, 2, 0).await;
    let (alice, bob, carol, dan) = (e[0].me(), e[1].me(), e[2].me(), e[3].me());
    // Carol's app as if it were older: the level here is what alice would
    // know of one. Hers was said in full during the befriending, so nothing
    // arriving later undoes this.
    reads_status_at(&mut e[0], carol, STATUS_LEVEL - 1);
    e[0].set_my_status(true, Some("away"), None).unwrap();
    hurry(&mut e[0], bob);
    pump(&mut e, |e| text_at(&e[1], alice).is_some()).await;

    // Carol is below the level: nothing goes to her.
    settle(&mut e, 300).await;
    let c = e[0].index(&carol).unwrap();
    assert!(e[0].data.contacts[c].status_due.is_none());
    assert!(e[0].data.contacts[c].status_sent.is_none());
    // Her app updates and says the new level: she gets the current one.
    reads_status_at(&mut e[0], carol, STATUS_LEVEL);
    settle(&mut e, 100).await;
    assert!(e[0].data.contacts[c].status_due.is_some());
    hurry(&mut e[0], carol);
    pump(&mut e, |e| text_at(&e[2], alice).as_deref() == Some("away")).await;

    // Dan is new, and his app reads statuses from the start: once the
    // request is accepted he is owed the current one, in its own time.
    befriend(&mut e, 3, 0).await;
    settle(&mut e, 100).await;
    let d = e[0].index(&dan).unwrap();
    assert!(e[0].data.contacts[d].status_due.is_some());
    assert!(e[0].data.contacts[d].status_sent.is_none());
    hurry(&mut e[0], dan);
    pump(&mut e, |e| text_at(&e[3], alice).as_deref() == Some("away")).await;

    // Off: the reset goes to all three, and ours is gone here.
    e[0].set_status_enabled(false);
    assert!(e[0].my_status().is_none());
    for who in [bob, carol, dan] {
        let i = e[0].index(&who).unwrap();
        e[0].data.contacts[i].status_sent_at = 0;
        hurry(&mut e[0], who);
    }
    pump(&mut e, |e| {
        text_at(&e[1], alice).is_none()
            && text_at(&e[2], alice).is_none()
            && text_at(&e[3], alice).is_none()
    })
    .await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn our_devices_share_one_status_and_the_later_write_wins() {
    let url = start_relay().await;
    let dir = dir_for("devices");
    let mut e = vec![
        engine(&dir, "alice", &url),
        engine(&dir, "new", &url),
        engine(&dir, "bob", &url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    befriend(&mut e, 0, 2).await;
    let code = e[1].link_code().unwrap();
    let at_phone = e[0].add_device(&code).unwrap();
    pump(&mut e, |e| e[1].pending_link().is_some()).await;
    let at_laptop = e[1].pending_link().unwrap();
    e[1].confirm_link(at_laptop);
    e[0].confirm_link(at_phone);
    pump(&mut e, |e| e[1].data.devices.is_some()).await;
    let (phone, laptop, bob) = (e[0].me(), e[1].me(), e[2].me());
    let alice = e[0].identity_key();
    pump(&mut e, |e| {
        e[1].index(&bob)
            .is_some_and(|i| e[1].data.contacts[i].theirs.is_some())
            && e[0]
                .index(&laptop)
                .is_some_and(|i| e[0].data.contacts[i].theirs.is_some())
            && e[1]
                .index(&phone)
                .is_some_and(|i| e[1].data.contacts[i].theirs.is_some())
    })
    .await;
    // The phone writes: the laptop shows it and is quiet too; bob hears the phone.
    e[0].set_my_status(true, Some("phone"), None).unwrap();
    hurry(&mut e[0], bob);
    pump(&mut e, |e| {
        e[1].my_status().and_then(|w| w.text.as_deref()) == Some("phone")
            && text_at(&e[2], alice).as_deref() == Some("phone")
    })
    .await;
    assert!(e[1].dnd());
    // The laptop does not send the phone's write to bob again.
    let i = e[1].index(&bob).unwrap();
    assert!(e[1].data.contacts[i].status_due.is_none());

    // The laptop writes later: a greater seq wins everywhere.
    e[1].set_my_status(false, Some("laptop"), None).unwrap();
    let won = e[1].data.status.as_ref().unwrap().key();
    assert!(won > e[0].data.status.as_ref().unwrap().key());
    hurry(&mut e[1], bob);
    pump(&mut e, |e| {
        e[0].my_status().and_then(|w| w.text.as_deref()) == Some("laptop")
            && text_at(&e[2], alice).as_deref() == Some("laptop")
    })
    .await;
    assert!(!e[0].dnd());
    let c = &e[2].data.contacts[e[2].index(&alice).unwrap()];
    assert_eq!(c.status.as_ref().unwrap().key(), won);
    // A stale write from the phone does not come back at bob.
    settle(&mut e, 300).await;
    assert_eq!(text_at(&e[2], alice).as_deref(), Some("laptop"));
    let _ = std::fs::remove_dir_all(&dir);
}
