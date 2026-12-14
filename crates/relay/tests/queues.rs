//! The relay over a real WebSocket: queues, no logins, no senders (ADR-023).
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only file

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use termchat_proto::{
    ClientFrame, Envelope, ErrorCode, QueueId, QueueToken, ServerFrame, SignedKey, VERSION,
};
use termchat_relay::{Config, Limits, Rate};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

const WAIT: Duration = Duration::from_secs(5);

async fn start(limits: Limits) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://127.0.0.1:{}/", listener.local_addr().unwrap().port());
    let config = Config {
        trust_proxy: false,
        trusted_proxies: Vec::new(),
        db: None,
        reports: None,
        limits,
    };
    tokio::spawn(termchat_relay::serve(listener, None, config));
    url
}

struct Ws(WebSocketStream<MaybeTlsStream<TcpStream>>);

impl Ws {
    async fn raw(url: &str) -> Self {
        Self(tokio_tungstenite::connect_async(url).await.unwrap().0)
    }

    async fn new(url: &str) -> Self {
        let mut ws = Self::raw(url).await;
        ws.send(ClientFrame::Hello { version: VERSION }).await;
        ws
    }

    async fn send(&mut self, f: ClientFrame) {
        self.0
            .send(Message::Binary(f.encode().into()))
            .await
            .unwrap();
    }

    async fn bytes(&mut self) -> Vec<u8> {
        loop {
            match tokio::time::timeout(WAIT, self.0.next()).await.unwrap() {
                Some(Ok(Message::Binary(b))) => return b.to_vec(),
                Some(Ok(_)) => {}
                other => panic!("connection ended: {other:?}"),
            }
        }
    }

    async fn recv(&mut self) -> ServerFrame {
        ServerFrame::decode(&self.bytes().await).unwrap()
    }

    /// No frame arrives for a moment. Pings are the relay's keepalive, not
    /// frames: its first one comes right after connecting.
    async fn quiet(&mut self) {
        let until = tokio::time::Instant::now() + Duration::from_millis(300);
        loop {
            match tokio::time::timeout_at(until, self.0.next()).await {
                Err(_) => return,
                Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => {}
                next => panic!("unexpected {next:?}"),
            }
        }
    }

    async fn create(&mut self) -> Queue {
        self.send(ClientFrame::CreateQueue).await;
        let ServerFrame::QueueCreated {
            recv_id,
            send_id,
            token,
        } = self.recv().await
        else {
            panic!("no queue");
        };
        assert_ne!(recv_id, send_id);
        Queue {
            recv_id,
            send_id,
            token,
        }
    }

