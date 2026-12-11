//! Two clients talking in-process, including negative cases.
#![allow(clippy::unwrap_used)] // test-only file; helpers are not #[test] fns

use termchat_core::proto::{Body, Envelope};
use termchat_core::{Client, Error, KdfParams, create_file_key};

const FAST: KdfParams = KdfParams {
    m_kib: 64,
    t: 1,
    p: 1,
};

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

/// Alice has Bob's invite and starts a session while Bob is offline.
fn pair() -> (Client, Client) {
    let mut alice = Client::default();
    let mut bob = Client::default();
    let otk = bob.prekeys(0, true).one_time.remove(0);
    alice.add_contact(&bob.identity()).unwrap();
    bob.add_contact(&alice.identity()).unwrap();
    alice.start_session(&ed(&bob), &otk).unwrap();
    (alice, bob)
}

#[test]
fn offline_session_and_reply() {
    let (mut alice, mut bob) = pair();
    let (a, b) = (ed(&alice), ed(&bob));

    let env = alice.encrypt(&b, text("hi bob")).unwrap();
    let got = bob.decrypt(Some(&a), &env).unwrap();
    assert!(
        got.new_session && !got.restarted,
        "a first session is no restart"
    );
    assert_eq!(got.missed, 0);
    assert_eq!(got.body, text("hi bob"));

    let reply = bob.encrypt(&a, text("hi alice")).unwrap();
    assert_eq!(
        alice.decrypt(Some(&b), &reply).unwrap().body,
        text("hi alice")
    );
    let again = alice.encrypt(&b, text("normal message now")).unwrap();
    assert_eq!(again.olm_type, 1);
    assert_eq!(
        bob.decrypt(Some(&a), &again).unwrap().body,
        text("normal message now")
    );
}

#[test]
fn tampered_ciphertext_is_rejected() {
    let (mut alice, mut bob) = pair();
    let (a, b) = (ed(&alice), ed(&bob));
    let env = alice.encrypt(&b, text("x")).unwrap();
    for i in (0..env.body.len()).step_by(13) {
        let mut bad = env.clone();
        bad.body[i] ^= 1;
        assert!(bob.decrypt(Some(&a), &bad).is_err(), "byte {i}");
    }
    // The original still decrypts: failed attempts did not corrupt state.
    assert!(bob.decrypt(Some(&a), &env).is_ok());
}

#[test]
fn replay_is_rejected() {
    let (mut alice, mut bob) = pair();
    let (a, b) = (ed(&alice), ed(&bob));
    let env = alice.encrypt(&b, text("once")).unwrap();
    bob.decrypt(Some(&a), &env).unwrap();
    assert!(bob.decrypt(Some(&a), &env).is_err());
}

#[test]
fn dropped_and_reordered_messages_are_detected() {
    let (mut alice, mut bob) = pair();
    let (a, b) = (ed(&alice), ed(&bob));
    let m: Vec<Envelope> = (1..=4)
        .map(|i| alice.encrypt(&b, text(&i.to_string())).unwrap())
        .collect();

    assert_eq!(bob.decrypt(Some(&a), &m[0]).unwrap().missed, 0);
    assert_eq!(bob.decrypt(Some(&a), &m[3]).unwrap().missed, 2);
    let late = bob.decrypt(Some(&a), &m[1]).unwrap();
    assert_eq!((late.body, late.missed), (text("2"), 1));
}

#[test]
fn wrong_recipient_and_sender_are_rejected() {
    let (mut alice, mut bob) = pair();
    let (a, b) = (ed(&alice), ed(&bob));
    let env = alice.encrypt(&b, text("x")).unwrap();

    // Relay puts it in someone else's queue: not for them.
    let mut carol_side = Client::default();
    carol_side.add_contact(&alice.identity()).unwrap();
    assert!(carol_side.decrypt(Some(&a), &env).is_err());

    // Relay claims the message came from someone else.
    let carol = Client::default();
    assert!(bob.decrypt(Some(&ed(&carol)), &env).is_err());
}

