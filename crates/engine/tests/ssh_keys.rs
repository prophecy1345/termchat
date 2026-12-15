//! ADR-082: who gets "Add to authorized_keys" for an SSH key in a message.
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only file

use std::path::Path;
use std::time::{Duration, Instant};

use termchat_engine::engine::NOTES_KEY;
use termchat_engine::ssh::Offer;
use termchat_engine::{Engine, Setup};
use termchat_relay::{Config, Limits};
use tokio::net::TcpListener;

const PASSWORD: &str = "correct horse battery staple violin";
const KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAII2Iasfo7+3nM55javU7sVWd2KzuQIHoyo5mFi+SDHvU bob@laptop";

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

async fn pump(a: &mut Engine, b: &mut Engine, done: impl Fn(&Engine, &Engine) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done(a, b) {
        assert!(Instant::now() < deadline, "timed out");
        tokio::select! {
            Some(ev) = a.events.recv() => a.on_relay(ev),
            Some(ev) = b.events.recv() => b.on_relay(ev),
            () = tokio::time::sleep(Duration::from_millis(50)) => {}
        }
        a.tick();
        b.tick();
    }
}

async fn settle(a: &mut Engine, b: &mut Engine) {
    let until = Instant::now() + Duration::from_secs(1);
    pump(a, b, |_, _| Instant::now() > until).await;
}

/// Chat `i`'s message with `text`, if it arrived.
fn at(e: &Engine, i: usize, text: &str) -> Option<usize> {
    e.data.contacts[i]
        .messages
        .iter()
        .position(|m| m.text == text)
}

fn peer(e: &Engine) -> usize {
    e.data.contacts.iter().position(|c| !c.notes).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn keys_are_offered_only_from_verified_contacts_and_notes() {
    let dir = std::env::temp_dir().join(format!("termchat-ssh-{}", std::process::id()));
    let url = start_relay().await;
    std::fs::create_dir_all(&dir).unwrap();
    let mut alice = engine(&dir, "alice", &url);
    let mut bob = engine(&dir, "bob", &url);
    pump(&mut alice, &mut bob, |a, _| a.data.invite_queue.is_some()).await;
    settle(&mut alice, &mut bob).await;
    bob.add(&alice.invite().unwrap(), false).unwrap();
    pump(&mut alice, &mut bob, |a, _| {
        a.data.contacts.iter().any(|c| !c.notes)
    })
    .await;
    settle(&mut alice, &mut bob).await;

    // A request: nothing, not even the way to verify.
    let (a, b) = (peer(&alice), peer(&bob));
    let knock = format!("hello\n{KEY}");
    bob.send(b, &knock).unwrap();
    settle(&mut alice, &mut bob).await;
    // A request's text may wait for the accept; while it is a request, never.
    assert!(
        alice
            .signature_contact(&alice.data.contacts[a].key)
            .is_none()
    );
    if let Some(m) = at(&alice, a, &knock) {
        assert_eq!(alice.ssh_offer(a, m), Offer::None);
    }

    alice.accept(a);
    pump(&mut alice, &mut bob, |a, b| {
        a.rich(peer(a)) && b.rich(peer(b))
    })
    .await;
    let text = format!("my laptop:\n{KEY}");
    bob.send(b, &text).unwrap();
    pump(&mut alice, &mut bob, |a, _| at(a, peer(a), &text).is_some()).await;
    let m = at(&alice, a, &text).unwrap();
    assert_eq!(alice.ssh_offer(a, m), Offer::Verify);

    alice.edit(a, |c| c.verified = true);
    let Offer::Keys(keys) = alice.ssh_offer(a, m) else {
        panic!("a verified contact's key is offered");
    };
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].line(), KEY);
    // Our own message to them is not theirs to vouch for.
    alice.send(a, KEY).unwrap();
    assert_eq!(alice.ssh_offer(a, at(&alice, a, KEY).unwrap()), Offer::None);
    // Plain text offers nothing, out-of-range rows neither.
    bob.send(b, "no keys here").unwrap();
    pump(&mut alice, &mut bob, |a, _| {
        at(a, peer(a), "no keys here").is_some()
    })
    .await;
    assert_eq!(
        alice.ssh_offer(a, at(&alice, a, "no keys here").unwrap()),
        Offer::None
    );
    assert_eq!(alice.ssh_offer(a, usize::MAX), Offer::None);
    assert_eq!(alice.ssh_offer(usize::MAX, 0), Offer::None);

    // Notes: our own devices, our own keys.
    let n = alice.index(&NOTES_KEY).unwrap();
    alice.send(n, KEY).unwrap();
    assert!(matches!(
        alice.ssh_offer(n, at(&alice, n, KEY).unwrap()),
        Offer::Keys(_)
    ));
    let _ = std::fs::remove_dir_all(&dir);
}