    /// Subscribes and returns the stored envelopes, which come before the key count.
    async fn subscribe(&mut self, q: &Queue) -> Vec<(u64, Envelope)> {
        self.send(ClientFrame::Subscribe {
            recv_id: q.recv_id,
            token: q.token,
        })
        .await;
        assert_eq!(
            self.recv().await,
            ServerFrame::Subscribed { recv_id: q.recv_id }
        );
        let mut out = Vec::new();
        loop {
            match self.recv().await {
                ServerFrame::Deliver {
                    recv_id,
                    relay_id,
                    envelope,
                } => {
                    assert_eq!(recv_id, q.recv_id);
                    out.push((relay_id, envelope));
                }
                ServerFrame::KeyCount { recv_id, .. } => {
                    assert_eq!(recv_id, q.recv_id);
                    return out;
                }
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    async fn put(&mut self, client_id: u64, send_id: QueueId, n: u8) -> ServerFrame {
        self.send(ClientFrame::Send {
            client_id,
            send_id,
            envelope: env(n),
        })
        .await;
        self.recv().await
    }
}

#[derive(Clone, Copy)]
struct Queue {
    recv_id: QueueId,
    send_id: QueueId,
    token: QueueToken,
}

fn env(n: u8) -> Envelope {
    Envelope {
        version: VERSION,
        olm_type: 1,
        body: vec![n; 64],
    }
}

fn err(client_id: Option<u64>, code: ErrorCode) -> ServerFrame {
    ServerFrame::Error { client_id, code }
}

#[tokio::test]
async fn a_version_1_client_reads_unsupported_version() {
    let url = start(Limits::default()).await;
    let mut old = Ws::raw(&url).await;
    old.send(ClientFrame::Hello { version: 1 }).await;
    // Version 1's `ServerFrame::Error { client_id: None, code: UnsupportedVersion }`.
    assert_eq!(old.bytes().await, [7, 0, 0]);
}

#[tokio::test]
async fn anyone_with_the_send_id_writes_and_only_the_owner_reads() {
    let url = start(Limits::default()).await;
    let mut alice = Ws::new(&url).await;
    let q = alice.create().await;
    assert!(alice.subscribe(&q).await.is_empty());

    // Bob never logs in and never says who he is.
    let mut bob = Ws::new(&url).await;
    assert_eq!(
        bob.put(1, q.send_id, 5).await,
        ServerFrame::Accepted { client_id: 1 }
    );
    let ServerFrame::Deliver {
        recv_id, envelope, ..
    } = alice.recv().await
    else {
        panic!("no delivery");
    };
    assert_eq!((recv_id, envelope), (q.recv_id, env(5)));

    // The recv_id does not work as an address, nor does an unknown one.
    assert_eq!(
        bob.put(2, q.recv_id, 6).await,
        err(Some(2), ErrorCode::UnknownQueue)
    );
    // Neither does reading without the token.
    bob.send(ClientFrame::Subscribe {
        recv_id: q.recv_id,
        token: [0; 32],
    })
    .await;
    assert_eq!(bob.recv().await, err(None, ErrorCode::UnknownQueue));
    bob.send(ClientFrame::Subscribe {
        recv_id: [9; 16],
        token: q.token,
    })
    .await;
    assert_eq!(
        bob.recv().await,
        err(None, ErrorCode::UnknownQueue),
        "same answer for no queue"
    );
    alice.quiet().await;
}

#[tokio::test]
async fn the_queue_waits_until_acknowledged_by_its_reader() {
    let url = start(Limits::default()).await;
    let mut owner = Ws::new(&url).await;
    let q = owner.create().await;
    let mut writer = Ws::new(&url).await;
    for n in 1..=3 {
        writer.put(u64::from(n), q.send_id, n).await;
    }
    let stored = owner.subscribe(&q).await;
    assert_eq!(
        stored.iter().map(|(_, e)| e.clone()).collect::<Vec<_>>(),
        [env(1), env(2), env(3)]
    );

    // An ack from a connection that does not read the queue is ignored.
    writer
        .send(ClientFrame::Ack {
            recv_id: q.recv_id,
            relay_id: stored[0].0,
        })
        .await;
    owner
        .send(ClientFrame::Ack {
            recv_id: q.recv_id,
            relay_id: stored[1].0,
        })
        .await;
    drop(owner);
    let mut again = Ws::new(&url).await;
    let left: Vec<_> = again
        .subscribe(&q)
        .await
        .into_iter()
        .map(|(_, e)| e)
        .collect();
    assert_eq!(left, [env(1), env(3)]);
}

#[tokio::test]
async fn contact_queue_keys_run_out_instead_of_falling_back() {
    let url = start(Limits::default()).await;
    let mut owner = Ws::new(&url).await;
    let q = owner.create().await;
    owner.subscribe(&q).await;
    let key = |n| SignedKey {
        key: [n; 32],
        signature: [n; 64],
    };
    owner
        .send(ClientFrame::PublishKeys {
            recv_id: q.recv_id,
            token: q.token,
            one_time: vec![key(1), key(2)],
            fallback: None,
        })
        .await;
    assert!(matches!(
        owner.recv().await,
        ServerFrame::KeyCount {
            one_time_left: 2,
            ..
        }
    ));

    let mut contact = Ws::new(&url).await;
    for n in [1, 2] {
        contact
            .send(ClientFrame::ClaimKey { send_id: q.send_id })
            .await;
        assert_eq!(
            contact.recv().await,
            ServerFrame::ClaimedKey {
                send_id: q.send_id,
                key: key(n)
            }
        );
        // The owner hears it, to top the keys up.
        assert!(matches!(owner.recv().await, ServerFrame::KeyCount { .. }));
    }
    contact
        .send(ClientFrame::ClaimKey { send_id: q.send_id })
        .await;
    assert_eq!(contact.recv().await, err(None, ErrorCode::NoKeys));

    // Someone without the token cannot publish keys into the queue.
    contact
        .send(ClientFrame::PublishKeys {
            recv_id: q.recv_id,
            token: [0; 32],
            one_time: vec![key(7)],
            fallback: Some(key(8)),
        })
        .await;
    assert_eq!(contact.recv().await, err(None, ErrorCode::UnknownQueue));
}

#[tokio::test]
async fn a_deleted_queue_takes_nothing_more() {
    let url = start(Limits::default()).await;
    let mut owner = Ws::new(&url).await;
    let q = owner.create().await;
    let mut blocked = Ws::new(&url).await;
    blocked.put(1, q.send_id, 1).await;

    owner
        .send(ClientFrame::DeleteQueue {
            recv_id: q.recv_id,
            token: [0; 32],
        })
        .await;
    assert_eq!(owner.recv().await, err(None, ErrorCode::UnknownQueue));
    owner
        .send(ClientFrame::DeleteQueue {
            recv_id: q.recv_id,
            token: q.token,
        })
        .await;
    assert_eq!(
        owner.recv().await,
        ServerFrame::QueueDeleted { recv_id: q.recv_id }
    );
    assert_eq!(
        blocked.put(2, q.send_id, 2).await,
        err(Some(2), ErrorCode::UnknownQueue)
    );
}

#[tokio::test]
async fn writes_are_limited_per_queue_whoever_writes() {
    let url = start(Limits {
        sends_per_queue: Rate {
            burst: 2.0,
            per_sec: 0.001,
        },
        ..Limits::default()
    })
    .await;
    let mut owner = Ws::new(&url).await;
    let q = owner.create().await;
    let other = owner.create().await;
    // Fresh connections do not get a fresh budget.
    for id in 1..=2 {
        let mut w = Ws::new(&url).await;
        assert_eq!(
            w.put(id, q.send_id, 1).await,
            ServerFrame::Accepted { client_id: id }
        );
    }
    let mut w = Ws::new(&url).await;
    assert_eq!(
        w.put(3, q.send_id, 1).await,
        err(Some(3), ErrorCode::RateLimited)
    );
    assert_eq!(
        w.put(4, other.send_id, 1).await,
        ServerFrame::Accepted { client_id: 4 },
        "other queues are not affected"
    );
}

/// ADR-054: after a refusal, later sends to that queue on that connection
/// are refused alike, without using the budget, until the refused one is
/// accepted; so nothing overtakes it. Other connections are not held.
#[tokio::test]
async fn a_refused_send_holds_later_ones_on_its_connection() {
    let url = start(Limits {
        sends_per_queue: Rate {
            burst: 1.0,
            per_sec: 4.0,
        },
        ..Limits::default()
    })
    .await;
    let mut owner = Ws::new(&url).await;
    let q = owner.create().await;
    let mut w = Ws::new(&url).await;
    let ok = |client_id| ServerFrame::Accepted { client_id };
    assert_eq!(w.put(1, q.send_id, 1).await, ok(1));
    assert_eq!(
        w.put(2, q.send_id, 2).await,
        err(Some(2), ErrorCode::RateLimited)
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    // The budget has one again, yet 3 may not go before 2.
    assert_eq!(
        w.put(3, q.send_id, 3).await,
        err(Some(3), ErrorCode::RateLimited)
    );
    // Another connection is not held.
    let mut other = Ws::new(&url).await;
    assert_eq!(other.put(9, q.send_id, 9).await, ok(9));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        w.put(2, q.send_id, 2).await,
        ok(2),
        "the held refusal used no budget"
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(w.put(3, q.send_id, 3).await, ok(3));
}

/// ADR-055 B: young queues share a pool. Past it a young queue above the
/// fair share takes nothing more, a small one still does; a relay where no
/// queue counts as young is not affected.
#[tokio::test]
async fn young_queues_share_a_pool() {
    for (age, refused) in [(Duration::from_secs(3600), true), (Duration::ZERO, false)] {
        let url = start(Limits {
            fair_share_bytes: 150,
            young_queue_bytes: 250,
            young_queue_age: age,
            ..Limits::default()
        })
        .await;
        let mut owner = Ws::new(&url).await;
        let (a, b) = (owner.create().await, owner.create().await);
        let mut w = Ws::new(&url).await;
        for id in 1..=3 {
            assert_eq!(
                w.put(id, a.send_id, 1).await,
                ServerFrame::Accepted { client_id: id }
            );
        }
        let expect = match refused {
            true => err(Some(4), ErrorCode::QueueFull),
            false => ServerFrame::Accepted { client_id: 4 },
        };
        assert_eq!(w.put(4, a.send_id, 1).await, expect);
        let mut other = Ws::new(&url).await;
        assert_eq!(
            other.put(5, b.send_id, 1).await,
            ServerFrame::Accepted { client_id: 5 },
            "a small queue still takes messages"
        );
    }
}

/// ADR-043 amendment 1, ADR-047: document chunks (any body above 8 KiB)
/// have a budget of their own, so they neither use up nor wait for text's.
#[tokio::test]
async fn parts_are_paced_apart_from_text() {
    let slow = Rate {
        burst: 2.0,
        per_sec: 0.001,
    };
    let url = start(Limits {
        sends_per_queue: slow,
        parts_per_queue: slow,
        ..Limits::default()
    })
    .await;
    let mut owner = Ws::new(&url).await;
    let q = owner.create().await;
    let mut w = Ws::new(&url).await;
    let part = |client_id| ClientFrame::Send {
        client_id,
        send_id: q.send_id,
        envelope: Envelope {
            version: termchat_proto::VERSION,
            olm_type: 1,
            body: vec![7; termchat_proto::MEDIUM_BODY_BYTES + 1],
        },
    };
    for id in 1..=2 {
        w.send(part(id)).await;
        assert_eq!(w.recv().await, ServerFrame::Accepted { client_id: id });
    }
    w.send(part(3)).await;
    assert_eq!(w.recv().await, err(Some(3), ErrorCode::RateLimited));
    // Text still has its whole budget, and then runs out on its own. A new
    // connection: this one now holds sends to the queue (ADR-054).
    let mut w = Ws::new(&url).await;
    for id in 4..=5 {
        assert_eq!(
            w.put(id, q.send_id, 1).await,
            ServerFrame::Accepted { client_id: id }
        );
    }
    assert_eq!(
        w.put(6, q.send_id, 1).await,
        err(Some(6), ErrorCode::RateLimited)
    );
}

/// ADR-050: an invite queue (it has a fallback key) gives parts no budget of
/// their own, and a body costs one send per started 8 KiB.
#[tokio::test]
async fn an_invite_queue_charges_large_envelopes_by_size() {
    let url = start(Limits {
        sends_per_queue: Rate {
            burst: 10.0,
            per_sec: 0.001,
        },
        parts_per_queue: Rate {
            burst: 100.0,
            per_sec: 100.0,
        },
        ..Limits::default()
    })
    .await;
    let mut owner = Ws::new(&url).await;
    let invite = owner.create().await;
    let contact = owner.create().await;
    owner
        .send(ClientFrame::PublishKeys {
            recv_id: invite.recv_id,
            token: invite.token,
            one_time: vec![],
            fallback: Some(SignedKey {
                key: [1; 32],
                signature: [1; 64],
            }),
        })
        .await;
    assert!(matches!(owner.recv().await, ServerFrame::KeyCount { .. }));
    let mut w = Ws::new(&url).await;
    let large = |client_id, send_id| ClientFrame::Send {
        client_id,
        send_id,
        envelope: Envelope {
            body: vec![7; termchat_proto::MAX_BODY_BYTES],
            ..env(1)
        },
    };
    // 68 KiB costs 9 of the 10.
    w.send(large(1, invite.send_id)).await;
    assert_eq!(w.recv().await, ServerFrame::Accepted { client_id: 1 });
    w.send(large(2, invite.send_id)).await;
    assert_eq!(w.recv().await, err(Some(2), ErrorCode::RateLimited));
    // A new connection: this one now holds sends to the invite (ADR-054).
    let mut w = Ws::new(&url).await;
    assert_eq!(
        w.put(3, invite.send_id, 1).await,
        ServerFrame::Accepted { client_id: 3 }
    );
    assert_eq!(
        w.put(4, invite.send_id, 1).await,
        err(Some(4), ErrorCode::RateLimited)
    );
    // A contact queue keeps the parts budget.
    for id in 5..=7 {
        w.send(large(id, contact.send_id)).await;
        assert_eq!(w.recv().await, ServerFrame::Accepted { client_id: id });
    }
}

#[tokio::test]
async fn queue_creation_is_limited_per_ip() {
    let url = start(Limits {
        queues_per_ip: Rate {
            burst: 2.0,
            per_sec: 0.001,
        },
        ..Limits::default()
    })
    .await;
    let mut a = Ws::new(&url).await;
    a.create().await;
    let mut b = Ws::new(&url).await;
    b.create().await;
    b.send(ClientFrame::CreateQueue).await;
    assert_eq!(b.recv().await, err(None, ErrorCode::RateLimited));
}

/// ADR-060: bytes, not only frames, close a connection.
#[tokio::test]
async fn a_connection_over_its_bytes_is_closed() {
    let url = start(Limits {
        bytes_per_connection: Rate {
            burst: 1000.0,
            per_sec: 0.001,
        },
        ..Limits::default()
    })
    .await;
    let mut owner = Ws::new(&url).await;
    let q = owner.create().await;
    let mut w = Ws::new(&url).await;
    let mut n = 0;
    loop {
        n += 1;
        match w.put(n, q.send_id, 1).await {
            ServerFrame::Accepted { .. } => assert!(n < 20, "never closed"),
            other => break assert_eq!(other, err(None, ErrorCode::RateLimited)),
        }
    }
    // Another connection has its own budget.
    Ws::new(&url).await.create().await;
}

/// ADR-060: the IP's budget is not refilled by a reconnect.
#[tokio::test]
async fn an_ip_over_its_bytes_cannot_reconnect() {
    let url = start(Limits {
        // One `CreateQueue` (a single byte), not two. Not full after it,
        // so the cleanup does not forget it.
        bytes_per_ip: Rate {
            burst: 1.5,
            per_sec: 0.001,
        },
        ..Limits::default()
    })
    .await;
    let mut a = Ws::new(&url).await;
    a.create().await;
    a.send(ClientFrame::CreateQueue).await;
    assert_eq!(a.recv().await, err(None, ErrorCode::RateLimited));
    let mut b = Ws::raw(&url).await;
    assert_eq!(b.recv().await, err(None, ErrorCode::RateLimited));
}

/// Audit 2026-12-11, finding 5: a frame that does not decode is paid for
/// before it closes the connection, so the IP cannot retry for free.
#[tokio::test]
async fn a_malformed_frame_costs_the_ip_budget() {
    let url = start(Limits {
        bytes_per_ip: Rate {
            burst: 1.5,
            per_sec: 0.001,
        },
        ..Limits::default()
    })
    .await;
    let mut a = Ws::new(&url).await;
    a.0.send(Message::Binary(vec![0xff].into())).await.unwrap();
    // The relay closes `a` after charging it: wait, or `b` may come first.
    while let Some(Ok(_)) = tokio::time::timeout(WAIT, a.0.next()).await.unwrap() {}
    let mut b = Ws::raw(&url).await;
    assert_eq!(b.recv().await, err(None, ErrorCode::RateLimited));
}

/// Audit 2026-12-11, finding 5: pings count as frames like any other.
#[tokio::test]
async fn a_ping_flood_closes_the_connection() {
    let url = start(Limits {
        frames_per_connection: Rate {
            burst: 3.0,
            per_sec: 0.001,
        },
        ..Limits::default()
    })
    .await;
    let mut w = Ws::new(&url).await;
    for _ in 0..5 {
        w.0.send(Message::Ping(Vec::new().into())).await.unwrap();
    }
    let ended = loop {
        match tokio::time::timeout(WAIT, w.0.next()).await.unwrap() {
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
            Some(Ok(Message::Binary(b))) => {
                assert_eq!(
                    ServerFrame::decode(&b).unwrap(),
                    err(None, ErrorCode::RateLimited)
                );
            }
            _ => break true,
        }
    };
    assert!(ended);
}

/// ADR-060: a connection that keeps sending to queues that do not exist goes.
#[tokio::test]
async fn sends_to_unknown_queues_close_the_connection() {
    let url = start(Limits::default()).await;
    let mut w = Ws::new(&url).await;
    for n in 1..32 {
        assert_eq!(
            w.put(n, [9; 16], 1).await,
            err(Some(n), ErrorCode::UnknownQueue)
        );
    }
    assert_eq!(
        w.put(32, [9; 16], 1).await,
        err(None, ErrorCode::RateLimited)
    );
}

#[tokio::test]
async fn a_lagging_reader_is_cut_off_and_finds_everything_queued() {
    let fast = Rate {
        burst: 1000.0,
        per_sec: 1000.0,
    };
    let url = start(Limits {
        sends_per_queue: fast,
        parts_per_queue: fast,
        bytes_per_connection: Rate::per(64e6, 1.0),
        bytes_per_ip: Rate::per(64e6, 1.0),
        ..Limits::default()
    })
    .await;
    let mut owner = Ws::new(&url).await;
    let q = owner.create().await;
    owner.subscribe(&q).await;
    // The owner reads nothing while far more than its socket buffers and the
    // relay's channel can hold arrives: 400 envelopes of 16 KB, about 6 MB.
    // Small ones would all fit in the buffers and never fill the channel.
    const N: u64 = 400;
    let mut w = Ws::new(&url).await;
    for id in 0..N {
        w.send(ClientFrame::Send {
            client_id: id,
            send_id: q.send_id,
            envelope: Envelope {
                body: vec![1; 16_000],
                ..env(1)
            },
        })
        .await;
        assert_eq!(w.recv().await, ServerFrame::Accepted { client_id: id });
    }
    let (mut ended, mut seen) = (false, 0);
    for _ in 0..N + 100 {
        match tokio::time::timeout(WAIT, owner.0.next()).await.unwrap() {
            Some(Ok(Message::Binary(_))) => seen += 1,
            _ => {
                ended = true;
                break;
            }
        }
    }
    assert!(ended, "the lagging connection was closed");
    assert!(seen < N, "cut off before everything came: {seen} of {N}");
    let mut again = Ws::new(&url).await;
    assert_eq!(again.subscribe(&q).await.len(), N as usize);
}

// ADR-027: a group queue hands each message to every reader's own queue.

struct Group {
    id: QueueId,
    send_id: QueueId,
    token: QueueToken,
}

impl Ws {
    async fn group(&mut self) -> Group {
        self.send(ClientFrame::CreateGroup).await;
        let ServerFrame::GroupCreated {
            group_id,
            send_id,
            token,
        } = self.recv().await
        else {
            panic!("no group");
        };
        Group {
            id: group_id,
            send_id,
            token,
        }
    }

    async fn reader(&mut self, g: &Group) -> Queue {
        self.send(ClientFrame::AddReader {
            group_id: g.id,
            token: g.token,
        })
        .await;
        let ServerFrame::ReaderAdded {
            group_id,
            recv_id,
            send_id,
            token,
        } = self.recv().await
        else {
            panic!("no reader");
        };
        assert_eq!(group_id, g.id);
        Queue {
            recv_id,
            send_id,
            token,
        }
    }
}

#[tokio::test]
async fn a_group_message_reaches_every_reader_until_each_acknowledges() {
    let url = start(Limits::default()).await;
    let mut admin = Ws::new(&url).await;
    let g = admin.group().await;
    let (r1, r2) = (admin.reader(&g).await, admin.reader(&g).await);

    let mut member = Ws::new(&url).await;
    assert_eq!(
        member.put(1, g.send_id, 7).await,
        ServerFrame::Accepted { client_id: 1 }
    );

    let mut one = Ws::new(&url).await;
    let got = one.subscribe(&r1).await;
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].1, env(7));
    one.send(ClientFrame::Ack {
        recv_id: r1.recv_id,
        relay_id: got[0].0,
    })
    .await;
    one.quiet().await;
    // Acknowledged by the first reader, still there for the second.
    let mut two = Ws::new(&url).await;
    assert_eq!(two.subscribe(&r2).await.len(), 1);
    drop(one);
    let mut again = Ws::new(&url).await;
    assert!(
        again.subscribe(&r1).await.is_empty(),
        "acked once is gone for that reader only"
    );

    // A reader's own send_id reaches that reader alone.
    assert_eq!(
        member.put(2, r2.send_id, 9).await,
        ServerFrame::Accepted { client_id: 2 }
    );
    let ServerFrame::Deliver { envelope, .. } = two.recv().await else {
        panic!("no direct message");
    };
    assert_eq!(envelope, env(9));
    again.quiet().await;
}

/// ADR-075: the group's own pace decides; a reader whose own bucket is
/// empty still gets every group message, and direct writes stay paced.
#[tokio::test]
async fn group_fan_out_does_not_pace_each_reader() {
    let url = start(Limits {
        sends_per_queue: Rate {
            burst: 2.0,
            per_sec: 0.001,
        },
        ..Limits::default()
    })
    .await;
    let mut admin = Ws::new(&url).await;
    let g = admin.group().await;
    let r = admin.reader(&g).await;
    let mut member = Ws::new(&url).await;
    // Empty the reader's own bucket with direct writes.
    for id in 1..=2 {
        assert_eq!(
            member.put(id, r.send_id, 1).await,
            ServerFrame::Accepted { client_id: id }
        );
    }
    assert!(matches!(
        member.put(3, r.send_id, 1).await,
        ServerFrame::Error {
            code: ErrorCode::RateLimited,
            ..
        }
    ));
    for id in 4..=5 {
        assert_eq!(
            member.put(id, g.send_id, 7).await,
            ServerFrame::Accepted { client_id: id }
        );
    }
    let mut reader = Ws::new(&url).await;
    assert_eq!(reader.subscribe(&r).await.len(), 4, "2 direct, 2 group");
}

/// ADR-075 amendment 1: a group write over the cap is refused, stored for
/// no reader and paid with no token; a direct write that size still goes.
#[tokio::test]
async fn an_oversized_group_write_is_refused_before_fan_out() {
    let url = start(Limits {
        sends_per_queue: Rate {
            burst: 1.0,
            per_sec: 0.001,
        },
        ..Limits::default()
    })
    .await;
    let mut admin = Ws::new(&url).await;
    let g = admin.group().await;
    let r = admin.reader(&g).await;
    let mut member = Ws::new(&url).await;
    let big = Envelope {
        body: vec![7; termchat_proto::MAX_GROUP_BODY_BYTES + 1],
        ..env(7)
    };
    for (id, to) in [(1, g.send_id), (2, r.send_id)] {
        member
            .send(ClientFrame::Send {
                client_id: id,
                send_id: to,
                envelope: big.clone(),
            })
            .await;
    }
    assert_eq!(member.recv().await, err(Some(1), ErrorCode::TooLarge));
    assert_eq!(member.recv().await, ServerFrame::Accepted { client_id: 2 });
    // The group's one token is still there.
    assert_eq!(
        member.put(3, g.send_id, 8).await,
        ServerFrame::Accepted { client_id: 3 }
    );
    let mut reader = Ws::new(&url).await;
    assert_eq!(
        reader.subscribe(&r).await.len(),
        2,
        "the direct and the small group write"
    );
}

/// Audit 2026-11-30 F3: a group send stored nowhere is not Accepted.
#[tokio::test]
async fn a_group_send_no_reader_took_is_refused() {
    let url = start(Limits {
        queue_envelopes: 1,
        ..Limits::default()
    })
    .await;
    let mut admin = Ws::new(&url).await;
    let g = admin.group().await;
    // G5: a group with no reader keeps nothing.
    let mut member = Ws::new(&url).await;
    assert!(matches!(
        member.put(9, g.send_id, 9).await,
        ServerFrame::Error {
            client_id: Some(9),
            ..
        }
    ));
    let (r1, _r2) = (admin.reader(&g).await, admin.reader(&g).await);
    assert_eq!(
        member.put(1, r1.send_id, 1).await,
        ServerFrame::Accepted { client_id: 1 }
    );
    assert_eq!(
        member.put(2, g.send_id, 2).await,
        ServerFrame::Accepted { client_id: 2 },
        "one full reader does not hold up the other"
    );
    assert_eq!(
        member.put(3, g.send_id, 3).await,
        err(Some(3), ErrorCode::QueueFull)
    );
}

#[tokio::test]
async fn only_the_admin_changes_readers_and_a_removed_reader_hears_nothing() {
    let url = start(Limits::default()).await;
    let mut admin = Ws::new(&url).await;
    let g = admin.group().await;
    let r = admin.reader(&g).await;

    // A reader's token, or any other, does not open the group.
    let mut other = Ws::new(&url).await;
    other
        .send(ClientFrame::AddReader {
            group_id: g.id,
            token: r.token,
        })
        .await;
    assert_eq!(other.recv().await, err(None, ErrorCode::UnknownQueue));
    other
        .send(ClientFrame::RemoveReader {
            group_id: g.id,
            token: [0; 32],
            recv_id: r.recv_id,
        })
        .await;
    assert_eq!(other.recv().await, err(None, ErrorCode::UnknownQueue));

    admin
        .send(ClientFrame::RemoveReader {
            group_id: g.id,
            token: g.token,
            recv_id: r.recv_id,
        })
        .await;
    assert_eq!(
        admin.recv().await,
        ServerFrame::ReaderRemoved { recv_id: r.recv_id }
    );
    // Its queue is gone: subscribing gets the unknown-queue answer.
    let mut gone = Ws::new(&url).await;
    gone.send(ClientFrame::Subscribe {
        recv_id: r.recv_id,
        token: r.token,
    })
    .await;
    assert_eq!(gone.recv().await, err(None, ErrorCode::UnknownQueue));

    admin
        .send(ClientFrame::DeleteGroup {
            group_id: g.id,
            token: g.token,
        })
        .await;
    assert_eq!(
        admin.recv().await,
        ServerFrame::GroupDeleted { group_id: g.id }
    );
    assert_eq!(
        other.put(3, g.send_id, 1).await,
        err(Some(3), ErrorCode::UnknownQueue)
    );
}

#[tokio::test]
async fn adr_042_a_reader_is_removed_by_its_send_id_in_its_own_group_only() {
    let url = start(Limits::default()).await;
    let mut admin = Ws::new(&url).await;
    let (g, other_g) = (admin.group().await, admin.group().await);
    let r = admin.reader(&g).await;
    let theirs = admin.reader(&other_g).await;
    let at = |group_id, token, send_id| ClientFrame::RemoveReaderAt {
        group_id,
        token,
        send_id,
    };

    // Not with a reader's token, not through another group, not the group's
    // own send_id, nothing unknown: the same answer as no queue.
    for frame in [
        at(g.id, r.token, r.send_id),
        at(g.id, g.token, theirs.send_id),
        at(other_g.id, other_g.token, r.send_id),
        at(g.id, g.token, g.send_id),
        at(g.id, g.token, [9; 16]),
    ] {
        admin.send(frame).await;
        assert_eq!(admin.recv().await, err(None, ErrorCode::UnknownQueue));
    }

    admin.send(at(g.id, g.token, r.send_id)).await;
    assert_eq!(
        admin.recv().await,
        ServerFrame::ReaderRemoved { recv_id: r.recv_id }
    );
    let mut gone = Ws::new(&url).await;
    gone.send(ClientFrame::Subscribe {
        recv_id: r.recv_id,
        token: r.token,
    })
    .await;
    assert_eq!(gone.recv().await, err(None, ErrorCode::UnknownQueue));
    // The other group's reader is untouched.
    assert!(gone.subscribe(&theirs).await.is_empty());
}

#[tokio::test]
async fn a_group_holds_at_most_32_readers() {
    let limits = Limits {
        queues_per_ip: Rate {
            burst: 100.0,
            per_sec: 1.0,
        },
        ..Limits::default()
    };
    let url = start(limits).await;
    let mut admin = Ws::new(&url).await;
    let g = admin.group().await;
    for _ in 0..termchat_proto::MAX_GROUP_MEMBERS {
        admin.reader(&g).await;
    }
    admin
        .send(ClientFrame::AddReader {
            group_id: g.id,
            token: g.token,
        })
        .await;
    assert_eq!(admin.recv().await, err(None, ErrorCode::QueueFull));
}

/// Review 2026-11c, finding 9: reconnecting does not refill a queue's report
/// budget, so one owner cannot fill the journal.
#[tokio::test]
async fn reports_are_limited_per_queue_across_connections() {
    let journal = std::env::temp_dir().join(format!("termchat-reports-{}", std::process::id()));
    let _ = std::fs::remove_file(&journal);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://127.0.0.1:{}/", listener.local_addr().unwrap().port());
    let config = Config {
        trust_proxy: false,
        trusted_proxies: Vec::new(),
        db: None,
        reports: Some(journal.clone()),
        limits: Limits::default(),
    };
    tokio::spawn(termchat_relay::serve(listener, None, config));
    let q = Ws::new(&url).await.create().await;
    for _ in 0..5 {
        let mut w = Ws::new(&url).await;
        w.send(ClientFrame::Report {
            recv_id: q.recv_id,
            token: q.token,
            text: "spam".into(),
        })
        .await;
        assert_eq!(w.recv().await, ServerFrame::Reported);
    }
    let lines = std::fs::read_to_string(&journal)
        .unwrap_or_default()
        .lines()
        .count();
    assert_eq!(lines, Limits::default().reports_per_queue.burst as usize);
    let _ = std::fs::remove_file(&journal);
}

/// ADR-030, §7: a relay filled up by a few large queues still takes writes
/// to small ones, up to a tenth over its cap.
#[tokio::test]
async fn a_full_relay_still_takes_small_queues() {
    // Envelopes of 64 bytes: the cap holds 10, a fair share 3.
    let url = start(Limits {
        max_queue_bytes: 640,
        fair_share_bytes: 200,
        sends_per_queue: Rate {
            burst: 100.0,
            per_sec: 100.0,
        },
        ..Limits::default()
    })
    .await;
    let mut owner = Ws::new(&url).await;
    let big = owner.create().await;
    let small = owner.create().await;
    let mut w = Ws::new(&url).await;
    for id in 1..=10 {
        assert_eq!(
            w.put(id, big.send_id, 1).await,
            ServerFrame::Accepted { client_id: id }
        );
    }
    assert_eq!(
        w.put(11, big.send_id, 1).await,
        err(Some(11), ErrorCode::QueueFull)
    );
    assert_eq!(
        w.put(12, small.send_id, 1).await,
        ServerFrame::Accepted { client_id: 12 },
        "a small queue is not refused for the large ones"
    );
    assert_eq!(
        w.put(13, small.send_id, 1).await,
        err(Some(13), ErrorCode::QueueFull),
        "but not past a tenth over the cap"
    );
}

/// One plain HTTP/1.1 GET, enough for `/metrics`.
async fn get(addr: std::net::SocketAddr, path: &str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = TcpStream::connect(addr).await.unwrap();
    let req = format!("GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
    s.write_all(req.as_bytes()).await.unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).await.unwrap();
    out
}

/// ADR-052: aggregates move, and nothing names a queue or an address.
#[tokio::test]
async fn metrics_count_without_naming_anyone() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://127.0.0.1:{}/", listener.local_addr().unwrap().port());
    let metrics = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = metrics.local_addr().unwrap();
    let config = Config {
        trust_proxy: false,
        trusted_proxies: Vec::new(),
        db: None,
        reports: None,
        limits: Limits {
            sends_per_queue: Rate {
                burst: 1.0,
                per_sec: 0.001,
            },
            ..Limits::default()
        },
    };
    tokio::spawn(termchat_relay::serve_with_metrics(
        listener,
        None,
        Some(metrics),
        config,
    ));
    let mut owner = Ws::new(&url).await;
    let q = owner.create().await;
    owner.subscribe(&q).await;
    let mut w = Ws::new(&url).await;
    assert_eq!(
        w.put(1, q.send_id, 1).await,
        ServerFrame::Accepted { client_id: 1 }
    );
    assert_eq!(
        w.put(2, q.send_id, 1).await,
        err(Some(2), ErrorCode::RateLimited)
    );

    let page = get(addr, "/metrics").await;
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    assert!(page.contains("text/plain; version=0.0.4"));
    for line in [
        "termchat_relay_connections{via=\"direct\"} 2",
        "termchat_relay_connections{via=\"onion\"} 0",
        "termchat_relay_connections_total{via=\"direct\"} 2",
        "termchat_relay_queues_online 1",
        "termchat_relay_stored_bytes 64",
        "termchat_relay_envelopes_total 1",
        "termchat_relay_envelope_bytes_total 64",
        "termchat_relay_errors_total{code=\"rate_limited\"} 1",
        "termchat_relay_errors_total{code=\"queue_full\"} 0",
        "termchat_relay_unknown_sends_total 0",
        "termchat_relay_closed_over_budget_total{via=\"direct\"} 0",
        concat!(
            "termchat_relay_build_info{version=\"",
            env!("CARGO_PKG_VERSION"),
            "\"} 1"
        ),
    ] {
        assert!(page.lines().any(|l| l == line), "missing {line}:\n{page}");
    }
    let body = page.split("\r\n\r\n").nth(1).unwrap();
    assert!(!body.contains("127.0.0.1"));
    for id in [q.recv_id, q.send_id] {
        let hex: String = id.iter().map(|b| format!("{b:02x}")).collect();
        assert!(!body.contains(&hex));
    }

    drop(w);
    let deadline = tokio::time::Instant::now() + WAIT;
    while !get(addr, "/metrics")
        .await
        .contains("termchat_relay_connections{via=\"direct\"} 1\n")
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the closed connection still counts"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(get(addr, "/").await.starts_with("HTTP/1.1 404"));
}

/// ADR-056: over Tor, past the shared budget, a solved puzzle buys a queue,
/// once per nonce; direct connections get no puzzle.
#[tokio::test]
async fn a_solved_puzzle_buys_a_queue_over_tor_once() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let direct = format!("ws://127.0.0.1:{}/", listener.local_addr().unwrap().port());
    let onion = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://127.0.0.1:{}/", onion.local_addr().unwrap().port());
    let config = Config {
        trust_proxy: false,
        trusted_proxies: Vec::new(),
        db: None,
        reports: None,
        limits: Limits {
            onion_queues: Rate {
                burst: 1.0,
                per_sec: 0.001,
            },
            puzzle_effort: 2,
            ..Limits::default()
        },
    };
    tokio::spawn(termchat_relay::serve(listener, Some(onion), config));
    let mut ws = Ws::new(&url).await;
    ws.create().await;
    ws.send(ClientFrame::CreateQueue).await;
    assert_eq!(ws.recv().await, err(None, ErrorCode::RateLimited));

