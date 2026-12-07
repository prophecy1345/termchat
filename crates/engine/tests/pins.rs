//! ADR-064: a pinned message travels in a chat and in a group through a real
//! relay; a member who is not the main admin pins nothing, and a pin dated
//! too far ahead is dropped.
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only file

use std::path::Path;
use std::time::{Duration, Instant};

use termchat_core::proto::{Body, Ref};
use termchat_engine::data::ModLogEvent;
use termchat_engine::engine::now;
use termchat_engine::{Engine, Setup};
use termchat_relay::{Config, Limits};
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
        limits: Limits::default(),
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
    Engine::setup(&dir.join(name), &setup).unwrap()
}

async fn pump(e: &mut [Box<Engine>], done: impl Fn(&[Box<Engine>]) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done(e) {
        assert!(Instant::now() < deadline, "timed out");
        let mut any = false;
        for x in e.iter_mut() {
            while let Ok(ev) = x.events.try_recv() {
                x.on_relay(ev);
                any = true;
            }
            x.tick();
        }
        if !any {
            tokio::time::sleep(Duration::from_millis(20)).await;
        } else {
            tokio::task::yield_now().await;
        }
    }
}

async fn settle(e: &mut [Box<Engine>], ms: u64) {
    let until = Instant::now() + Duration::from_millis(ms);
    pump(e, |_| Instant::now() > until).await;
}

/// `a` adds `b`'s invite and `b` accepts: contacts who read pins.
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
                .is_some_and(|i| x.rich(i) && x.data.contacts[i].understands >= 2)
        };
        rich(&e[a], kb) && rich(&e[b], ka)
    })
    .await;
}

/// Chat index of the only person contact, and the row of `text` in it.
fn at(e: &Engine, text: &str) -> usize {
    e.data
        .contacts
        .iter()
        .flat_map(|c| c.messages.iter())
        .position(|m| m.text == text)
        .unwrap_or_else(|| panic!("no {text:?}"))
}