#[test]
fn stranger_needs_valid_contact_request() {
    let mut bob = Client::default();
    let mut carol = Client::default();
    let (b, c) = (ed(&bob), ed(&carol));
    let mut keys = bob.prekeys(0, true).one_time;
    carol.add_contact(&bob.identity()).unwrap();

    // Plain text from a stranger is refused.
    carol.start_session(&b, &keys.remove(0)).unwrap();
    let env = carol.encrypt(&b, text("hello?")).unwrap();
    assert_eq!(bob.decrypt(Some(&c), &env), Err(Error::UnknownSender));

    // A contact request with someone else's identity is refused.
    let alice = Client::default();
    carol.start_session(&b, &keys.remove(0)).unwrap();
    let forged = Body::ContactRequest {
        identity: alice.identity(),
        nickname: "alice".into(),
        note: "it's alice".into(),
    };
    let env = carol.encrypt(&b, forged).unwrap();
    assert_eq!(bob.decrypt(Some(&c), &env), Err(Error::SenderMismatch));
    // Relay re-labels it as Alice: still refused (the one-time key is already spent).
    assert!(bob.decrypt(Some(&ed(&alice)), &env).is_err());
    assert_eq!(bob.is_request(&ed(&alice)), None);

    // A genuine request lands in requests.
    carol.start_session(&b, &keys.remove(0)).unwrap();
    let req = Body::ContactRequest {
        identity: carol.identity(),
        nickname: "carol".into(),
        note: "hi".into(),
    };
    let env = carol.encrypt(&b, req).unwrap();
    assert!(bob.decrypt(Some(&c), &env).unwrap().new_session);
    assert_eq!(bob.is_request(&c), Some(true));
    assert_eq!(bob.nickname(&c), Some("carol"));
    bob.add_contact(&carol.identity()).unwrap();
    assert_eq!(bob.is_request(&c), Some(false));

    // Bob answers with his nickname; it survives a reload on Carol's side.
    let env = bob
        .encrypt(
            &c,
            Body::ContactAccept {
                nickname: "bob".into(),
            },
        )
        .unwrap();
    carol.decrypt(Some(&b), &env).unwrap();
    let key = create_file_key(b"pw", FAST).unwrap();
    let carol = Client::load(b"pw", &carol.save(&key, "").unwrap())
        .unwrap()
        .0;
    assert_eq!(carol.nickname(&b), Some("bob"));
}

#[test]
fn forged_prekey_and_identity_are_rejected() {
    let mut alice = Client::default();
    let mut bob = Client::default();
    let mut otk = bob.prekeys(0, false).one_time.remove(0);
    alice.add_contact(&bob.identity()).unwrap();
    otk.key[0] ^= 1;
    assert_eq!(
        alice.start_session(&ed(&bob), &otk),
        Err(Error::BadSignature)
    );

    let mut id = bob.identity();
    id.curve25519 = alice.identity().curve25519;
    assert_eq!(Client::default().add_contact(&id), Err(Error::BadSignature));
}

#[test]
fn prekeys_top_up_only_below_half() {
    let mut bob = Client::default();
    let first = bob.prekeys(0, true);
    assert_eq!(first.one_time.len(), 50);
    assert!(first.fallback.is_some());
    let none = bob.prekeys(30, false);
    assert!(none.one_time.is_empty() && none.fallback.is_none());
    assert_eq!(bob.prekeys(10, false).one_time.len(), 40);
}

#[test]
fn state_survives_save_and_load() {
    let (mut alice, bob) = pair();
    let (a, b) = (ed(&alice), ed(&bob));
    let first = alice.encrypt(&b, text("before restart")).unwrap();

    let file = bob
        .save(&create_file_key(b"bob pw", FAST).unwrap(), "bob settings")
        .unwrap();
    assert!(matches!(
        Client::load(b"nope", &file),
        Err(Error::WrongPassword)
    ));
    let (mut bob, _, app) = Client::load(b"bob pw", &file).unwrap();
    assert_eq!(app.as_str(), "bob settings");
    assert_eq!(ed(&bob), b);

    assert_eq!(
        bob.decrypt(Some(&a), &first).unwrap().body,
        text("before restart")
    );
    let file = alice
        .save(&create_file_key(b"alice pw", FAST).unwrap(), "")
        .unwrap();
    let mut alice = Client::load(b"alice pw", &file).unwrap().0;
    let second = alice.encrypt(&b, text("after restart")).unwrap();
    let got = bob.decrypt(Some(&a), &second).unwrap();
    assert_eq!((got.body, got.missed), (text("after restart"), 0));
}