    ws.send(ClientFrame::GetPuzzle).await;
    let ServerFrame::Puzzle { seed, effort } = ws.recv().await else {
        panic!("no puzzle");
    };
    assert_eq!(effort, 2);
    // Some challenges have no solution: another nonce then.
    let (nonce, solutions) = (0u8..)
        .find_map(|n| {
            let nonce = [n; 16];
            (0..effort)
                .map(|i| {
                    let c = termchat_proto::puzzle_challenge(&seed, &nonce, i);
                    Some(equix::solve(&c).ok()?.first()?.to_bytes())
                })
                .collect::<Option<Vec<_>>>()
                .map(|s| (nonce, s))
        })
        .unwrap();
    let solved = |solutions: Vec<[u8; 16]>| ClientFrame::CreateQueueSolved {
        seed,
        nonce,
        solutions,
    };
    // Too few, then a wrong one: refused, and the nonce is not spent.
    ws.send(solved(solutions[..1].to_vec())).await;
    assert_eq!(ws.recv().await, err(None, ErrorCode::RateLimited));
    let mut wrong = solutions.clone();
    wrong[1] = wrong[0];
    ws.send(solved(wrong)).await;
    assert_eq!(ws.recv().await, err(None, ErrorCode::RateLimited));
    ws.send(solved(solutions.clone())).await;
    assert!(matches!(ws.recv().await, ServerFrame::QueueCreated { .. }));
    ws.send(solved(solutions.clone())).await;
    assert_eq!(ws.recv().await, err(None, ErrorCode::RateLimited));

    let mut d = Ws::new(&direct).await;
    d.send(ClientFrame::GetPuzzle).await;
    assert_eq!(d.recv().await, err(None, ErrorCode::Malformed));
    d.send(solved(solutions)).await;
    assert_eq!(d.recv().await, err(None, ErrorCode::RateLimited));
}