fn person(e: &Engine) -> usize {
    e.data.contacts.iter().position(|c| !c.notes).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pin_travels_in_a_chat_and_reaches_our_other_device() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-pins-chat-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // Alice's phone and laptop, and bob.
    let mut e = vec![
        engine(&dir, "alice", &url),
        engine(&dir, "laptop", &url),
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
    let bob_key = e[2].me();
    pump(&mut e, |e| {
        e[1].data.devices.is_some()
            && e[1]
                .index(&bob_key)
                .is_some_and(|i| e[1].data.contacts[i].theirs.is_some())
    })
    .await;
    settle(&mut e, 500).await;

    // Bob writes; alice pins it on her phone.
    let b = person(&e[2]);
    e[2].send(b, "pin me").unwrap();
    pump(&mut e, |e| {
        e[0].data.contacts[person(&e[0])]
            .messages
            .iter()
            .any(|m| m.text == "pin me")
    })
    .await;
    let a = person(&e[0]);
    let row = at(&e[0], "pin me");
    e[0].pin_message(a, row).unwrap();

    // Bob sees the pin, resolving to his own message; the laptop's copy too.
    pump(&mut e, |e| {
        let bob_sees = e[2].pin_view(person(&e[2])).is_some();
        let laptop = person(&e[1]);
        e[1].data.contacts[laptop].theirs.is_some() && bob_sees && e[1].has_pin(laptop)
    })
    .await;
    let key = e[2].pin_view(person(&e[2])).unwrap();
    let b = person(&e[2]);
    let target = &e[2].data.contacts[b].messages[at(&e[2], "pin me")];
    assert_eq!(key.id, target.id);
    assert!(target.mine, "on bob it is his own message");
    assert!(
        e[2].data.contacts[b]
            .messages
            .iter()
            .any(|m| m.text.ends_with("pinned a message")),
        "the quiet line"
    );

    // Bob unpins: both sides keep no target, the register stays.
    let b = person(&e[2]);
    e[2].unpin(b).unwrap();
    pump(&mut e, |e| {
        !e[0].has_pin(person(&e[0])) && !e[1].has_pin(person(&e[1]))
    })
    .await;
    assert!(!e[2].has_pin(person(&e[2])));
    assert!(
        e[2].data.contacts[person(&e[2])].pin.is_some(),
        "the register stays"
    );
    assert!(
        e[0].data.contacts[person(&e[0])]
            .messages
            .iter()
            .any(|m| m.text.ends_with("unpinned the message"))
    );

    // A pin dated more than a day ahead is dropped; a day minus an hour is not.
    let id = e[2].data.contacts[person(&e[2])]
        .messages
        .iter()
        .find(|m| m.text == "pin me")
        .and_then(|m| m.id)
        .unwrap();
    // A minute of margin: the receiver's clock moves on while the pin travels.
    for (ahead, applied) in [(24 * 3600 + 60, false), (23 * 3600, true)] {
        let a = person(&e[0]);
        e[0].data.contacts[a].outbox.push(Body::Pin {
            target: Some(Ref { id, theirs: true }),
            author: None,
            at: now() + ahead,
        });
        e[0].send(a, "flush").unwrap();
        pump(&mut e, |e| {
            e[2].data.contacts[person(&e[2])]
                .messages
                .iter()
                .any(|m| m.text == "flush")
        })
        .await;
        settle(&mut e, 400).await;
        let b = person(&e[2]);
        assert_eq!(e[2].has_pin(b), applied, "ahead by {ahead}");
        e[2].data.contacts[b].messages.retain(|m| m.text != "flush");
        if applied {
            e[2].unpin(b).unwrap();
            pump(&mut e, |e| !e[0].has_pin(person(&e[0]))).await;
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_main_admin_pins_for_the_whole_group_and_members_cannot() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-pins-group-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = [
        engine(&dir, "alice", &url),
        engine(&dir, "bob", &url),
        engine(&dir, "carol", &url),
    ]
    .into_iter()
    .collect::<Vec<_>>();
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e, 500).await;
    befriend(&mut e, 1, 0).await;
    befriend(&mut e, 2, 0).await;

    let g = e[0].create_group("weekend").unwrap();
    pump(&mut e, |e| e[0].data.groups[0].reader.is_some()).await;
    for who in [1, 2] {
        let k = e[who].me();
        let i = e[0].index(&k).unwrap();
        e[0].invite_to_group(g, i).unwrap();
    }
    pump(&mut e, |e| {
        e[1].data.group_invites.len() == 1 && e[2].data.group_invites.len() == 1
    })
    .await;
    e[1].accept_group(0).unwrap();
    e[2].accept_group(0).unwrap();
    pump(&mut e, |e| {
        e.iter().all(|x| {
            x.data
                .groups
                .first()
                .is_some_and(|g| g.members().len() == 3)
        })
    })
    .await;

    // Bob writes; alice, the main admin, pins it.
    e[1].send_group(0, "pin me too").unwrap();
    pump(&mut e, |e| {
        e[0].data.groups[0]
            .messages
            .iter()
            .any(|m| m.text == "pin me too")
    })
    .await;
    let row = e[0].data.groups[0]
        .messages
        .iter()
        .position(|m| m.text == "pin me too")
        .unwrap();
    e[0].pin_group_message(0, row).unwrap();
    // Bob is not the main admin: the API refuses him.
    assert!(e[1].pin_group_message(0, 0).is_err());
    assert!(!e[1].can_pin_group(0));

    pump(&mut e, |e| e.iter().all(|x| x.group_pin_view(0).is_some())).await;
    let bob = e[1].me();
    let keys: Vec<_> = e.iter().map(|x| x.group_pin_view(0).unwrap()).collect();
    assert!(
        keys.windows(2).all(|w| w[0].id == w[1].id),
        "one target id for all: {keys:?}"
    );
    for who in [1, 2] {
        assert!(
            e[who].data.groups[0]
                .messages
                .iter()
                .any(|m| m.text.ends_with("pinned a message")),
            "the quiet line for {who}"
        );
    }
    for (n, x) in e.iter().enumerate() {
        let rows: Vec<_> = x.data.groups[0]
            .modlog
            .iter()
            .filter(|row| {
                matches!(
                    row.event,
                    ModLogEvent::MessagePinned { by, target, .. }
                        if by == e[0].me() && target.1 == bob
                )
            })
            .collect();
        assert_eq!(rows.len(), 1, "one verified pin row for {n}");
    }

    // Bob forges a wire pin as a member: everyone drops it, nothing changes.
    let id = e[1].data.groups[0]
        .messages
        .iter()
        .find(|m| m.text == "pin me too")
        .and_then(|m| m.id)
        .unwrap();
    let before: Vec<_> = e.iter().map(|x| x.group_pin_view(0).unwrap().id).collect();
    e[1].data.groups[0].outbox.push(Body::Pin {
        target: Some(Ref { id, theirs: false }),
        author: Some(bob),
        at: now() + 100,
    });
    e[1].send_group(0, "flush it").unwrap();
    pump(&mut e, |e| {
        e[0].data.groups[0]
            .messages
            .iter()
            .any(|m| m.text == "flush it")
            && e[2].data.groups[0]
                .messages
                .iter()
                .any(|m| m.text == "flush it")
    })
    .await;
    settle(&mut e, 500).await;
    for (n, x) in e.iter().enumerate() {
        assert_eq!(
            x.group_pin_view(0).unwrap().id,
            before[n],
            "a member's pin changes nothing for {n}"
        );
        assert!(
            !x.data.groups[0]
                .messages
                .iter()
                .any(|m| m.text.ends_with("bob pinned a message"))
        );
        assert_eq!(
            x.data.groups[0]
                .modlog
                .iter()
                .filter(|row| matches!(row.event, ModLogEvent::MessagePinned { .. }))
                .count(),
            1,
            "a forged pin adds no row for {n}"
        );
    }

    // A group pin dated more than a day ahead is dropped as well.
    let admin = e[0].me();
    e[0].data.groups[0].outbox.push(Body::Pin {
        target: Some(Ref { id, theirs: false }),
        author: Some(admin),
        // A minute past the bound: a second ticking in transit must not
        // bring it back inside (the bound is a strict `>`).
        at: now() + 24 * 3600 + 60,
    });
    e[0].send_group(0, "flush two").unwrap();
    pump(&mut e, |e| {
        e[1].data.groups[0]
            .messages
            .iter()
            .any(|m| m.text == "flush two")
    })
    .await;
    settle(&mut e, 500).await;
    assert_eq!(
        e[1].group_pin_view(0).unwrap().id,
        before[1],
        "future pin dropped"
    );

    // Alice unpins: the bar goes everywhere.
    e[0].unpin_group(0).unwrap();
    let alice = e[0].me();
    let unpins = move |x: &Engine| {
        x.data.groups[0]
            .modlog
            .iter()
            .filter(
                |row| matches!(row.event, ModLogEvent::MessageUnpinned { by, .. } if by == alice),
            )
            .count()
    };
    // Alice logs her own unpin only once its echo comes back (ADR-065).
    pump(&mut e, |e| {
        e.iter().all(|x| !x.group_has_pin(0) && unpins(x) > 0)
    })
    .await;
    assert!(
        e[1].data.groups[0]
            .messages
            .iter()
            .any(|m| m.text.ends_with("unpinned the message"))
    );
    for (n, x) in e.iter().enumerate() {
        assert_eq!(unpins(x), 1, "one verified unpin row for {n}");
    }

    // A pin made while the disk refuses writes stays queued and reaches the
    // others once writes work again (audit 2026-12-07, finding 3).
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |m| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(m)).unwrap();
        mode(0o555);
        e[0].pin_group_message(0, row).unwrap();
        let queued = e[0].data.groups[0]
            .outbox
            .iter()
            .any(|b| matches!(b, Body::Pin { .. }));
        mode(0o755);
        assert!(queued, "an unsaved pin stays queued");
        e[0].send_group(0, "disk is back").unwrap();
        pump(&mut e, |e| e.iter().all(|x| x.group_has_pin(0))).await;
    }

    // A pin and an unpin before either echo comes back: alice logs both, the
    // unpin with its target, as the others do (audit 2026-12-07, finding 5).
    e[0].pin_group_message(0, row).unwrap();
    e[0].unpin_group(0).unwrap();
    pump(&mut e, |e| e.iter().all(|x| unpins(x) == 2)).await;
    let pins = |x: &Engine| {
        x.data.groups[0]
            .modlog
            .iter()
            .filter(|row| matches!(row.event, ModLogEvent::MessagePinned { .. }))
            .count()
    };
    for (n, x) in e.iter().enumerate() {
        assert_eq!(pins(x), pins(&e[1]), "the same pins for {n}");
        let last = x.data.groups[0]
            .modlog
            .iter()
            .rev()
            .find_map(|row| match row.event {
                ModLogEvent::MessageUnpinned { target, .. } => Some(target),
                _ => None,
            })
            .unwrap();
        assert_eq!(
            last.map(|t| t.1),
            Some(bob),
            "the unpin names its target for {n}"
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
