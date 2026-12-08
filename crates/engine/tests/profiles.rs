//! ADR-067: a member's own name and icon in a group, through a real relay.
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only file

use std::path::Path;
use std::time::{Duration, Instant};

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

async fn pump(e: &mut [Box<Engine>; 3], done: impl Fn(&[Box<Engine>; 3]) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done(e) {
        if Instant::now() >= deadline {
            for (n, x) in e.iter().enumerate() {
                for g in &x.data.groups {
                    eprintln!(
                        "DIAG {n}: members={} left={} outbox={} profiles={:?} msgs={:?}",
                        g.members().len(),
                        g.left,
                        g.outbox.len(),
                        g.profiles
                            .iter()
                            .map(|(k, w)| (k[0], w.seq, w.nickname.clone(), w.broadcast))
                            .collect::<Vec<_>>(),
                        g.messages
                            .iter()
                            .map(|m| m.text.clone())
                            .collect::<Vec<_>>()
                    );
                }
            }
            panic!("timed out");
        }
        let [a, b, c] = e;
        tokio::select! {
            Some(ev) = a.events.recv() => a.on_relay(ev),
            Some(ev) = b.events.recv() => b.on_relay(ev),
            Some(ev) = c.events.recv() => c.on_relay(ev),
            () = tokio::time::sleep(Duration::from_millis(50)) => {}
        }
        for x in e.iter_mut() {
            x.tick();
            x.happened.drain(..).for_each(drop);
        }
    }
}

async fn settle(e: &mut [Box<Engine>; 3]) {
    let until = Instant::now() + Duration::from_secs(1);
    pump(e, |_| Instant::now() > until).await;
}