#[test]
fn identity_restored_from_backup_talks_again() {
    let (mut alice, mut bob) = pair();
    let (a, b) = (ed(&alice), ed(&bob));
    let env = alice
        .encrypt(&b, text("before the phone fell in the river"))
        .unwrap();
    bob.decrypt(Some(&a), &env).unwrap();

    // Backup holds identity and contacts, no sessions; restored on a new device.
    let backup = alice
        .without_sessions()
        .save(&create_file_key(b"backup pw", FAST).unwrap(), "")
        .unwrap();
    drop(alice);
    let mut alice = Client::load(b"backup pw", &backup).unwrap().0;
    assert_eq!(ed(&alice), a);
    assert!(!alice.has_session(&b));

    // Fresh session from a new one-time key; Bob is told the conversation restarted.
    let otk = bob.prekeys(0, false).one_time.remove(0);
    alice.start_session(&b, &otk).unwrap();
    let env = alice.encrypt(&b, text("new phone, same me")).unwrap();
    let got = bob.decrypt(Some(&a), &env).unwrap();
    assert!(got.new_session);
    assert_eq!(got.body, text("new phone, same me"));
    let reply = bob.encrypt(&a, text("welcome back")).unwrap();
    assert_eq!(
        alice.decrypt(Some(&b), &reply).unwrap().body,
        text("welcome back")
    );
}

#[test]
fn requests_are_flagged_names_stick_and_requests_are_capped() {
    let mut bob = Client::default();
    let b = ed(&bob);
    let keys = bob.prekeys(0, true);
    let mut one_time = keys.one_time;
    let fallback = keys.fallback.unwrap();

    let request = |c: &Client, nick: &str| Body::ContactRequest {
        identity: c.identity(),
        nickname: nick.into(),
        note: String::new(),
    };
    let mut carol = Client::default();
    let c = ed(&carol);
    carol.add_contact(&bob.identity()).unwrap();
    carol.start_session(&b, &one_time.remove(0)).unwrap();
    let env = carol.encrypt(&b, request(&carol, "carol")).unwrap();
    assert!(bob.decrypt(Some(&c), &env).unwrap().request);
    let env = carol.encrypt(&b, text("hidden until accepted")).unwrap();
    assert!(
        bob.decrypt(Some(&c), &env).unwrap().request,
        "still a request"
    );
    // A pending request may correct its name.
    let env = carol.encrypt(&b, request(&carol, "Carol")).unwrap();
    bob.decrypt(Some(&c), &env).unwrap();
    assert_eq!(bob.nickname(&c), Some("Carol"));

    bob.add_contact(&carol.identity()).unwrap();
    let env = carol.encrypt(&b, text("now visible")).unwrap();
    assert!(!bob.decrypt(Some(&c), &env).unwrap().request);
    // After acceptance the name no longer changes from the network.
    let env = carol
        .encrypt(
            &b,
            Body::ContactAccept {
                nickname: "Alice".into(),
            },
        )
        .unwrap();
    bob.decrypt(Some(&c), &env).unwrap();
    let env = carol.encrypt(&b, request(&carol, "Alice")).unwrap();
    bob.decrypt(Some(&c), &env).unwrap();
    assert_eq!(bob.nickname(&c), Some("Carol"));

    // Carol is accepted, so 50 strangers fill the pending slots; the 51st is refused.
    for i in 0..51 {
        let mut s = Client::default();
        s.add_contact(&bob.identity()).unwrap();
        let key = one_time.pop().unwrap_or_else(|| fallback.clone());
        s.start_session(&b, &key).unwrap();
        let env = s.encrypt(&b, request(&s, "stranger")).unwrap();
        let got = bob.decrypt(Some(&ed(&s)), &env);
        match i {
            0..50 => assert!(got.is_ok(), "stranger {i}"),
            _ => assert_eq!(got, Err(Error::TooManyRequests)),
        }
    }
}

#[test]
fn exported_identity_keeps_keys_and_sessions() {
    let (mut alice, mut bob) = pair();
    let env = alice.encrypt(&ed(&bob), text("before")).unwrap();
    bob.decrypt(Some(&ed(&alice)), &env).unwrap();
    let mut bob2 = Client::import(&bob.export().unwrap()).unwrap();
    assert_eq!(bob2.identity(), bob.identity());
    let env = alice.encrypt(&ed(&bob), text("after")).unwrap();
    assert!(matches!(
        bob2.decrypt(Some(&ed(&alice)), &env).unwrap().body,
        Body::Text { text, .. } if text == "after"
    ));
    assert!(Client::import("{}").is_err());
}

/// Alice starts a session on Bob's fallback key, which stays in his account.
fn on_fallback(alice: &mut Client, bob: &Client, key: &termchat_core::proto::SignedKey) {
    alice.start_session(&ed(bob), key).unwrap();
}

