//! Proofs of concept of review 2026-11-29 (0.40.0, `dc41769`). Each test
//! states the safe behaviour and fails on that commit; the first one fails
//! by killing the test process (a stack overflow cannot be caught).
//! Copy to `crates/engine/tests/review_2026_11_29.rs` and run
//! `cargo test -p termchat-engine --test review_2026_11_29 -- --test-threads=1`.
//! The harness is the one of `crates/engine/tests/review_2026_11c.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use termchat_core::proto::{Body, Envelope, Invite, ServerFrame, VERSION};
use termchat_engine::data::{Intro, IntroPart};
use termchat_engine::engine::Link;
use termchat_engine::{Engine, Event, Setup};
use termchat_relay::{Config, Limits};
use tokio::net::TcpListener;

const PASSWORD: &str = "correct horse battery staple violin";
const ALICE: usize = 0;
const BOB: usize = 1;
const MALLORY: usize = 2;

async fn start_relay() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://127.0.0.1:{}/", listener.local_addr().unwrap().port());
    let config = Config {
        trust_proxy: false,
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
    let deadline = Instant::now() + Duration::from_secs(40);
    while !done(e) {
        assert!(Instant::now() < deadline, "timed out");
        settle(e).await;
    }
}

async fn settle(e: &mut [Box<Engine>]) {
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
                .is_some_and(|i| x.rich(i) && x.data.contacts[i].understands >= 8)
        };
        rich(&e[a], kb) && rich(&e[b], ka)
    })
    .await;
}

/// Alice with two contacts who do not know each other: Bob and Mallory.
async fn world(tag: &str) -> (Vec<Box<Engine>>, String, PathBuf) {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-1129-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e: Vec<Box<Engine>> = ["alice", "bob", "mallory"]
        .iter()
        .map(|n| engine(&dir, n, &url))
        .collect();
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    befriend(&mut e, BOB, ALICE).await;
    befriend(&mut e, MALLORY, ALICE).await;
    (e, url, dir)
}

/// A body Mallory's unchanged engine would never send, into Alice's queue
/// for Mallory.
fn from_mallory(e: &mut [Box<Engine>], url: &str, body: Body) {
    let (alice, mallory) = (e[ALICE].me(), e[MALLORY].me());
    let envelope = e[MALLORY].core().encrypt(&alice, body).unwrap();
    let i = e[ALICE].index(&mallory).unwrap();
    let recv_id = e[ALICE].data.contacts[i].mine.as_ref().unwrap().recv_id;
    let link = Link {
        who: mallory,
        relay: url.to_owned(),
    };
    let frame = ServerFrame::Deliver {
        recv_id,
        relay_id: u64::MAX,
        envelope,
    };
    e[ALICE].on_relay((link, Event::Frame(frame)));
}