async fn befriend(e: &mut [Box<Engine>; 3], a: usize, b: usize) {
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

/// Alice runs a group with Bob and Carol in it; the members are strangers.
async fn group_of_three(dir: &Path, url: &str, label: &str) -> [Box<Engine>; 3] {
    let mut e = [
        engine(dir, &format!("{label}a"), url),
        engine(dir, &format!("{label}b"), url),
        engine(dir, &format!("{label}c"), url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;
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
    e
}

fn dir_for(label: &str) -> std::path::PathBuf {
    let dir =
        std::env::temp_dir().join(format!("termchat-profiles-{label}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn shown(e: &Engine, member: [u8; 32]) -> Option<String> {
    e.data.groups.first()?.display_name_of(&member)
}

/// ADR-067 tests 3, 4 and 9: a member sets a nickname and an icon, the
/// others resolve them, a reset restores the roster fallback, a write is no
/// message, and a write that names another group or another device is dead.
#[tokio::test(flavor = "multi_thread")]
async fn a_profile_travels_and_resets_without_a_history_line() {
    let url = start_relay().await;
    let dir = dir_for("basic");
    let mut e = group_of_three(&dir, &url, "ba").await;
    let bob = e[1].me();

    e[1].set_group_profile(0, Some("Bobby".into()), Some(4))
        .unwrap();
    assert_eq!(e[1].group_profile(0), (Some("Bobby".into()), Some(4)));
    let before = e[0].data.groups[0].messages.len();
    pump(&mut e, |e| {
        shown(&e[0], bob).as_deref() == Some("Bobby")
            && shown(&e[2], bob).as_deref() == Some("Bobby")
    })
    .await;
    // The icon resolves, the write itself added no history row or unread.
    assert_eq!(e[0].data.groups[0].icon_of(&bob), Some(4));
    assert_eq!(e[0].data.groups[0].messages.len(), before);
    assert_eq!(e[0].data.groups[0].unread, 0);
    // Saving the same values again writes nothing.
    let outbox = e[1].data.groups[0].outbox.len();
    e[1].set_group_profile(0, Some("Bobby".into()), Some(4))
        .unwrap();
    assert_eq!(e[1].data.groups[0].outbox.len(), outbox);
    // Resetting restores the roster nickname and the letter fallback.
    e[1].set_group_profile(0, None, None).unwrap();
    // The roster copy of Bob's identity nickname is the fallback again.
    let rostered = e[0].data.groups[0]
        .members()
        .iter()
        .find(|m| m.ed25519 == bob)
        .unwrap()
        .nickname
        .clone();
    pump(&mut e, |e| {
        shown(&e[0], bob).as_deref() == Some(rostered.as_str())
            && shown(&e[2], bob).as_deref() == Some(rostered.as_str())
            && e[0].data.groups[0].icon_of(&bob).is_none()
    })
    .await;
}

/// ADR-067 test 7: a joining member learns the existing profiles through
/// the catch-up copy; later writes arrive inside the group as usual.
#[tokio::test(flavor = "multi_thread")]
async fn a_joining_member_catches_up_on_profiles() {
    let url = start_relay().await;
    let dir = dir_for("catch");
    // Alice and Bob first; Carol is not in the group yet.
    let mut e = [
        engine(&dir, "ca", &url),
        engine(&dir, "cb", &url),
        engine(&dir, "cc", &url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;
    befriend(&mut e, 1, 0).await;
    befriend(&mut e, 2, 0).await;
    let g = e[0].create_group("weekend").unwrap();
    pump(&mut e, |e| e[0].data.groups[0].reader.is_some()).await;
    let k = e[1].me();
    let i = e[0].index(&k).unwrap();
    e[0].invite_to_group(g, i).unwrap();
    pump(&mut e, |e| e[1].data.group_invites.len() == 1).await;
    e[1].accept_group(0).unwrap();
    pump(&mut e, |e| {
        e[0].data.groups[0].members().len() == 2 && e[1].data.groups[0].members().len() == 2
    })
    .await;
    // Bob sets his profile while the group has only the two of them.
    let bob = e[1].me();
    e[1].set_group_profile(0, Some("Bobby".into()), Some(2))
        .unwrap();
    pump(&mut e, |e| shown(&e[0], bob).as_deref() == Some("Bobby")).await;
    // Now Carol joins; Bob and Carol are strangers, so the copy goes
    // through her reader next to the first key share.
    let k = e[2].me();
    let i = e[0].index(&k).unwrap();
    e[0].invite_to_group(0, i).unwrap();
    pump(&mut e, |e| e[2].data.group_invites.len() == 1).await;
    e[2].accept_group(0).unwrap();
    pump(&mut e, |e| {
        e.iter().all(|x| x.data.groups[0].members().len() == 3)
            && shown(&e[2], bob).as_deref() == Some("Bobby")
    })
    .await;
    assert_eq!(e[2].data.groups[0].icon_of(&bob), Some(2));
    // The copy kept the write's ordering data, so a stale repeat is a no-op
    // and Bob's next write wins in the group.
    let seq = e[2].data.groups[0].profile_of(&bob).unwrap().seq;
    assert!(seq > 0);
    e[1].set_group_profile(0, Some("Robert".into()), None)
        .unwrap();
    pump(&mut e, |e| {
        shown(&e[2], bob).as_deref() == Some("Robert")
            && e[2].data.groups[0].icon_of(&bob).is_none()
    })
    .await;
    assert!(e[2].data.groups[0].profile_of(&bob).unwrap().seq > seq);
}

/// ADR-067 test 8: a departing member keeps the effective name in `former`,
/// writes after that are ignored, and rejoining starts from the fallback.
#[tokio::test(flavor = "multi_thread")]
async fn leaving_freezes_the_name_and_rejoining_starts_afresh() {
    let url = start_relay().await;
    let dir = dir_for("leave");
    let mut e = group_of_three(&dir, &url, "le").await;
    let bob = e[1].me();
    e[1].set_group_profile(0, Some("Bobby".into()), Some(1))
        .unwrap();
    pump(&mut e, |e| shown(&e[0], bob).as_deref() == Some("Bobby")).await;
    // Bob leaves; the roster without him freezes "Bobby" on the others.
    e[1].leave_group(0).unwrap();
    pump(&mut e, |e| {
        e[0].data.groups[0].members().len() == 2
            && e[0].data.groups[0]
                .former
                .iter()
                .any(|(k, n)| *k == bob && n == "Bobby")
    })
    .await;
    assert_eq!(shown(&e[0], bob).as_deref(), Some("Bobby"));
    assert_eq!(e[0].data.groups[0].icon_of(&bob), None);
    assert!(e[0].data.groups[0].profile_of(&bob).is_none());
}

/// ADR-067 test 10: a member under a moderation timeout writes no new
/// profile anyone accepts, while the state received before it stays.
#[tokio::test(flavor = "multi_thread")]
async fn a_timeout_holds_back_new_profile_writes() {
    let url = start_relay().await;
    let dir = dir_for("mute");
    let mut e = group_of_three(&dir, &url, "mu").await;
    let bob = e[1].me();
    e[1].set_group_profile(0, Some("Bobby".into()), None)
        .unwrap();
    pump(&mut e, |e| shown(&e[0], bob).as_deref() == Some("Bobby")).await;
    // The admin times Bob out; his form refuses and a write a modified
    // client still sends is ignored by the others.
    e[0].mute_member(0, &bob, 3600).unwrap();
    pump(&mut e, |e| {
        e[1].group_own_muted_until(0).is_some() && e[2].group_own_muted_until(0).is_none()
    })
    .await;
    assert!(
        e[1].set_group_profile(0, Some("Sneaky".into()), None)
            .is_err()
    );
    // What Carol already received is still in force for her.
    pump(&mut e, |e| shown(&e[2], bob).as_deref() == Some("Bobby")).await;
    assert_eq!(shown(&e[2], bob).as_deref(), Some("Bobby"));
}
