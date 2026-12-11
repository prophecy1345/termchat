//! State saved by an older release still opens and its sessions go on, so a
//! vodozemac bump that stops reading old pickles fails here, not on phones.
#![allow(clippy::unwrap_used)] // test-only file

use termchat_core::Client;
use termchat_core::proto::Body;

const G: [u8; 16] = [7; 16];

fn text(s: &str) -> Body {
    Body::Text {
        sent_at: 0,
        expires_in: None,
        text: s.into(),
    }
}

fn ed(c: &Client) -> [u8; 32] {
    c.identity().ed25519
}

/// Alice and Bob with a one-to-one session used both ways and a group both
/// read, as `Client::export` wrote them in 0.70.0 (vodozemac 0.11.2).
const ALICE: &str = include_str!("data/state-0.70.0/alice.json");
const BOB: &str = include_str!("data/state-0.70.0/bob.json");

#[test]
fn state_from_0_70_0_keeps_both_sessions_going() {
    let mut alice = Client::import(ALICE).unwrap();
    let mut bob = Client::import(BOB).unwrap();
    let (a, b) = (ed(&alice), ed(&bob));

    let env = alice.encrypt(&b, text("after the update")).unwrap();
    assert_eq!(env.olm_type, 1, "the old session is reused, not restarted");
    let got = bob.decrypt(Some(&a), &env).unwrap();
    assert_eq!(
        (got.body, got.new_session),
        (text("after the update"), false)
    );
    let reply = bob.encrypt(&a, text("still here")).unwrap();
    assert_eq!(
        alice.decrypt(Some(&b), &reply).unwrap().body,
        text("still here")
    );

    let bytes = alice.group_encrypt(G, text("group too")).unwrap();
    assert_eq!(
        bob.group_decrypt(&G, &bytes).unwrap(),
        (a, text("group too"))
    );
    let bytes = bob.group_encrypt(G, text("and back")).unwrap();
    assert_eq!(
        alice.group_decrypt(&G, &bytes).unwrap(),
        (b, text("and back"))
    );
}

/// Writes a new fixture. Run on the release tag being frozen:
/// `cargo test -p termchat-core --test old_state -- --ignored`, then copy
/// `target/old-state/*.json` to `tests/data/state-<version>/`.
#[test]
#[ignore]
fn write_fixture() {
    let mut alice = Client::default();
    let mut bob = Client::default();
    let otk = bob.prekeys(0, true).one_time.remove(0);
    alice.add_contact(&bob.identity()).unwrap();
    bob.add_contact(&alice.identity()).unwrap();
    alice.start_session(&ed(&bob), &otk).unwrap();
    let (a, b) = (ed(&alice), ed(&bob));
    let env = alice.encrypt(&b, text("hi")).unwrap();
    bob.decrypt(Some(&a), &env).unwrap();
    let env = bob.encrypt(&a, text("hi back")).unwrap();
    alice.decrypt(Some(&b), &env).unwrap();

    let ka = alice.group_start(G, 0).unwrap();
    let kb = bob.group_start(G, 0).unwrap();
    alice.group_member_key(&G, b, &kb).unwrap();
    bob.group_member_key(&G, a, &ka).unwrap();
    let bytes = alice.group_encrypt(G, text("group")).unwrap();
    bob.group_decrypt(&G, &bytes).unwrap();

    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/old-state");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("alice.json"), alice.export().unwrap().as_bytes()).unwrap();
    std::fs::write(dir.join("bob.json"), bob.export().unwrap().as_bytes()).unwrap();
}
