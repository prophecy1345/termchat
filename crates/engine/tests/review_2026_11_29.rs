//! Regression tests of the security review of 2026-11-29 (0.40.0, `dc41769`),
//! from its proofs of concept in `docs/security/poc/review-2026-11-29.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only file

use std::path::Path;
use std::time::{Duration, Instant};

use termchat_core::proto::{Envelope, ServerFrame, VERSION};
use termchat_engine::engine::Link;
use termchat_engine::{Engine, Event, Setup};
use termchat_relay::{Config, Limits};
use tokio::net::TcpListener;

const PASSWORD: &str = "correct horse battery staple violin";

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

/// Finding 1 (ADR-046 amendment 4). Someone who holds nothing but Alice's
/// invite writes one envelope to her invite queue: an Olm pre-key message
/// whose plaintext is `Body::Note` inside itself 16 000 times, one byte a
/// level, in the 16 KiB bucket. It is refused like any malformed message;
/// on `dc41769` the process died of a stack overflow.
#[tokio::test(flavor = "multi_thread")]
async fn finding_1_a_strangers_nested_note_does_not_kill_the_app() {
    use vodozemac::Curve25519PublicKey;
    use vodozemac::olm::{Account, SessionConfig};

    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-1129-1-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut alice = engine(&dir, "alice", &url);
    let deadline = Instant::now() + Duration::from_secs(40);
    while alice.data.invite_queue.is_none() {
        assert!(Instant::now() < deadline, "timed out");
        while let Ok(ev) = alice.events.try_recv() {
            alice.on_relay(ev);
        }
        alice.tick();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let attacker = Account::new();
    let me = alice.core().identity();
    let prekey = alice.core().one_time_keys(1).remove(0);
    let mut session = attacker
        .create_outbound_session(
            SessionConfig::version_1(),
            Curve25519PublicKey::from_bytes(me.curve25519),
            Curve25519PublicKey::from_bytes(prekey.key),
        )
        .unwrap();
    // `Inner`: sender, recipient, seq, then the body's kind; 42 is `Note`.
    let mut plain = vec![7u8; 32];
    plain.extend(me.ed25519);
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
    let recv_id = alice.data.invite_queue.as_ref().unwrap().recv_id;
    let link = Link {
        who: me.ed25519,
        relay: url.clone(),
    };
    let frame = ServerFrame::Deliver {
        recv_id,
        relay_id: u64::MAX,
        envelope,
    };
    alice.on_relay((link, Event::Frame(frame)));

    // Reached only if the app is still alive; nothing was added.
    assert!(alice.data.contacts.iter().all(|c| c.notes));
    std::fs::remove_dir_all(&dir).unwrap();
}
