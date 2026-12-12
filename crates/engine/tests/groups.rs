//! A small private group of three through a real relay (ADR-027): the admin
//! knows both members, the members do not know each other.
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only file

use std::path::Path;
use std::time::{Duration, Instant};

use termchat_engine::data::{ModLogEvent, Status};
use termchat_engine::engine::{GroupFeed, Unlocked};
use termchat_engine::{Engine, Setup};
use termchat_relay::{Config, Limits};
use tokio::net::TcpListener;

const PASSWORD: &str = "correct horse battery staple violin";
const GROUP_APPROVAL: &str = "yes 0123456789abcdef";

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
    let mut log: Vec<String> = Vec::new();
    while !done(e) {
        if Instant::now() >= deadline {
            for (n, x) in e.iter().enumerate() {
                for g in &x.data.groups {
                    eprintln!(
                        "DIAG {n}: members={} invited={} asking={} moving={} left={} reader={} msgs={:?}",
                        g.members().len(),
                        g.invited.len(),
                        g.asking.len(),
                        g.moving.is_some(),
                        g.left,
                        g.reader.is_some(),
                        g.messages
                            .iter()
                            .map(|m| m.text.clone())
                            .collect::<Vec<_>>()
                    );
                }
                eprintln!("DIAG {n}: invites={}", x.data.group_invites.len());
            }
            for l in &log {
                eprintln!("LOG {l}");
            }
            panic!("timed out");
        }
        let [a, b, c] = e;
        tokio::select! {
            Some(ev) = a.events.recv() => a.on_relay_observing_direct_text(ev, &mut |_, text| {
                assert_ne!(text, GROUP_APPROVAL, "group messages cannot be direct approvals");
            }),
            Some(ev) = b.events.recv() => b.on_relay(ev),
            Some(ev) = c.events.recv() => c.on_relay(ev),
            () = tokio::time::sleep(Duration::from_millis(50)) => {}
        }
        for (n, x) in e.iter_mut().enumerate() {
            x.tick();
            for h in x.happened.drain(..) {
                log.push(format!("{n}: {h:?}"));
            }
        }
    }
}

async fn settle(e: &mut [Box<Engine>; 3]) {
    let until = Instant::now() + Duration::from_secs(1);
    pump(e, |_| Instant::now() > until).await;
}

/// `a` adds `b`'s invite and `b` accepts: contacts who read groups.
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

fn said(e: &Engine, g: usize, text: &str) -> bool {
    e.data
        .groups
        .get(g)
        .is_some_and(|g| g.messages.iter().any(|m| m.text == text))
}