#[test]
fn replay_on_a_fallback_key_session_is_rejected() {
    let mut alice = Client::default();
    let mut bob = Client::default();
    let fallback = bob.prekeys(0, true).fallback.unwrap();
    alice.add_contact(&bob.identity()).unwrap();
    bob.add_contact(&alice.identity()).unwrap();
    let (a, b) = (ed(&alice), ed(&bob));
    on_fallback(&mut alice, &bob, &fallback);
    let first = alice.encrypt(&b, text("pay 100")).unwrap();
    let second = alice.encrypt(&b, text("and 5 more")).unwrap();
    assert_eq!(bob.decrypt(Some(&a), &first).unwrap().body, text("pay 100"));
    for _ in 0..2 {
        assert_eq!(bob.decrypt(Some(&a), &first), Err(Error::DecryptFailed));
    }
    // The session itself is unharmed, and survives a save.
    let mut bob = Client::import(&bob.export().unwrap()).unwrap();
    assert_eq!(
        bob.decrypt(Some(&a), &second).unwrap().body,
        text("and 5 more")
    );
    assert_eq!(bob.decrypt(Some(&a), &first), Err(Error::DecryptFailed));

    // Five newer sessions push the first one out; it is still not built again.
    for n in 0..5 {
        on_fallback(&mut alice, &bob, &fallback);
        let env = alice.encrypt(&b, text(&n.to_string())).unwrap();
        let got = bob.decrypt(Some(&a), &env).unwrap();
        assert!(got.new_session && got.restarted, "ADR-073");
    }
    assert_eq!(bob.decrypt(Some(&a), &first), Err(Error::DecryptFailed));
}

#[test]
fn replay_does_not_bring_back_a_removed_contact() {
    let mut bob = Client::default();
    let mut carol = Client::default();
    let (b, c) = (ed(&bob), ed(&carol));
    let fallback = bob.prekeys(0, true).fallback.unwrap();
    carol.add_contact(&bob.identity()).unwrap();
    on_fallback(&mut carol, &bob, &fallback);
    let request = Body::ContactRequest {
        identity: carol.identity(),
        nickname: "carol".into(),
        note: String::new(),
    };
    let env = carol.encrypt(&b, request).unwrap();
    assert!(bob.decrypt(Some(&c), &env).unwrap().request);
    bob.remove_contact(&c);
    assert_eq!(bob.decrypt(Some(&c), &env), Err(Error::DecryptFailed));
    assert_eq!(bob.is_request(&c), None);
    // A backup carries the list along with the fallback key.
    let mut restored = bob.without_sessions();
    assert_eq!(restored.decrypt(Some(&c), &env), Err(Error::DecryptFailed));

    // The relay names Carol as the sender of 200 sessions of its own: they
    // count against the key that built them, and Carol's entry stays.
    let mut mallory = Client::default();
    mallory.add_contact(&bob.identity()).unwrap();
    for n in 0..201 {
        on_fallback(&mut mallory, &bob, &fallback);
        let fake = mallory.encrypt(&b, text(&n.to_string())).unwrap();
        assert!(bob.decrypt(Some(&c), &fake).is_err());
    }
    assert_eq!(bob.decrypt(Some(&c), &env), Err(Error::DecryptFailed));
}

fn request(c: &Client, nick: &str) -> Body {
    Body::ContactRequestV2 {
        identity: c.identity(),
        nickname: nick.into(),
        note: String::new(),
        code: [7; 16],
    }
}

#[test]
fn invite_queue_takes_requests_and_finds_the_sender() {
    let mut bob = Client::default();
    let b = ed(&bob);
    let mut keys = bob.prekeys(0, true).one_time;
    let mut carol = Client::default();
    let c = ed(&carol);
    carol.add_contact(&bob.identity()).unwrap();
    carol.start_session(&b, &keys.remove(0)).unwrap();

    // In the invite queue nobody names the sender; the request does.
    let env = carol.encrypt(&b, request(&carol, "carol")).unwrap();
    let got = bob.decrypt(None, &env).unwrap();
    assert_eq!((got.sender, got.request, got.new_session), (c, true, true));
    // Her next messages, all pre-key until Bob answers, find her by key.
    let env = carol
        .encrypt(
            &b,
            Body::QueueOffer {
                relay_url: "wss://relay.example.org/".into(),
                onion_url: None,
                send_id: [3; 16],
            },
        )
        .unwrap();
    assert_eq!(env.olm_type, 0);
    let got = bob.decrypt(None, &env).unwrap();
    assert_eq!((got.sender, got.new_session), (c, false));

    // Once Bob answered, Carol's messages are normal ones: never read from
    // the invite queue, only from her own.
    bob.add_contact(&carol.identity()).unwrap();
    let hi = bob.encrypt(&c, text("hi")).unwrap();
    carol.decrypt(Some(&b), &hi).unwrap();
    let env = carol.encrypt(&b, text("normal")).unwrap();
    assert_eq!(env.olm_type, 1);
    assert_eq!(bob.decrypt(None, &env), Err(Error::UnknownSender));
    assert_eq!(bob.decrypt(Some(&c), &env).unwrap().body, text("normal"));
}

