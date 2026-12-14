//! ADR-078: a stranger joins a group with a one-time code. No contact row,
//! no contact request, no trace on either side beyond the group itself.
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only file

use std::path::Path;
use std::time::{Duration, Instant};

use termchat_engine::{Engine, Setup};
use termchat_proto::Ed25519Key;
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
        limits: Limits {
            queues_per_ip: termchat_relay::Rate::per(1000.0, 3600.0),
            ..Limits::default()
        },
    };
    tokio::spawn(termchat_relay::serve(listener, None, config));
    url
}

async fn start_relay_with_reports(journal: &Path) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://127.0.0.1:{}/", listener.local_addr().unwrap().port());
    let config = Config {
        trust_proxy: false,
        trusted_proxies: Vec::new(),
        db: None,
        reports: Some(journal.to_path_buf()),
        limits: Limits {
            queues_per_ip: termchat_relay::Rate::per(1000.0, 3600.0),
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
    Engine::setup(&dir.join(name), &setup).unwrap()
}

async fn pump(e: &mut [Box<Engine>], done: impl Fn(&[Box<Engine>]) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut log: Vec<String> = Vec::new();
    while !done(e) {
        if Instant::now() >= deadline {
            for (n, x) in e.iter().enumerate() {
                eprintln!(
                    "DIAG {n}: joining={:?} admissions={} codes={} evict={} groups={:?} links_up",
                    x.data
                        .joining
                        .as_ref()
                        .map(|j| { (j.asked, j.reply.is_some(), j.invite_send_id) }),
                    x.data.join_admissions.len(),
                    x.data.group_join_codes.len(),
                    x.data.evict_pending.len(),
                    x.data
                        .groups
                        .iter()
                        .map(|g| {
                            (
                                g.members().len(),
                                g.asking.len(),
                                g.unconfirmed.is_some(),
                                g.reader.is_some(),
                                g.left,
                                g.moving.is_some(),
                                g.reader_outbox.len(),
                                g.messages
                                    .iter()
                                    .map(|m| m.text.clone())
                                    .collect::<Vec<_>>(),
                            )
                        })
                        .collect::<Vec<_>>()
                );
            }
            panic!("timed out: {log:?}");
        }
        let mut any = false;
        for x in e.iter_mut() {
            while let Ok(ev) = x.events.try_recv() {
                x.on_relay(ev);
                any = true;
            }
        }
        if !any {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        for (n, x) in e.iter_mut().enumerate() {
            x.tick();
            for h in x.happened.drain(..) {
                log.push(format!("{n}: {h:?}"));
            }
        }
    }
}

async fn settle(e: &mut [Box<Engine>]) {
    let until = Instant::now() + Duration::from_millis(800);
    pump(e, |_| Instant::now() > until).await;
}

fn members(e: &Engine) -> usize {
    e.data.groups.first().map_or(0, |g| g.members().len())
}

fn said(e: &Engine, text: &str) -> bool {
    e.data
        .groups
        .first()
        .is_some_and(|g| g.messages.iter().any(|m| m.text == text))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stranger_joins_with_a_code_and_no_contact_is_made() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-join-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = [engine(&dir, "alice", &url), engine(&dir, "bob", &url)];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;

    let g = e[0].create_group("weekend").unwrap();
    pump(&mut e, |e| {
        e[0].data.groups.first().is_some_and(|g| g.reader.is_some())
    })
    .await;
    let code = e[0].issue_group_code(g).unwrap();
    assert!(code.starts_with("termchat-group:"));
    // One live code per group; a second ask is refused.
    assert!(e[0].issue_group_code(g).is_err());

    // Bob is a total stranger: no invite, no contact, just the pasted code.
    let (alice, bob) = (e[0].me(), e[1].me());
    e[1].join_group_with_code(&code, "robert").unwrap();
    pump(&mut e, |e| members(&e[0]) == 2 && members(&e[1]) == 2).await;
    settle(&mut e).await;

    // Bob reads the roster with the nickname he picked, not the issuer's petname.
    let roster = e[1].data.groups[0].roster.clone().unwrap();
    let ours = roster.members.iter().find(|m| m.ed25519 == bob).unwrap();
    assert_eq!(ours.nickname, "robert");
    assert_eq!(roster.members.len(), 2);

    // No contact row and no request anywhere, on either side.
    assert!(e[0].index(&bob).is_none(), "issuer has no contact row");
    assert!(e[1].index(&alice).is_none(), "joiner has no contact row");
    assert!(e[0].data.group_invites.is_empty());
    assert!(e[1].data.group_invites.is_empty());
    // The join is over: no state left in flight.
    assert!(e[1].joining_group().is_none());

    // They talk: keys came over the reader, without contacts (ADR-078).
    e[0].send_group(0, "hi bob").unwrap();
    e[1].send_group(0, "hi alice").unwrap();
    pump(&mut e, |e| said(&e[0], "hi alice") && said(&e[1], "hi bob")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_spent_or_wrong_code_joins_nobody_and_leaves_nothing() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-joinneg-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = [
        engine(&dir, "alice", &url),
        engine(&dir, "bob", &url),
        engine(&dir, "carol", &url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;
    let g = e[0].create_group("weekend").unwrap();
    pump(&mut e, |e| {
        e[0].data.groups.first().is_some_and(|g| g.reader.is_some())
    })
    .await;
    let code = e[0].issue_group_code(g).unwrap();

    // Carol guesses at the issuer's invite queue with a wrong code: she can
    // only try by pasting a real-looking code, so flip the secret bytes.
    let mut wrong = termchat_proto::GroupCode::decode(&code).unwrap();
    wrong.code[0] ^= 1;
    let wrong = wrong.encode();
    e[2].join_group_with_code(&wrong, "carol").unwrap();
    settle(&mut e).await;
    settle(&mut e).await;
    assert_eq!(members(&e[0]), 1, "a wrong code joins nobody");
    assert!(
        e[0].index(&e[2].me()).is_none(),
        "no contact row for a guess"
    );
    // Her join times out eventually; until then she simply waits. The issuer
    // kept no trace of her key.
    assert!(e[0].core().curve_of(&e[2].me()).is_none());

    // Bob joins for real; the code spends. Carol pastes the same one after.
    e[1].join_group_with_code(&code, "robert").unwrap();
    pump(&mut e, |e| members(&e[0]) == 2).await;
    settle(&mut e).await;
    e[2].cancel_group_join();
    e[2].join_group_with_code(&code, "carol").unwrap();
    settle(&mut e).await;
    settle(&mut e).await;
    assert_eq!(members(&e[0]), 2, "a spent code joins nobody else");
    assert!(e[0].index(&e[2].me()).is_none());
    assert!(e[0].core().curve_of(&e[2].me()).is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_revoked_code_joins_nobody() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-joinrev-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = [engine(&dir, "alice", &url), engine(&dir, "bob", &url)];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;
    let g = e[0].create_group("weekend").unwrap();
    pump(&mut e, |e| {
        e[0].data.groups.first().is_some_and(|g| g.reader.is_some())
    })
    .await;
    let code = e[0].issue_group_code(g).unwrap();
    assert!(e[0].revoke_group_code(g));
    e[1].join_group_with_code(&code, "robert").unwrap();
    settle(&mut e).await;
    settle(&mut e).await;
    assert_eq!(members(&e[0]), 1);
    assert!(e[0].core().curve_of(&e[1].me()).is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn codes_and_joins_survive_a_lock_and_a_restart() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-joinre-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = [engine(&dir, "alice", &url), engine(&dir, "bob", &url)];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;
    let g = e[0].create_group("weekend").unwrap();
    pump(&mut e, |e| {
        e[0].data.groups.first().is_some_and(|g| g.reader.is_some())
    })
    .await;
    let code = e[0].issue_group_code(g).unwrap();

    // The issuer locks and unlocks: the code is still live (owner amendment 1).
    drop(e);
    let mut alice = match Engine::unlock(&dir.join("alice"), PASSWORD.as_bytes()).unwrap() {
        termchat_engine::Unlocked::Open(e) => e,
        termchat_engine::Unlocked::Wiped => panic!("wiped"),
    };
    assert!(
        alice.group_join_code(0).is_some(),
        "the code survives a lock"
    );

    // The joiner asks, then restarts mid-join: the answer still reaches them.
    let mut bob = engine(&dir, "bob", &url);
    {
        let mut pair: Vec<Box<Engine>> = vec![alice, bob];
        pump(&mut pair, |e| {
            e[0].data.invite_queue.is_some() && e[1].data.invite_queue.is_some()
        })
        .await;
        settle(&mut pair).await;
        pair[1].join_group_with_code(&code, "robert").unwrap();
        pump(&mut pair, |e| {
            e[1].data.joining.as_ref().is_some_and(|j| j.asked)
        })
        .await;
        alice = pair.remove(0);
        bob = pair.remove(0);
    }
    drop(bob);
    let bob = match Engine::unlock(&dir.join("bob"), PASSWORD.as_bytes()).unwrap() {
        termchat_engine::Unlocked::Open(e) => e,
        termchat_engine::Unlocked::Wiped => panic!("wiped"),
    };
    let mut pair: Vec<Box<Engine>> = vec![alice, bob];
    pump(&mut pair, |e| members(&e[0]) == 2 && members(&e[1]) == 2).await;
    let (alice, bob) = (pair.remove(0), pair.remove(0));
    assert!(bob.joining_group().is_none());
    drop((alice, bob));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_backup_holds_no_codes_and_no_join_state() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-joinbak-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = [engine(&dir, "alice", &url)];
    pump(&mut e, |e| e[0].data.invite_queue.is_some()).await;
    let g = e[0].create_group("weekend").unwrap();
    pump(&mut e, |e| {
        e[0].data.groups.first().is_some_and(|g| g.reader.is_some())
    })
    .await;
    let _ = e[0].issue_group_code(g).unwrap();
    let backup = dir.join("backup.state");
    e[0].backup(&backup, "another completely different password", None)
        .unwrap();
    let restored = match termchat_engine::engine::restore(
        &dir.join("restored"),
        &backup,
        b"another completely different password",
    )
    .unwrap()
    {
        termchat_engine::Unlocked::Open(e) => e,
        termchat_engine::Unlocked::Wiped => panic!("wiped"),
    };
    assert!(
        restored.data.group_join_codes.is_empty(),
        "no codes in a backup"
    );
    assert!(restored.data.join_admissions.is_empty());
    assert!(restored.data.joining.is_none());
    assert!(restored.data.group_code_issues.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_joiner_leaves_no_sessions_anywhere() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-joinrm-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = [engine(&dir, "alice", &url), engine(&dir, "bob", &url)];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;
    let g = e[0].create_group("weekend").unwrap();
    pump(&mut e, |e| {
        e[0].data.groups.first().is_some_and(|g| g.reader.is_some())
    })
    .await;
    let code = e[0].issue_group_code(g).unwrap();
    e[1].join_group_with_code(&code, "robert").unwrap();
    let bob = e[1].me();
    pump(&mut e, |e| members(&e[0]) == 2 && members(&e[1]) == 2).await;
    settle(&mut e).await;
    assert!(e[0].core().curve_of(&bob).is_some(), "known while a member");

    e[0].remove_from_group(0, &bob).unwrap();
    pump(&mut e, |e| members(&e[0]) == 1).await;
    settle(&mut e).await;
    assert!(
        e[0].core().curve_of(&bob).is_none(),
        "the issuer forgets the removed joiner wholly"
    );
    pump(&mut e, |e| e[1].data.groups.first().is_none_or(|g| g.left)).await;
    let alice = e[0].me();
    pump(&mut e, |e| e[1].core().curve_of(&alice).is_none()).await;
    assert!(e[1].index(&alice).is_none(), "still no contact row");
}

/// ADR-078, amendment 1: a joiner's linked device follows it into the
/// group through its primary, with no contact made anywhere, and reads
/// and writes there.
#[tokio::test(flavor = "multi_thread")]
async fn a_linked_device_follows_a_code_join() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-joinlink-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = vec![engine(&dir, "alice", &url), engine(&dir, "bob", &url)];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;
    let g = e[0].create_group("weekend").unwrap();
    pump(&mut e, |e| {
        e[0].data.groups.first().is_some_and(|g| g.reader.is_some())
    })
    .await;
    let code = e[0].issue_group_code(g).unwrap();
    e[1].join_group_with_code(&code, "robert").unwrap();
    pump(&mut e, |e| members(&e[0]) == 2 && members(&e[1]) == 2).await;

    // Bob links a laptop after the join.
    e.push(engine(&dir, "laptop", &url));
    pump(&mut e, |e| e[2].data.invite_queue.is_some()).await;
    let link = e[2].link_code().unwrap();
    let at_primary = e[1].add_device(&link).unwrap();
    pump(&mut e, |e| e[2].pending_link().is_some()).await;
    let at_laptop = e[2].pending_link().unwrap();
    e[2].confirm_link(at_laptop);
    e[1].confirm_link(at_primary);
    pump(&mut e, |e| {
        e[2].data
            .groups
            .first()
            .is_some_and(|g| g.reader.is_some() && !g.left)
    })
    .await;
    let laptop = e[2].me();
    let (alice, bob) = (e[0].me(), e[1].me());
    // Still no contact rows between Alice and Bob's devices.
    assert!(e[0].index(&bob).is_none());
    assert!(e[0].index(&laptop).is_none());
    assert!(e[2].index(&alice).is_none());
    assert!(e[2].data.groups[0].joined_by_code);
    // Alice published the laptop as Bob's, from Bob's own signature.
    pump(&mut e, |e| {
        e[0].data.groups[0]
            .member_devices
            .iter()
            .any(|(m, l, _)| *m == bob && l.devices.iter().any(|d| d.ed25519 == laptop))
    })
    .await;
    assert_eq!(
        members(&e[0]),
        2,
        "the laptop is Bob's device, not a member"
    );

    // Both ways: Alice writes, the laptop reads; the laptop writes, Alice reads.
    e[0].send_group(0, "hi laptop").unwrap();
    pump(&mut e, |e| said(&e[2], "hi laptop")).await;
    e[2].send_group(0, "hi from the laptop").unwrap();
    pump(&mut e, |e| said(&e[0], "hi from the laptop")).await;
}

/// ADR-078: a full group spends the code with the bare `full` word; the
/// joiner ends with nothing, and neither side keeps a contact or a session.
#[tokio::test(flavor = "multi_thread")]
async fn a_full_group_answers_full_and_spares_the_roster() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-joinfull-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = [engine(&dir, "alice", &url), engine(&dir, "bob", &url)];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;
    let g = e[0].create_group("weekend").unwrap();
    pump(&mut e, |e| {
        e[0].data.groups.first().is_some_and(|g| g.reader.is_some())
    })
    .await;
    let code = e[0].issue_group_code(g).unwrap();
    // Thirty-one phantoms in line for readers fill the group to its cap.
    for i in 0..31u8 {
        e[0].data.groups[0].asking.push([i + 1; 32]);
    }
    let (alice, bob) = (e[0].me(), e[1].me());
    e[1].join_group_with_code(&code, "robert").unwrap();
    pump(&mut e, |e| e[1].joining_group().is_none()).await;
    settle(&mut e).await;
    assert!(e[1].data.groups.is_empty(), "bob joined a full group");
    assert!(e[0].index(&bob).is_none() && e[1].index(&alice).is_none());
    assert!(e[0].core().curve_of(&bob).is_none());
    assert!(e[1].core().curve_of(&alice).is_none());
    // The spent code does not work a second time either: silently, so the
    // joiner is left waiting, and the issuer keeps nothing of them.
    e[1].join_group_with_code(&code, "robert").unwrap();
    settle(&mut e).await;
    settle(&mut e).await;
    assert!(e[0].data.join_admissions.is_empty());
    assert!(e[0].index(&bob).is_none());
    assert!(e[1].data.groups.is_empty());
}

/// ADR-078: a joiner who leaves goes like any member, and the pairwise
/// key material of the join dies out on both sides.
#[tokio::test(flavor = "multi_thread")]
async fn a_joiner_who_leaves_leaves_no_sessions_anywhere() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-joinleave-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = [engine(&dir, "alice", &url), engine(&dir, "bob", &url)];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;
    let g = e[0].create_group("weekend").unwrap();
    pump(&mut e, |e| {
        e[0].data.groups.first().is_some_and(|g| g.reader.is_some())
    })
    .await;
    let code = e[0].issue_group_code(g).unwrap();
    let (alice, bob) = (e[0].me(), e[1].me());
    e[1].join_group_with_code(&code, "robert").unwrap();
    pump(&mut e, |e| members(&e[0]) == 2 && members(&e[1]) == 2).await;
    settle(&mut e).await;

    e[1].leave_group(0).unwrap();
    pump(&mut e, |e| {
        members(&e[0]) == 1
            && e[0].core().curve_of(&bob).is_none()
            && e[1].core().curve_of(&alice).is_none()
    })
    .await;
    assert!(e[0].index(&bob).is_none() && e[1].index(&alice).is_none());
}

/// ADR-078: a blocked member's posts go, the new ones never land, and no
/// private request of theirs is heard; the group itself keeps working.
#[tokio::test(flavor = "multi_thread")]
async fn a_blocked_member_is_silent_here_and_cannot_ask() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-joinblock-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = [engine(&dir, "alice", &url), engine(&dir, "bob", &url)];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;
    let g = e[0].create_group("weekend").unwrap();
    pump(&mut e, |e| {
        e[0].data.groups.first().is_some_and(|g| g.reader.is_some())
    })
    .await;
    let code = e[0].issue_group_code(g).unwrap();
    e[1].join_group_with_code(&code, "robert").unwrap();
    pump(&mut e, |e| members(&e[0]) == 2 && members(&e[1]) == 2).await;
    e[1].send_group(0, "first").unwrap();
    pump(&mut e, |e| said(&e[0], "first")).await;

    // The block drops their new writes at first read, as a mute does.
    let bob = e[1].me();
    e[0].block_in_group(bob, true);
    assert!(e[0].blocked_in_group(&bob));
    e[1].send_group(0, "second").unwrap();
    settle(&mut e).await;
    settle(&mut e).await;
    assert!(!said(&e[0], "second"), "a new post lands despite the block");
    // Alice still writes, bob still reads: the group itself is untouched.
    e[0].send_group(0, "anyone there").unwrap();
    pump(&mut e, |e| said(&e[1], "anyone there")).await;

    // No private request of theirs is heard either.
    let invite = e[0].invite().unwrap();
    e[1].add(&invite, false).unwrap();
    settle(&mut e).await;
    settle(&mut e).await;
    assert!(e[0].index(&bob).is_none(), "a request row appeared");
    // The block lifts cleanly.
    e[0].block_in_group(bob, false);
    assert!(!e[0].blocked_in_group(&bob));
}

/// ADR-078: a report carries the exact text and our reader's credentials to
/// the group relay's journal, never who wrote it nor whom it is about; the
/// author is blocked here either way.
#[tokio::test(flavor = "multi_thread")]
async fn a_report_reaches_the_journal_and_blocks_the_author() {
    let dir = std::env::temp_dir().join(format!("termchat-joinrep-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let journal = dir.join("termchat-reports.log");
    let url = start_relay_with_reports(&journal).await;
    let mut e = [engine(&dir, "alice", &url), engine(&dir, "bob", &url)];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;
    let g = e[0].create_group("weekend").unwrap();
    pump(&mut e, |e| {
        e[0].data.groups.first().is_some_and(|g| g.reader.is_some())
    })
    .await;
    let code = e[0].issue_group_code(g).unwrap();
    e[1].join_group_with_code(&code, "robert").unwrap();
    pump(&mut e, |e| members(&e[0]) == 2 && members(&e[1]) == 2).await;

    let bob = e[1].me();
    e[0].report_in_group(0, bob, "the exact words selected".into());
    assert!(e[0].blocked_in_group(&bob));
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until {
        if let Ok(log) = std::fs::read_to_string(&journal)
            && log.contains("the exact words selected")
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        for x in e.iter_mut() {
            while let Ok(ev) = x.events.try_recv() {
                x.on_relay(ev);
            }
            x.tick();
        }
    }
    let log = std::fs::read_to_string(&journal).unwrap();
    assert!(log.contains("the exact words selected"), "journal: {log}");
    // Nothing about the reporter or the reported is in it.
    assert!(
        !log.contains(&hex(&e[0].me())),
        "journal names the reporter"
    );
    assert!(!log.contains(&hex(&bob)), "journal names the reported");
}

fn hex(key: &Ed25519Key) -> String {
    key.iter().map(|b| format!("{b:02x}")).collect()
}

/// ADR-078, amendment 1: a code join must not shut the admin's own linked
/// devices out. The issuer knows the joiner's level from the request, so
/// the group still welcomes linked devices (the 0.84.0 regression).
#[tokio::test(flavor = "multi_thread")]
async fn the_admins_new_device_still_enters_after_a_code_join() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-joinwelcome-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = vec![engine(&dir, "alice", &url), engine(&dir, "bob", &url)];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;
    let g = e[0].create_group("weekend").unwrap();
    pump(&mut e, |e| {
        e[0].data.groups.first().is_some_and(|g| g.reader.is_some())
    })
    .await;
    let code = e[0].issue_group_code(g).unwrap();
    e[1].join_group_with_code(&code, "robert").unwrap();
    pump(&mut e, |e| members(&e[0]) == 2 && members(&e[1]) == 2).await;
    settle(&mut e).await;

    // Alice links a laptop: it takes its own invite to her group.
    e.push(engine(&dir, "alaptop", &url));
    pump(&mut e, |e| e[2].data.invite_queue.is_some()).await;
    let link = e[2].link_code().unwrap();
    let at_primary = e[0].add_device(&link).unwrap();
    pump(&mut e, |e| e[2].pending_link().is_some()).await;
    let at_laptop = e[2].pending_link().unwrap();
    e[2].confirm_link(at_laptop);
    e[0].confirm_link(at_primary);
    pump(&mut e, |e| {
        e[2].data
            .groups
            .first()
            .is_some_and(|g| g.reader.is_some() && !g.left)
    })
    .await;
    // And it reads the group: Bob writes, the laptop sees it.
    e[1].send_group(0, "hi laptop").unwrap();
    pump(&mut e, |e| said(&e[2], "hi laptop")).await;
}

/// Bob links a laptop to `e[1]` and both confirm.
#[allow(clippy::vec_box)] // `pump` takes the engines boxed, as `Engine::setup` gives them
async fn link_laptop(e: &mut Vec<Box<Engine>>, dir: &Path, url: &str, name: &str) {
    e.push(engine(dir, name, url));
    let n = e.len() - 1;
    pump(e, |e| e[n].data.invite_queue.is_some()).await;
    let link = e[n].link_code().unwrap();
    let at_primary = e[1].add_device(&link).unwrap();
    pump(e, |e| e[n].pending_link().is_some()).await;
    let at_laptop = e[n].pending_link().unwrap();
    e[n].confirm_link(at_laptop);
    e[1].confirm_link(at_primary);
}

/// ADR-078, amendment 1: a device linked before the code join follows its
/// primary in; once removed, the group moves on without it.
#[tokio::test(flavor = "multi_thread")]
async fn an_earlier_device_follows_and_a_removed_one_is_left_behind() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-joinearly-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = vec![engine(&dir, "alice", &url), engine(&dir, "bob", &url)];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    link_laptop(&mut e, &dir, &url, "laptop").await;
    pump(&mut e, |e| {
        e[1].data
            .devices
            .as_ref()
            .is_some_and(|l| l.devices.len() == 2)
    })
    .await;
    settle(&mut e).await;

    let g = e[0].create_group("weekend").unwrap();
    pump(&mut e, |e| {
        e[0].data.groups.first().is_some_and(|g| g.reader.is_some())
    })
    .await;
    let code = e[0].issue_group_code(g).unwrap();
    e[1].join_group_with_code(&code, "robert").unwrap();
    pump(&mut e, |e| {
        e[2].data
            .groups
            .first()
            .is_some_and(|g| g.reader.is_some() && !g.left)
    })
    .await;
    e[0].send_group(0, "hi early laptop").unwrap();
    pump(&mut e, |e| said(&e[2], "hi early laptop")).await;

    // Bob removes the laptop: Alice moves the group without it.
    let laptop = e[2].me();
    e[1].remove_device(&laptop).unwrap();
    pump(&mut e, |e| {
        let g = &e[0].data.groups[0];
        g.moving.is_none()
            && !g.devices().iter().any(|d| d.ed25519 == laptop)
            && g.member_devices
                .iter()
                .all(|(_, l, _)| l.devices.len() == 1)
    })
    .await;
    settle(&mut e).await;
    e[0].send_group(0, "after the move").unwrap();
    pump(&mut e, |e| said(&e[1], "after the move")).await;
    settle(&mut e).await;
    assert!(!said(&e[2], "after the move"));
}