#[tokio::test(flavor = "multi_thread")]
async fn three_people_talk_in_a_group_and_strangers_read_each_other() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-groups-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = [
        engine(&dir, "alice", &url),
        engine(&dir, "bob", &url),
        engine(&dir, "carol", &url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;
    // Alice knows Bob and Carol; Bob and Carol do not know each other.
    befriend(&mut e, 1, 0).await;
    befriend(&mut e, 2, 0).await;
    assert!(e[1].index(&e[2].me()).is_none());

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
    let (admin, bob, carol) = (e[0].me(), e[1].me(), e[2].me());
    let added = |x: &Engine, member| {
        x.data.groups.first().map_or(0, |g| {
            g.modlog
                .iter()
                .filter(|row| {
                    matches!(
                        row.event,
                        ModLogEvent::Added { by: Some(by), member: m, .. }
                            if by == admin && m == member
                    )
                })
                .count()
        })
    };
    // ADR-065: the admin logs its own adds only once the roster echoes back,
    // after its local roster already counts three.
    pump(&mut e, |e| {
        e.iter().all(|x| {
            x.data
                .groups
                .first()
                .is_some_and(|g| g.members().len() == 3)
        }) && added(&e[0], bob) == 1
            && added(&e[0], carol) == 1
            && added(&e[1], carol) == 1
    })
    .await;
    assert_eq!(e[1].data.groups[0].name(), "weekend");
    assert_eq!(added(&e[0], e[1].me()), 1, "bob's add exactly once");
    assert_eq!(added(&e[0], e[2].me()), 1, "carol's add exactly once");
    assert_eq!(added(&e[1], e[2].me()), 1, "bob saw carol join");
    assert_eq!(added(&e[2], e[2].me()), 0, "a join itself starts no row");

    e[0].send_group(0, "hi both").unwrap();
    e[1].send_group(0, GROUP_APPROVAL).unwrap();
    e[2].send_group(0, "hi from carol").unwrap();
    pump(&mut e, |e| {
        said(&e[0], 0, GROUP_APPROVAL)
            && said(&e[0], 0, "hi from carol")
            && said(&e[1], 0, "hi both")
            && said(&e[1], 0, "hi from carol")
            && said(&e[2], 0, "hi both")
            && said(&e[2], 0, GROUP_APPROVAL)
    })
    .await;
    // ADR-030: nothing withheld, so no gap shows.
    for x in e.iter() {
        assert_eq!(x.data.groups[0].missed, 0, "a false gap");
    }
    // Each message names its author; ours are ours.
    let at_bob = &e[1].data.groups[0].messages;
    let carols = at_bob.iter().find(|m| m.text == "hi from carol").unwrap();
    assert_eq!(carols.author, Some(e[2].me()));
    assert!(
        at_bob
            .iter()
            .filter(|m| m.mine)
            .all(|m| m.text == GROUP_APPROVAL)
    );

    // Answers, reactions, edits and deletes, as in a chat; a member changes
    // only their own messages.
    let at = |e: &Engine, text: &str| {
        e.data.groups[0]
            .messages
            .iter()
            .position(|m| m.text == text)
            .unwrap()
    };
    let m = at(&e[1], "hi from carol");
    e[1].reply_group(0, m, "welcome, carol").unwrap();
    e[0].react_group(0, at(&e[0], "hi from carol"), Some(1))
        .unwrap();
    assert!(
        e[1].edit_group_message(0, at(&e[1], "hi from carol"), "mine now")
            .is_err()
    );
    pump(&mut e, |e| {
        let g = &e[2].data.groups[0];
        let carols = g
            .messages
            .iter()
            .find(|m| m.text == "hi from carol")
            .and_then(|m| m.id);
        said(&e[2], 0, "welcome, carol") && carols.is_some_and(|id| g.reactions_to(id).count() == 1)
    })
    .await;
    let g = &e[2].data.groups[0];
    let answer = g
        .messages
        .iter()
        .find(|m| m.text == "welcome, carol")
        .unwrap();
    let carols = g
        .messages
        .iter()
        .find(|m| m.text == "hi from carol")
        .unwrap();
    assert_eq!(answer.reply_to.map(|r| r.id), carols.id);
    e[2].edit_group_message(0, at(&e[2], "hi from carol"), "hi from carol!")
        .unwrap();
    pump(&mut e, |e| {
        said(&e[0], 0, "hi from carol!") && said(&e[1], 0, "hi from carol!")
    })
    .await;
    let (edited, _) = e[1].take_group_texts(0, usize::MAX).unwrap();
    assert!(edited.iter().any(|m| m.text == "hi from carol!"));
    assert!(edited.iter().all(|m| m.text != "hi from carol"));
    e[2].delete_group_message(0, at(&e[2], "hi from carol!"))
        .unwrap();
    pump(&mut e, |e| {
        e[..2].iter().all(|x| {
            x.data.groups[0]
                .messages
                .iter()
                .any(|m| m.deleted && m.author == Some(e[2].me()))
        })
    })
    .await;
    assert!(
        e[0].data.groups[0].reactions.is_empty(),
        "reactions go with the message"
    );
    let (texts, _) = e[0].take_group_texts(0, usize::MAX).unwrap();
    assert!(texts.iter().all(|m| !m.text.starts_with("hi from carol")));

    // Alice removes Carol: the group moves, Carol hears so and reads nothing more.
    let carol = e[2].me();
    let gid = e[0].data.groups[0].id;
    let old_key = e[0].core().group_key(&gid).unwrap();
    e[0].remove_from_group(0, &carol).unwrap();
    let queued = e[0].send_group_text(0, "wait for the new queue").unwrap();
    assert!(
        e[0].data.groups[0]
            .messages
            .iter()
            .any(|m| m.id == Some(queued) && m.status == termchat_engine::data::Status::Queued)
    );
    assert_eq!(&*e[0].core().group_key(&gid).unwrap(), &*old_key);
    pump(&mut e, |e| {
        e[2].data.groups[0].left
            && e[0].data.groups[0].members().len() == 2
            && e[1].data.groups[0].members().len() == 2
    })
    .await;
    assert_ne!(&*e[0].core().group_key(&gid).unwrap(), &*old_key);
    for x in [&e[0], &e[1]] {
        assert_eq!(
            x.data.groups[0]
                .modlog
                .iter()
                .filter(|row| {
                    matches!(
                        row.event,
                        ModLogEvent::Removed { by: Some(by), member, roster: Some(_), .. }
                            if by == e[0].me() && member == carol
                    )
                })
                .count(),
            1,
            "carol's removal exactly once"
        );
    }
    assert!(
        e[2].data.groups[0].modlog.iter().any(|row| {
            matches!(
                row.event,
                ModLogEvent::Removed { by: Some(by), member, roster: None }
                    if by == e[0].me() && member == carol
            )
        }),
        "the removed member keeps the direct notice"
    );
    pump(&mut e, |e| {
        e[0].group_text_accepted(&gid, queued).unwrap().is_some()
            && said(&e[1], 0, "wait for the new queue")
    })
    .await;
    assert!(!said(&e[2], 0, "wait for the new queue"));
    e[1].send_group(0, "just us now").unwrap();
    pump(&mut e, |e| said(&e[0], 0, "just us now")).await;
    settle(&mut e).await;
    assert!(!said(&e[2], 0, "just us now"));

    // Bob leaves; Alice is told, and her next message no longer reaches him.
    assert!(
        !e[1].data.groups[0].modlog.is_empty(),
        "bob has rows before choosing to leave"
    );
    e[1].leave_group(0).unwrap();
    assert!(
        e[1].data.groups[0].modlog.is_empty(),
        "a voluntary leave erases the local log"
    );
    assert!(e[1].take_group_texts(0, usize::MAX).is_err());
    pump(&mut e, |e| said(&e[0], 0, "bob left the group")).await;
    assert_eq!(
        e[0].data.groups[0]
            .modlog
            .iter()
            .filter(|row| matches!(row.event, ModLogEvent::Left { member, roster: None } if member == e[1].me()))
            .count(),
        1,
        "bob's goodbye exactly once"
    );
    pump(&mut e, |e| e[0].data.groups[0].members().len() == 1).await;
    assert_eq!(
        e[0].data.groups[0]
            .modlog
            .iter()
            .filter(|row| {
                matches!(
                    row.event,
                    ModLogEvent::Removed { by: Some(by), member, roster: Some(_), .. }
                        if by == e[0].me() && member == e[1].me()
                )
            })
            .count(),
        1,
        "the later roster cleanup is a separate factual row"
    );
    e[0].send_group(0, "anyone?").unwrap();
    settle(&mut e).await;
    assert!(!said(&e[1], 0, "anyone?"));
    e[0].clear_group_history(0).unwrap();
    assert!(
        e[0].data.groups[0].modlog.is_empty(),
        "clear history clears the moderation log"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_admins_timer_holds_for_all_and_a_pending_invite_survives_a_move() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-groups2-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = [
        engine(&dir, "alice", &url),
        engine(&dir, "bob", &url),
        engine(&dir, "carol", &url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;
    befriend(&mut e, 1, 0).await;
    befriend(&mut e, 2, 0).await;
    let g = e[0].create_group("team").unwrap();
    pump(&mut e, |e| e[0].data.groups[0].reader.is_some()).await;
    for who in [1, 2] {
        let i = e[0].index(&e[who].me()).unwrap();
        e[0].invite_to_group(g, i).unwrap();
    }
    pump(&mut e, |e| {
        e[1].data.group_invites.len() == 1 && e[2].data.group_invites.len() == 1
    })
    .await;
    // Bob joins; Carol waits. Then Bob is removed: the group moves, and
    // Carol's invite is made again for the new queue.
    e[1].accept_group(0).unwrap();
    pump(&mut e, |e| e[0].data.groups[0].members().len() == 2).await;
    let bob = e[1].me();
    e[0].remove_from_group(0, &bob).unwrap();
    pump(&mut e, |e| {
        e[1].data.groups[0].left && e[0].data.groups[0].moving.is_none()
    })
    .await;
    pump(&mut e, |e| {
        e[2].data.group_invites.len() == 1 && e[0].data.groups[0].invited.len() == 1
    })
    .await;
    e[2].accept_group(0).unwrap();
    pump(&mut e, |e| {
        e[2].data
            .groups
            .first()
            .is_some_and(|g| g.members().len() == 2)
            && e[0].data.groups[0].members().len() == 2
    })
    .await;

    // The admin's timer reaches the member and holds for what they send.
    // ADR-042, section 6: once the admin's last roster is back from the queue.
    pump(&mut e, |e| e[0].data.groups[0].unconfirmed.is_none()).await;
    e[0].set_group_timer(0, Some(3600)).unwrap();
    pump(&mut e, |e| e[2].data.groups[0].timer() == Some(3600)).await;
    assert!(
        e[2].set_group_timer(0, None).is_err(),
        "only the admin sets it"
    );
    e[2].send_group(0, "for an hour").unwrap();
    pump(&mut e, |e| said(&e[0], 0, "for an hour")).await;
    let m = e[0].data.groups[0]
        .messages
        .iter()
        .find(|m| m.text == "for an hour")
        .unwrap();
    assert!(m.expires_at.is_some());

    // After a restart the group still talks, and a goodbye right away arrives.
    e[2].persist();
    let state = dir.join("carol");
    e[2] = match Engine::unlock(&state, PASSWORD.as_bytes()).unwrap() {
        termchat_engine::Unlocked::Open(x) => x,
        _ => panic!("carol's state"),
    };
    e[2].leave_group(0).unwrap();
    pump(&mut e, |e| said(&e[0], 0, "carol left the group")).await;
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Like `pump`, but only the engines marked in `on` run, for `secs`.
async fn pump_only(e: &mut [Box<Engine>; 3], on: [bool; 3], secs: u64) {
    let until = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < until {
        let [a, b, c] = e;
        tokio::select! {
            Some(ev) = a.events.recv(), if on[0] => a.on_relay(ev),
            Some(ev) = b.events.recv(), if on[1] => b.on_relay(ev),
            Some(ev) = c.events.recv(), if on[2] => c.on_relay(ev),
            () = tokio::time::sleep(Duration::from_millis(50)) => {}
        }
        for (x, run) in e.iter_mut().zip(on) {
            if run {
                x.tick();
                x.happened.clear();
            }
        }
    }
}

/// A new member's key can reach a member over their chat before the admin's
/// roster that names the newcomer. It must wait for the roster, not be lost.
#[tokio::test(flavor = "multi_thread")]
async fn a_key_that_comes_before_the_roster_is_kept() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-groups3-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = [
        engine(&dir, "alice", &url),
        engine(&dir, "bob", &url),
        engine(&dir, "carol", &url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;
    // Everyone knows everyone: Carol's key goes to Bob over their chat.
    befriend(&mut e, 1, 0).await;
    befriend(&mut e, 2, 0).await;
    befriend(&mut e, 2, 1).await;

    let g = e[0].create_group("trip").unwrap();
    pump(&mut e, |e| e[0].data.groups[0].reader.is_some()).await;
    let i = e[0].index(&e[1].me()).unwrap();
    e[0].invite_to_group(g, i).unwrap();
    pump(&mut e, |e| e[1].data.group_invites.len() == 1).await;
    e[1].accept_group(0).unwrap();
    pump(&mut e, |e| {
        e[..2].iter().all(|x| {
            x.data
                .groups
                .first()
                .is_some_and(|g| g.members().len() == 2)
        })
    })
    .await;

    let i = e[0].index(&e[2].me()).unwrap();
    e[0].invite_to_group(g, i).unwrap();
    pump(&mut e, |e| e[2].data.group_invites.len() == 1).await;
    e[2].accept_group(0).unwrap();
    e[2].send_group(0, "hi, I'm in").unwrap();
    // The admin is slow: Bob hears from Carol before the new roster.
    pump_only(&mut e, [false, true, true], 2).await;
    pump(&mut e, |e| said(&e[1], 0, "hi, I'm in")).await;
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A joined group whose session went missing starts a new one on the next
/// send, and the message that failed for it goes out after all.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_group_session_is_started_again() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-groups-lost-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = [
        engine(&dir, "alice", &url),
        engine(&dir, "bob", &url),
        engine(&dir, "carol", &url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;
    befriend(&mut e, 1, 0).await;
    let g = e[0].create_group("trip").unwrap();
    pump(&mut e, |e| e[0].data.groups[0].reader.is_some()).await;
    let i = e[0].index(&e[1].me()).unwrap();
    e[0].invite_to_group(g, i).unwrap();
    pump(&mut e, |e| e[1].data.group_invites.len() == 1).await;
    e[1].accept_group(0).unwrap();
    pump(&mut e, |e| {
        e[..2].iter().all(|x| {
            x.data
                .groups
                .first()
                .is_some_and(|g| g.members().len() == 2)
        })
    })
    .await;

    // As a state from before the fix holds it: no session, and a message
    // that failed for it.
    e[0].send_group(g, "failed before").unwrap();
    pump(&mut e, |e| said(&e[1], 0, "failed before")).await;
    let gid = e[0].data.groups[g].id;
    e[0].core().group_forget(&gid);
    let mut failed = e[0].data.groups[g].messages.last().unwrap().clone();
    failed.id = Some(1_000_000);
    failed.text = "failed once".into();
    failed.status = Status::Failed("could not encrypt the group message".into());
    e[0].data.groups[g].messages.push(failed);
    e[0].send_group(g, "still here").unwrap();
    pump(&mut e, |e| {
        said(&e[1], 0, "still here") && said(&e[1], 0, "failed once")
    })
    .await;
    assert!(e[0].core().group_index(&gid).is_some());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The admin restores a backup, which holds no group sessions: what they
/// write reaches the group again.
#[tokio::test(flavor = "multi_thread")]
async fn the_admin_writes_to_the_group_after_restoring_a_backup() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-groups-restore-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = [
        engine(&dir, "alice", &url),
        engine(&dir, "bob", &url),
        engine(&dir, "carol", &url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;
    befriend(&mut e, 1, 0).await;
    let g = e[0].create_group("trip").unwrap();
    pump(&mut e, |e| e[0].data.groups[0].reader.is_some()).await;
    let i = e[0].index(&e[1].me()).unwrap();
    e[0].invite_to_group(g, i).unwrap();
    pump(&mut e, |e| e[1].data.group_invites.len() == 1).await;
    e[1].accept_group(0).unwrap();
    pump(&mut e, |e| {
        e[..2].iter().all(|x| {
            x.data
                .groups
                .first()
                .is_some_and(|g| g.members().len() == 2)
        })
    })
    .await;
    e[1].send_group(0, "before").unwrap();
    pump(&mut e, |e| said(&e[0], 0, "before")).await;

    let backup = dir.join("alice.backup");
    e[0].backup(&backup, PASSWORD, None).unwrap();
    let Unlocked::Open(alice) =
        termchat_engine::engine::restore(&dir.join("alice-new"), &backup, PASSWORD.as_bytes())
            .unwrap()
    else {
        panic!("wiped");
    };
    e[0] = alice;
    e[0].send_group(0, "after restore").unwrap();
    pump(&mut e, |e| said(&e[1], 0, "after restore")).await;
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ADR-073: a member restores a backup, which holds no sessions. What they
/// write reaches the group, and the others hand them their keys again: Alice
/// over their chat, Carol, who does not know Bob, through Bob's reader.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_reads_the_group_again_after_restoring_a_backup() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-groups-rekey-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = [
        engine(&dir, "alice", &url),
        engine(&dir, "bob", &url),
        engine(&dir, "carol", &url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;
    befriend(&mut e, 1, 0).await;
    befriend(&mut e, 2, 0).await;
    let g = e[0].create_group("trip").unwrap();
    pump(&mut e, |e| e[0].data.groups[0].reader.is_some()).await;
    for who in [1, 2] {
        let i = e[0].index(&e[who].me()).unwrap();
        e[0].invite_to_group(g, i).unwrap();
    }
    pump(&mut e, |e| {
        e[1..].iter().all(|x| x.data.group_invites.len() == 1)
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
    e[0].send_group(0, "hi").unwrap();
    e[2].send_group(0, "hello").unwrap();
    pump(&mut e, |e| said(&e[1], 0, "hi") && said(&e[1], 0, "hello")).await;

    let backup = dir.join("bob.backup");
    e[1].backup(&backup, PASSWORD, None).unwrap();
    let Unlocked::Open(bob) =
        termchat_engine::engine::restore(&dir.join("bob-new"), &backup, PASSWORD.as_bytes())
            .unwrap()
    else {
        panic!("wiped");
    };
    e[1] = bob;
    e[1].send_group(0, "back").unwrap();
    pump(&mut e, |e| said(&e[0], 0, "back") && said(&e[2], 0, "back")).await;
    e[0].send_group(0, "welcome back").unwrap();
    e[2].send_group(0, "missed you").unwrap();
    pump(&mut e, |e| {
        said(&e[1], 0, "welcome back") && said(&e[1], 0, "missed you")
    })
    .await;
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A contact who just added our invite says what their app reads only once
/// our acceptance reaches them. An invite to a group in between waits for
/// that instead of calling their app old.
#[tokio::test(flavor = "multi_thread")]
async fn an_invite_right_after_accepting_waits_for_their_level() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-groups4-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = [
        engine(&dir, "alice", &url),
        engine(&dir, "bob", &url),
        engine(&dir, "carol", &url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;
    let g = e[0].create_group("now").unwrap();
    pump(&mut e, |e| e[0].data.groups[0].reader.is_some()).await;

    // Bob adds Alice's invite; Alice accepts and invites him at once.
    let invite = e[0].invite().unwrap();
    e[1].add(&invite, false).unwrap();
    pump(&mut e, |e| {
        e[0].data
            .contacts
            .iter()
            .any(|c| e[0].is_request(&c.key) && c.theirs.is_some())
    })
    .await;
    let i = e[0].index(&e[1].me()).unwrap();
    e[0].accept(i);
    assert_eq!(e[0].data.contacts[i].understands, 0);
    e[0].invite_to_group(g, i).unwrap();
    pump(&mut e, |e| e[1].data.group_invites.len() == 1).await;
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Someone accepts an invite while the group moves: they join the old,
/// deleted queue, and the invite for the new one comes after. It must move
/// them, not leave them in the old queue.
#[tokio::test(flavor = "multi_thread")]
async fn an_invite_taken_during_a_move_still_lands_in_the_new_queue() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-groups5-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = [
        engine(&dir, "alice", &url),
        engine(&dir, "bob", &url),
        engine(&dir, "carol", &url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;
    befriend(&mut e, 1, 0).await;
    befriend(&mut e, 2, 0).await;
    let g = e[0].create_group("move").unwrap();
    pump(&mut e, |e| e[0].data.groups[0].reader.is_some()).await;
    for who in [1, 2] {
        let i = e[0].index(&e[who].me()).unwrap();
        e[0].invite_to_group(g, i).unwrap();
    }
    pump(&mut e, |e| {
        e[1].data.group_invites.len() == 1 && e[2].data.group_invites.len() == 1
    })
    .await;
    e[1].accept_group(0).unwrap();
    pump(&mut e, |e| e[0].data.groups[0].members().len() == 2).await;

    // Carol is away while Bob is removed and the group moves.
    let bob = e[1].me();
    e[0].remove_from_group(0, &bob).unwrap();
    pump_only(&mut e, [true, true, false], 4).await;
    // Back, she takes the invite she has: the one for the old queue.
    e[2].accept_group(0).unwrap();
    pump(&mut e, |e| {
        e[2].data
            .groups
            .first()
            .is_some_and(|g| g.members().len() == 2)
            && e[0].data.groups[0].members().len() == 2
    })
    .await;
    e[2].send_group(0, "made it").unwrap();
    pump(&mut e, |e| said(&e[0], 0, "made it")).await;
    std::fs::remove_dir_all(&dir).unwrap();
}

fn has_doc(e: &Engine, name: &str, from: Option<[u8; 32]>) -> Option<usize> {
    e.data.groups.first().and_then(|g| {
        g.messages.iter().position(|m| {
            m.author == from
                && m.file
                    .as_ref()
                    .is_some_and(|f| f.name == name && f.complete())
        })
    })
}

/// ADR-027 amendment: a document in a group reaches every member, also one
/// the sender does not know, and is saved only by hand.
#[tokio::test(flavor = "multi_thread")]
async fn a_document_in_a_group_reaches_every_member() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-groups6-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = [
        engine(&dir, "alice", &url),
        engine(&dir, "bob", &url),
        engine(&dir, "carol", &url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;
    befriend(&mut e, 1, 0).await;
    befriend(&mut e, 2, 0).await;
    let g = e[0].create_group("files").unwrap();
    pump(&mut e, |e| e[0].data.groups[0].reader.is_some()).await;
    for who in [1, 2] {
        let i = e[0].index(&e[who].me()).unwrap();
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
    e[1].send_group(0, "ready").unwrap();
    pump(&mut e, |e| {
        said(&e[0], 0, "ready") && said(&e[2], 0, "ready")
    })
    .await;

    // Bob, whom Carol does not know, sends 13 chunks: 10 at once, then one
    // every 3 s. Carol talks meanwhile.
    let bob = e[1].me();
    let bytes: Vec<u8> = (0..200_000u32).map(|n| (n % 251) as u8).collect();
    e[1].send_group_file(0, "plan.pdf", bytes.clone()).unwrap();
    assert!(
        e[1].send_group_file(0, "second.pdf", vec![1]).is_err(),
        "one at a time"
    );
    e[2].send_group(0, "got it?").unwrap();
    pump(&mut e, |e| {
        has_doc(&e[0], "plan.pdf", Some(bob)).is_some()
            && has_doc(&e[2], "plan.pdf", Some(bob)).is_some()
            && said(&e[0], 0, "got it?")
            && e[1].data.groups[0].messages.iter().any(|m| {
                m.mine && m.file.is_some() && m.status == termchat_engine::data::Status::Sent
            })
    })
    .await;
    assert!(e[0].data.groups[0].unread > 0);

    // Saved by hand, byte for byte, then forgotten.
    let m = e[2].unsaved_group_file(0).unwrap();
    let path = e[2].save_group_file(0, m, &dir).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert_eq!(e[2].unsaved_group_file(0), None);
    let m = e[0].unsaved_group_file(0).unwrap();
    e[0].discard_group_file(0, m);
    assert!(e[0].group_file_bytes(0, m).is_none());
    std::fs::remove_dir_all(&dir).unwrap();
}

async fn trio_in_group(dir: &Path, url: &str) -> [Box<Engine>; 3] {
    let mut e = [
        engine(dir, "alice", url),
        engine(dir, "bob", url),
        engine(dir, "carol", url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;
    befriend(&mut e, 1, 0).await;
    befriend(&mut e, 2, 0).await;
    let g = e[0].create_group("channels").unwrap();
    pump(&mut e, |e| e[0].data.groups[0].reader.is_some()).await;
    for who in [1, 2] {
        let i = e[0].index(&e[who].me()).unwrap();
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

fn text_count(e: &Engine, text: &str) -> usize {
    e.data.groups[0]
        .messages
        .iter()
        .filter(|m| m.text == text)
        .count()
}

fn channel_of(e: &Engine, text: &str) -> [u8; 16] {
    e.data.groups[0]
        .messages
        .iter()
        .find(|m| m.text == text)
        .unwrap()
        .channel
}

fn file_channel(e: &Engine, name: &str) -> [u8; 16] {
    e.data.groups[0]
        .messages
        .iter()
        .find(|m| m.file.as_ref().is_some_and(|f| f.name == name))
        .unwrap()
        .channel
}

/// ADR-074, tests 2 and 3 on a live relay: a tag and its content stay a
/// pair, while the content itself remains ordinary group traffic old clients
/// can read. Channel placement covers text, an old-style reply, an edit, a
/// poll, an event and a document.
#[tokio::test(flavor = "multi_thread")]
async fn channel_pairs_reach_a_mixed_group_without_early_confirmation() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-group-channels-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = trio_in_group(&dir, &url).await;

    let dev = e[0].create_group_channel(0, "dev").unwrap();
    pump(&mut e, |e| {
        e.iter().all(|x| {
            x.data
                .groups
                .first()
                .is_some_and(|g| g.channel_write_open(&dev))
        })
    })
    .await;

    // Group traffic must not consult the contacts' capability table. Even
    // with every known contact marked as level 17, the ordinary content copy
    // is sent unchanged; only the channel metadata is a new kind beside it.
    for x in &mut e {
        for c in &mut x.data.contacts {
            c.understands = termchat_core::proto::GROUP_LABELS_LEVEL;
        }
    }
    e[1].send_group(0, "general hello").unwrap();
    e[1].send_group_in_channel(0, dev, "dev hello").unwrap();
    let queued = e[1].data.groups[0]
        .messages
        .iter()
        .find(|m| m.text == "dev hello")
        .unwrap();
    assert_eq!(queued.status, Status::Queued);
    assert_eq!(queued.channel, dev);
    pump(&mut e, |e| {
        said(&e[0], 0, "general hello")
            && said(&e[0], 0, "dev hello")
            && said(&e[2], 0, "general hello")
            && said(&e[2], 0, "dev hello")
    })
    .await;
    assert_eq!(
        channel_of(&e[2], "general hello"),
        termchat_core::proto::GENERAL_CHANNEL
    );
    assert_eq!(channel_of(&e[2], "dev hello"), dev);
    assert_eq!(channel_of(&e[0], "dev hello"), dev);
    let sent = e[1].data.groups[0]
        .messages
        .iter()
        .find(|m| m.text == "dev hello")
        .unwrap();
    assert_eq!(
        sent.status,
        Status::Sent,
        "only the content's own accept confirms it"
    );
    for x in [&e[0], &e[2]] {
        assert_eq!(text_count(x, "general hello"), 1);
        assert_eq!(text_count(x, "dev hello"), 1);
    }

    // An old-style reply names no channel; the one found root places it.
    let root_row = e[2].data.groups[0]
        .messages
        .iter()
        .position(|m| m.text == "dev hello")
        .unwrap();
    e[2].reply_group(0, root_row, "reply in dev").unwrap();
    e[1].edit_group_message(
        0,
        e[1].data.groups[0]
            .messages
            .iter()
            .position(|m| m.text == "dev hello")
            .unwrap(),
        "dev hello edited",
    )
    .unwrap();
    e[1].poll_in_channel(0, dev, "lunch?", vec!["yes".into(), "no".into()], false)
        .unwrap();
    e[1].event_in_channel(
        0,
        dev,
        "meet",
        termchat_engine::engine::now() + 3600,
        Some(600),
        None,
    )
    .unwrap();
    e[1].send_group_file_in_channel(0, dev, "small.bin", vec![7; 100])
        .unwrap();
    pump(&mut e, |e| {
        said(&e[0], 0, "reply in dev")
            && said(&e[0], 0, "dev hello edited")
            && said(&e[0], 0, "lunch?")
            && said(&e[0], 0, "meet")
            && said(&e[2], 0, "reply in dev")
            && said(&e[2], 0, "dev hello edited")
            && said(&e[2], 0, "lunch?")
            && said(&e[2], 0, "meet")
            && e[0].data.groups[0].messages.iter().any(|m| {
                m.file
                    .as_ref()
                    .is_some_and(|f| f.name == "small.bin" && f.complete())
            })
            && e[2].data.groups[0].messages.iter().any(|m| {
                m.file
                    .as_ref()
                    .is_some_and(|f| f.name == "small.bin" && f.complete())
            })
    })
    .await;
    for x in [&e[0], &e[2]] {
        for text in [
            "general hello",
            "reply in dev",
            "dev hello edited",
            "lunch?",
            "meet",
        ] {
            assert_eq!(text_count(x, text), 1, "{text} arrived exactly once");
        }
        assert_eq!(channel_of(x, "reply in dev"), dev);
        assert_eq!(channel_of(x, "dev hello edited"), dev);
        assert_eq!(channel_of(x, "lunch?"), dev);
        assert_eq!(channel_of(x, "meet"), dev);
        assert_eq!(file_channel(x, "small.bin"), dev);
        assert_eq!(
            x.data.groups[0]
                .messages
                .iter()
                .filter(|m| m.file.as_ref().is_some_and(|f| f.name == "small.bin"))
                .count(),
            1,
            "the document arrived exactly once"
        );
    }

    // The feed-level counters move independently: opening `#dev` does not
    // mark `#general` read.
    let carol = &mut e[2];
    let dev_unread = carol.data.groups[0].channel_unread(&dev);
    let general_unread =
        carol.data.groups[0].channel_unread(&termchat_core::proto::GENERAL_CHANNEL);
    assert!(dev_unread >= 4, "dev rows counted once each: {dev_unread}");
    assert!(general_unread >= 1);
    carol.open_group_feed(0, GroupFeed::Channel(dev)).unwrap();
    assert_eq!(carol.data.groups[0].channel_unread(&dev), 0);
    assert_eq!(
        carol.data.groups[0].channel_unread(&termchat_core::proto::GENERAL_CHANNEL),
        general_unread
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Audit 2026-12-12, finding 1. Tags no longer push each other out (see
/// `channel_tags_wait_for_their_content`), but a reader's own relay pacing can
/// still drop one tag frame while the content arrives; fixing that needs the
/// channel in the content's frame, an ADR-074 follow-up.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "per-reader relay pacing can drop a tag: needs the ADR-074 follow-up"]
async fn a_channel_burst_keeps_every_row_in_its_channel() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-audit-burst-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = trio_in_group(&dir, &url).await;
    let dev = e[0].create_group_channel(0, "dev").unwrap();
    pump(&mut e, |e| {
        e.iter().all(|x| x.data.groups[0].channel_write_open(&dev))
    })
    .await;
    settle(&mut e).await;
    for n in 0..51 {
        e[1].send_group_in_channel(0, dev, &format!("burst-{n}"))
            .unwrap();
    }
    // The relay limits the group to one frame per second after its initial burst.
    let until = Instant::now() + Duration::from_secs(170);
    let received = |x: &Engine| {
        x.data.groups[0]
            .messages
            .iter()
            .filter(|m| m.text.starts_with("burst-"))
            .count()
    };
    while Instant::now() < until && [0, 2].iter().any(|&j| received(&e[j]) < 51) {
        settle(&mut e).await;
        for j in [0, 2] {
            for m in e[j].data.groups[0]
                .messages
                .iter()
                .filter(|m| m.text.starts_with("burst-"))
            {
                assert_eq!(
                    m.channel, dev,
                    "reader {j} got {} in another channel",
                    m.text
                );
            }
        }
    }
    for j in [0, 2] {
        assert_eq!(received(&e[j]), 51);
    }
}