/// Finding 1. Someone who holds nothing but Alice's invite writes one
/// envelope to her invite queue: an Olm pre-key message whose plaintext is
/// `Body::Note` inside itself 16 000 times, one byte a level, in the 16 KiB
/// bucket every text may use. Safe: it is refused like any malformed
/// message. On `dc41769` decoding recurses once per level and the process
/// dies of a stack overflow, also with `RUST_MIN_STACK=8388608`.
#[tokio::test(flavor = "multi_thread")]
async fn finding_1_a_strangers_nested_note_does_not_kill_the_app() {
    use vodozemac::Curve25519PublicKey;
    use vodozemac::olm::{Account, SessionConfig};

    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-1129-1-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = vec![engine(&dir, "alice", &url)];
    pump(&mut e, |e| e[ALICE].data.invite_queue.is_some()).await;

    let attacker = Account::new();
    let alice = e[ALICE].core().identity();
    let prekey = e[ALICE].core().one_time_keys(1).remove(0);
    let mut session = attacker
        .create_outbound_session(
            SessionConfig::version_1(),
            Curve25519PublicKey::from_bytes(alice.curve25519),
            Curve25519PublicKey::from_bytes(prekey.key),
        )
        .unwrap();
    // `Inner`: sender, recipient, seq, then the body's kind; 42 is `Note`.
    let mut plain = vec![7u8; 32];
    plain.extend(alice.ed25519);
    plain.push(1);
    plain.extend(std::iter::repeat_n(42u8, 16_000));
    plain.push(0x80);
    plain.resize(16_384, 0);
    let (olm_type, body) = session.encrypt(&plain).unwrap().to_parts();
    let envelope = Envelope {
        version: VERSION,
        olm_type: olm_type as u8,
        body,
    };
    assert!(envelope.body.len() <= termchat_core::proto::MAX_BODY_BYTES);
    let recv_id = e[ALICE].data.invite_queue.as_ref().unwrap().recv_id;
    let link = Link {
        who: alice.ed25519,
        relay: url.clone(),
    };
    let frame = ServerFrame::Deliver {
        recv_id,
        relay_id: u64::MAX,
        envelope,
    };
    e[ALICE].on_relay((link, Event::Frame(frame)));

    // Reached only if the app is still alive.
    assert!(e[ALICE].data.contacts.iter().all(|c| c.notes));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Finding 2. Mallory, a contact of Alice, names a key in `IntroAsk`. Safe:
/// what comes back does not depend on whether Alice knows that key, unless
/// Alice herself answers. On `dc41769` Alice's app answers `IntroDecline`
/// by itself for a key that is one of her contacts, and keeps silent for
/// one that is not: Mallory learns that Alice and Bob are contacts, and that
/// an incognito identity (ADR-014) is Alice's.
#[tokio::test(flavor = "multi_thread")]
async fn finding_2_an_introduction_does_not_tell_whom_we_know() {
    let (mut e, url, dir) = world("2").await;
    let (alice, bob) = (e[ALICE].me(), e[BOB].me());
    let stranger = [9u8; 32];
    e[ALICE].incognito_invite("").unwrap();
    let incognito = e[ALICE].data.profiles[0].key;
    for (intro, key) in [(1, bob), (2, stranger), (3, incognito)] {
        // Mallory's side of the introduction, so her engine reads the answer.
        e[MALLORY].data.intros.push(Intro {
            id: intro,
            at: u64::MAX / 2,
            part: IntroPart::Asking {
                bob: key,
                carol: alice,
            },
        });
        from_mallory(
            &mut e,
            &url,
            Body::IntroAsk {
                intro,
                nickname: "someone".into(),
                key,
            },
        );
    }
    // Alice touches nothing.
    for _ in 0..150 {
        settle(&mut e).await;
    }
    let waiting = |id: u64| e[MALLORY].data.intros.iter().any(|x| x.id == id);
    assert!(waiting(2), "the unknown key was answered");
    let known = waiting(1);
    assert!(
        waiting(3),
        "Finding 2: Alice's app declined by itself for the key of her incognito identity: Mallory now knows it is Alice's"
    );
    assert!(
        known,
        "Finding 2: Alice's app declined by itself for Bob's key and stayed silent for an unknown one: Mallory now knows Bob is Alice's contact"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Finding 4. ADR-045 bounds the introductions waiting for Carol's answer
/// at 5 per introducer. Safe: the same bound for the invites an introducer
/// passes on. On `dc41769` a contact can leave any number waiting in the
/// state, each with a line and an alert in the chat.
#[tokio::test(flavor = "multi_thread")]
async fn finding_4_passed_on_invites_are_bounded_per_introducer() {
    let (mut e, url, dir) = world("4").await;
    let invite = Invite::decode(&e[MALLORY].public_invite(false).unwrap()).unwrap();
    for n in 0..40u8 {
        let mut invite = invite.clone();
        invite.identity.ed25519 = [100 + n; 32];
        from_mallory(
            &mut e,
            &url,
            Body::IntroOffer {
                intro: 1000 + u64::from(n),
                nickname: format!("friend{n}"),
                invite,
            },
        );
    }
    let waiting = e[ALICE].data.intros.len();
    assert!(
        waiting <= 5,
        "Finding 4: {waiting} passed-on invites from one contact wait in Alice's state"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