#[test]
fn invite_queue_stranger_cannot_name_a_contact() {
    let (mut alice, mut bob) = pair();
    let (a, b) = (ed(&alice), ed(&bob));
    let env = alice.encrypt(&b, text("hi")).unwrap();
    bob.decrypt(Some(&a), &env).unwrap();
    let mut keys = bob.prekeys(0, false).one_time;

    // Mallory writes to Bob's invite queue claiming Alice's identity.
    let mut mallory = Client::default();
    mallory.add_contact(&bob.identity()).unwrap();
    mallory.start_session(&b, &keys.remove(0)).unwrap();
    let forged = mallory.encrypt(&b, request(&alice, "alice")).unwrap();
    assert_eq!(bob.decrypt(None, &forged), Err(Error::SenderMismatch));
    // Plain text from a stranger in the invite queue: refused too.
    mallory.start_session(&b, &keys.remove(0)).unwrap();
    let env = mallory.encrypt(&b, text("hello?")).unwrap();
    assert_eq!(bob.decrypt(None, &env), Err(Error::UnknownSender));
    assert_eq!(bob.nickname(&a), None, "Alice untouched");
}

#[test]
fn a_known_contact_asking_again_joins_its_old_entry() {
    // ADR-023: after the switch to queues, contacts exchange invites again.
    // A request from a key Bob already has is that contact, not a new one.
    let (mut alice, mut bob) = pair();
    let (a, b) = (ed(&alice), ed(&bob));
    let accept = Body::ContactAccept {
        nickname: "alice".into(),
    };
    let env = alice.encrypt(&b, accept).unwrap();
    bob.decrypt(Some(&a), &env).unwrap();

    let otk = bob.one_time_keys(1).remove(0);
    alice.start_session(&b, &otk).unwrap();
    let env = alice.encrypt(&b, request(&alice, "someone else")).unwrap();
    let got = bob.decrypt(None, &env).unwrap();
    assert_eq!((got.sender, got.request, got.new_session), (a, false, true));
    assert_eq!(bob.nickname(&a), Some("alice"), "the name does not change");
}

#[test]
fn contact_queue_keys_are_fresh_and_signed() {
    let mut bob = Client::default();
    let all = bob.prekeys(0, true);
    let two = bob.one_time_keys(2);
    assert_eq!(two.len(), 2);
    assert!(
        two.iter()
            .all(|k| all.one_time.iter().all(|o| o.key != k.key))
    );
    assert_ne!(two[0].key, two[1].key);
    // Not handed out again with the invite queue's next top-up.
    assert!(
        bob.prekeys(0, false)
            .one_time
            .iter()
            .all(|k| !two.contains(k))
    );
    let mut alice = Client::default();
    alice.add_contact(&bob.identity()).unwrap();
    alice.start_session(&ed(&bob), &two[0]).unwrap();
}

/// ADR-047: the relay paces bodies over `MEDIUM_BODY_BYTES` with document
/// parts. A text in the 512 or 4096 bucket must stay under it, pre-key
/// message or not, and one in the 16 KiB bucket must be over it.
#[test]
fn medium_body_bytes_splits_the_buckets() {
    use termchat_core::proto::MEDIUM_BODY_BYTES;
    let (mut alice, mut bob) = pair();
    let (a, b) = (ed(&alice), ed(&bob));
    let first = alice.encrypt(&b, text("hi")).unwrap();
    bob.decrypt(Some(&a), &first).unwrap();
    for len in (0..=16_000).step_by(100) {
        let t = text(&"x".repeat(len));
        let pre_key = alice.encrypt(&b, t.clone()).unwrap();
        let normal = bob.encrypt(&a, t).unwrap();
        assert_eq!((pre_key.olm_type, normal.olm_type), (0, 1));
        for env in [pre_key, normal] {
            let n = env.body.len();
            assert!(
                !(6 * 1024..=16 * 1024).contains(&n),
                "{len} chars: {n} bytes"
            );
        }
    }
    assert!((6 * 1024..16 * 1024).contains(&MEDIUM_BODY_BYTES));
}
