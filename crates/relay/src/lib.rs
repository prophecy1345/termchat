//! Relay: forwards encrypted envelopes between anonymous queues (ADR-023).
//!
//! Knows no people: a queue is two random IDs and a token hash. Logs neither
//! IPs nor contents. Queues, prekeys and envelopes live in SQLite (ADR-005);
//! rate limits and online connections stay in memory.

pub mod db;
mod push;

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use termchat_proto::{
    ClientFrame, Envelope, ErrorCode, MAX_FRAME_BYTES, MAX_GROUP_BODY_BYTES, MAX_GROUP_MEMBERS,
    MEDIUM_BODY_BYTES, PuzzleSolution, QueueId, QueueToken, ServerFrame, VERSION, VERSION_HEADER,
};
use tokio::net::TcpListener;
use tokio::sync::{Notify, mpsc};

#[derive(Debug, Clone)]
pub struct Config {
    /// Take the client IP from the last `X-Forwarded-For` entry, when the
    /// peer is a proxy on this machine (ADR-063).
    pub trust_proxy: bool,
    /// Proxies on other addresses whose `X-Forwarded-For` counts too, like
    /// Caddy in the Compose network (ADR-063 amendment 1).
    pub trusted_proxies: Vec<IpAddr>,
    /// SQLite file (ADR-005); `None` keeps everything in memory (tests).
    pub db: Option<std::path::PathBuf>,
    /// Operator's report journal (ADR-006); `None` keeps no journal.
    pub reports: Option<std::path::PathBuf>,
    pub limits: Limits,
}

/// protocol.md, section 11.
#[derive(Debug, Clone)]
pub struct Limits {
    /// Time for the first frame, `Hello`.
    pub hello_timeout: Duration,
    pub ping_interval: Duration,
    pub idle_timeout: Duration,
    /// A client that stops reading must not pin a task and its buffers forever.
    pub send_timeout: Duration,
    pub connections_per_ip: usize,
    /// Every frame on a connection, whatever it is. `Ack` has no limit of its
    /// own, yet each one is a database write; the burst must cover a whole
    /// queue (`queue_envelopes`) being acknowledged after a reconnect.
    pub frames_per_connection: Rate,
    /// ADR-060: bytes of every frame on a connection, whatever it is.
    pub bytes_per_connection: Rate,
    /// ADR-060: bytes from one IP over all its connections; a reconnect does
    /// not refill it. Not over Tor: one origin there is every Tor user.
    pub bytes_per_ip: Rate,
    pub queues_per_ip: Rate,
    /// All onion connections arrive from 127.0.0.1, so they share one budget (ADR-004).
    pub onion_connections: usize,
    pub onion_queues: Rate,
    /// ADR-056: Equi-X solutions that buy a queue over Tor past `onion_queues`.
    pub puzzle_effort: u8,
    /// Writes into one queue, whoever writes: the relay does not know senders.
    pub sends_per_queue: Rate,
    /// ADR-043 amendment 1, ADR-047: envelopes above `MEDIUM_BODY_BYTES`,
    /// mostly document chunks, on a budget of their own so text keeps its own.
    pub parts_per_queue: Rate,
    /// Each `PublishKeys` costs up to 100 inserts; a client needs a handful per day.
    pub publishes_per_queue: Rate,
    pub claims_per_connection: Rate,
    /// Past this only the fallback key is handed out.
    pub claims_per_queue: Rate,
    pub stored_one_time_keys: usize,
    pub queue_envelopes: usize,
    pub queue_bytes: usize,
    /// ADR-005: undelivered envelopes and unused queues are deleted after these.
    pub queue_ttl: Duration,
    pub idle_queue_ttl: Duration,
    /// All queues together, bytes. Past it, only queues holding less than
    /// `fair_share_bytes` take more, up to a tenth over (ADR-030, §7): a
    /// relay filled on purpose with large queues still carries everyone
    /// else's messages.
    pub max_queue_bytes: u64,
    pub fair_share_bytes: u64,
    /// ADR-055 B: queues younger than this share `young_queue_bytes`; past
    /// it, a young queue above `fair_share_bytes` takes no more.
    pub young_queue_age: Duration,
    pub young_queue_bytes: u64,
    pub reports_per_connection: Rate,
    /// Review 2026-11c, finding 9: a reconnect refills the connection's budget,
    /// a queue's does not.
    pub reports_per_queue: Rate,
}

/// Token bucket: `burst` at once, then `per_sec` on average.
#[derive(Debug, Clone, Copy)]
pub struct Rate {
    pub burst: f64,
    pub per_sec: f64,
}

impl Rate {
    pub const fn per(count: f64, secs: f64) -> Self {
        Self {
            burst: count,
            per_sec: count / secs,
        }
    }
}

const HOUR: f64 = 3600.0;
const DAY: f64 = 24.0 * HOUR;

impl Default for Limits {
    fn default() -> Self {
        Self {
            hello_timeout: Duration::from_secs(10),
            ping_interval: Duration::from_secs(30),
            idle_timeout: Duration::from_secs(3600),
            send_timeout: Duration::from_secs(30),
            connections_per_ip: 50,
            frames_per_connection: Rate {
                burst: 2000.0,
                per_sec: 20.0,
            },
            // ADR-060: a document goes at about 0.55 MiB/s, 2 MiB at once.
            bytes_per_connection: Rate {
                burst: (4 << 20) as f64,
                per_sec: (1 << 20) as f64,
            },
            bytes_per_ip: Rate {
                burst: (16 << 20) as f64,
                per_sec: (4 << 20) as f64,
            },
            queues_per_ip: Rate::per(20.0, HOUR),
            onion_connections: 2000,
            onion_queues: Rate::per(200.0, HOUR),
            puzzle_effort: 6,
            // ADR-043: parts of large documents have `parts_per_queue`;
            // the queue quota, not this, keeps a queue from being flooded.
            sends_per_queue: Rate {
                burst: 30.0,
                per_sec: 1.0,
            },
            // ADR-047: 25 MiB in under a minute; the queue quota bounds the bytes.
            parts_per_queue: Rate {
                burst: 60.0,
                per_sec: 10.0,
            },
            publishes_per_queue: Rate::per(30.0, HOUR),
            claims_per_connection: Rate::per(30.0, HOUR),
            claims_per_queue: Rate::per(100.0, DAY),
            stored_one_time_keys: 100,
            queue_envelopes: 1000,
            queue_bytes: 10 * 1024 * 1024,
            queue_ttl: Duration::from_secs(termchat_proto::QUEUE_TTL_DAYS * 86_400),
            idle_queue_ttl: Duration::from_secs(90 * 86_400),
            max_queue_bytes: 10 << 30,
            fair_share_bytes: 1 << 20,
            young_queue_age: Duration::from_secs(7 * 86_400),
            young_queue_bytes: 2 << 30,
            reports_per_connection: Rate::per(10.0, DAY),
            reports_per_queue: Rate::per(3.0, DAY),
        }
    }
}

/// Where a connection came from: per-IP limits for direct ones, one shared
/// budget for everything that came through the local Tor daemon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Origin {
    Ip(IpAddr),
    Onion,
}

impl Limits {
    fn connections(&self, o: Origin) -> usize {
        match o {
            Origin::Ip(_) => self.connections_per_ip,
            Origin::Onion => self.onion_connections,
        }
    }

    fn queues(&self, o: Origin) -> Rate {
        match o {
            Origin::Ip(_) => self.queues_per_ip,
            Origin::Onion => self.onion_queues,
        }
    }
}

/// `onion`: a second listener that only the local Tor daemon forwards to (ADR-004).
pub async fn serve(
    listener: TcpListener,
    onion: Option<TcpListener>,
    config: Config,
) -> std::io::Result<()> {
    serve_with_metrics(listener, onion, None, config).await
}

/// `metrics`: `GET /metrics` for the operator (ADR-052); the caller binds it to loopback.
pub async fn serve_with_metrics(
    listener: TcpListener,
    onion: Option<TcpListener>,
    metrics_listener: Option<TcpListener>,
    config: Config,
) -> std::io::Result<()> {
    let db = db::Db::open(config.db.as_deref()).map_err(std::io::Error::other)?;
    let relay = Relay {
        db,
        online: HashMap::new(),
        mem: HashMap::new(),
        connections: HashMap::new(),
        creations: HashMap::new(),
        ingress: HashMap::new(),
        puzzles: Puzzles::default(),
        next_conn: 0,
        stats: Stats::default(),
    };
    let shared = Arc::new(Shared {
        config,
        relay: Mutex::new(relay),
    });
    tokio::spawn(cleanup(Arc::clone(&shared)));
    let run = |listener: TcpListener, onion: bool| {
        let app = Router::new()
            .route("/", get(upgrade))
            .with_state((Arc::clone(&shared), onion));
        async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
        }
    };
    if let Some(m) = metrics_listener {
        let app = Router::new()
            .route("/metrics", get(metrics))
            .with_state(Arc::clone(&shared));
        tokio::spawn(async move {
            if let Err(e) = axum::serve(m, app).await {
                tracing::warn!("metrics: {e}");
            }
        });
    }
    match onion {
        Some(o) => tokio::try_join!(run(listener, false), run(o, true)).map(|_| ()),
        None => run(listener, false).await,
    }
}

struct Shared {
    config: Config,
    // one global lock; shard per queue if a single relay gets busy.
    relay: Mutex<Relay>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Relay> {
        self.relay.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One connection, shared with every queue it is subscribed to.
struct Conn {
    id: u64,
    tx: mpsc::Sender<ServerFrame>,
    /// Missed a ping: a phone in deep sleep (ADR-012).
    asleep: AtomicBool,
    /// Its channel overflowed: end it, so the client reconnects and gets the
    /// whole queue from the database (ADR-007).
    kill: Notify,
}

struct Relay {
    db: db::Db,
    /// Who reads each queue right now, by `recv_id`.
    online: HashMap<QueueId, Arc<Conn>>,
    /// Queues and groups used lately; one at rest is forgotten by `cleanup`.
    mem: HashMap<QueueId, QueueMem>,
    connections: HashMap<Origin, usize>,
    creations: HashMap<Origin, Bucket>,
    /// ADR-060: bytes per direct IP; forgotten once full again.
    ingress: HashMap<IpAddr, Bucket>,
    puzzles: Puzzles,
    next_conn: u64,
    stats: Stats,
}

/// Per-queue state that never touches the disk (ADR-005).
struct QueueMem {
    sends: Bucket,
    parts: Bucket,
    publishes: Bucket,
    claimed: Bucket,
    reports: Bucket,
    /// The last UnifiedPush wake-up sent for this queue (ADR-012).
    pushed: Option<Instant>,
}

impl QueueMem {
    fn new(l: &Limits, now: Instant) -> Self {
        Self {
            sends: Bucket::full(l.sends_per_queue, now),
            parts: Bucket::full(l.parts_per_queue, now),
            publishes: Bucket::full(l.publishes_per_queue, now),
            claimed: Bucket::full(l.claims_per_queue, now),
            reports: Bucket::full(l.reports_per_queue, now),
            pushed: None,
        }
    }

    /// Every bucket full again and no push gap running: forgetting it
    /// changes nothing, and expired queues do not pile up in memory.
    fn rested(&mut self, l: &Limits, now: Instant) -> bool {
        let full = |b: &mut Bucket, rate: Rate| {
            b.refill(rate, now);
            b.tokens >= rate.burst
        };
        full(&mut self.sends, l.sends_per_queue)
            & full(&mut self.parts, l.parts_per_queue)
            & full(&mut self.publishes, l.publishes_per_queue)
            & full(&mut self.claimed, l.claims_per_queue)
            & full(&mut self.reports, l.reports_per_queue)
            && self
                .pushed
                .is_none_or(|at| now.duration_since(at) >= PUSH_GAP)
    }
}

/// Per-connection limits; they die with the connection.
struct ConnLimits {
    frames: Bucket,
    bytes: Bucket,
    /// ADR-060: `Send` frames to queues that do not exist.
    unknown_sends: usize,
    claims: Bucket,
    reports: Bucket,
    /// ADR-054: per queue written to, the `client_id` refused for now and
    /// why; later sends there are refused alike until it is accepted.
    held: HashMap<QueueId, (u64, ErrorCode)>,
}

/// ADR-054: queues held at once per connection; past this a refusal holds
/// nothing, and an honest client keeps one frame in flight there anyway.
const MAX_HELD: usize = 64;

/// ADR-060: an honest client stops sending to a queue it heard is gone.
const MAX_UNKNOWN_SENDS: usize = 32;

/// At most one wake-up per queue in this time (ADR-012).
const PUSH_GAP: Duration = Duration::from_secs(30);

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Storage errors never reach the client as details; they are logged without content.
fn db<T>(r: db::Result<T>) -> Result<T, ErrorCode> {
    r.map_err(|e| {
        tracing::warn!("storage: {e}");
        ErrorCode::Internal
    })
}

fn key_count(store: &db::Db, recv_id: QueueId) -> Result<ServerFrame, ErrorCode> {
    let (one_time_left, fallback_used) = db(store.key_count(&recv_id))?;
    Ok(ServerFrame::KeyCount {
        recv_id,
        one_time_left,
        fallback_used,
    })
}

fn random<const N: usize>() -> Result<[u8; N], ErrorCode> {
    let mut b = [0; N];
    getrandom::fill(&mut b).map_err(|_| ErrorCode::Internal)?;
    Ok(b)
}

/// ADR-056: a new puzzle seed every hour, the one before still accepted,
/// each with the nonces already spent under it.
#[derive(Default)]
struct Puzzles {
    seeds: Vec<([u8; 32], HashSet<[u8; 16]>)>,
    at: Option<Instant>,
}

const SEED_AGE: Duration = Duration::from_secs(3600);

impl Puzzles {
    fn seed(&mut self, now: Instant) -> Result<[u8; 32], ErrorCode> {
        let age = self.at.map(|at| now.saturating_duration_since(at));
        if age.is_none_or(|a| a >= SEED_AGE) {
            if age.is_some_and(|a| a >= 2 * SEED_AGE) {
                self.seeds.clear();
            }
            self.seeds.insert(0, (random()?, HashSet::new()));
            self.seeds.truncate(2);
            self.at = Some(now);
        }
        self.seeds.first().map(|s| s.0).ok_or(ErrorCode::Internal)
    }

    /// Spends `nonce` under `seed`: `false` for an unknown seed or a nonce used before.
    fn spend(&mut self, now: Instant, seed: &[u8; 32], nonce: [u8; 16]) -> Result<bool, ErrorCode> {
        self.seed(now)?;
        Ok(self
            .seeds
            .iter_mut()
            .find(|(s, _)| s == seed)
            .is_some_and(|(_, used)| used.insert(nonce)))
    }
}

/// ADR-056: at least `effort` solutions, the `i`-th one for challenge `i`.
fn solved(seed: &[u8; 32], nonce: &[u8; 16], solutions: &[PuzzleSolution], effort: u8) -> bool {
    solutions.len() >= usize::from(effort)
        && (0..=u8::MAX).zip(solutions).all(|(i, s)| {
            equix::verify_bytes(&termchat_proto::puzzle_challenge(seed, nonce, i), s).is_ok()
        })
}

struct Bucket {
    tokens: f64,
    at: Instant,
}

impl Bucket {
    fn full(rate: Rate, now: Instant) -> Self {
        Self {
            tokens: rate.burst,
            at: now,
        }
    }

    fn refill(&mut self, rate: Rate, now: Instant) {
        let elapsed = now.saturating_duration_since(self.at).as_secs_f64();
        self.tokens = (self.tokens + elapsed * rate.per_sec).min(rate.burst);
        self.at = now;
    }

    fn take(&mut self, rate: Rate, now: Instant) -> bool {
        self.take_n(rate, 1.0, now)
    }

    fn take_n(&mut self, rate: Rate, n: f64, now: Instant) -> bool {
        self.refill(rate, now);
        let ok = self.tokens >= n;
        if ok {
            self.tokens -= n;
        }
        ok
    }
}

/// Every 10 minutes: expire old envelopes and unused queues (ADR-005) and
/// forget per-IP and per-queue state that has fully recovered, so it does
/// not grow forever.
async fn cleanup(shared: Arc<Shared>) {
    let mut tick = tokio::time::interval(Duration::from_secs(600));
    loop {
        tick.tick().await;
        let limits = &shared.config.limits;
        let (now, unix) = (Instant::now(), unix_now());
        let ttl = |d: Duration| d.as_secs() as i64;
        {
            let mut relay = shared.lock();
            relay.creations.retain(|origin, b| {
                let rate = limits.queues(*origin);
                b.refill(rate, now);
                b.tokens < rate.burst
            });
            relay.ingress.retain(|_, b| {
                b.refill(limits.bytes_per_ip, now);
                b.tokens < limits.bytes_per_ip.burst
            });
            relay.mem.retain(|_, q| !q.rested(limits, now));
            // Queues read over a long-lived connection count as seen.
            let online: Vec<QueueId> = relay.online.keys().copied().collect();
            let _ = db(relay.db.touch_all(&online, unix));
            let _ = db(relay.db.recount_young(unix - ttl(limits.young_queue_age)));
        }
        // In small batches: senders wait for one batch at most, not for a
        // whole backlog after downtime (audit 2026-11-30 F9).
        loop {
            let gone = db(shared
                .lock()
                .db
                .expire_envelopes(unix, ttl(limits.queue_ttl), 500));
            if !gone.is_ok_and(|n| n == 500) {
                break;
            }
            tokio::task::yield_now().await;
        }
        loop {
            let gone = db(shared
                .lock()
                .db
                .expire_queues(unix, ttl(limits.idle_queue_ttl), 100));
            if !gone.is_ok_and(|n| n == 100) {
                break;
            }
            tokio::task::yield_now().await;
        }
        let _ = db(shared
            .lock()
            .db
            .expire_groups(unix, ttl(limits.idle_queue_ttl)));
        while db(shared.lock().db.vacuum_some(500)).unwrap_or(false) {
            tokio::task::yield_now().await;
        }
    }
}

async fn upgrade(
    ws: WebSocketUpgrade,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State((shared, onion)): State<(Arc<Shared>, bool)>,
) -> Response {
    let origin = match onion {
        true => Origin::Onion,
        false => Origin::Ip(client_ip(&shared.config, addr, &headers)),
    };
    // Both limits: tungstenite reads a whole frame before it checks the
    // message size, so one 16 MiB frame would sit in memory otherwise.
    let mut response = ws
        .max_message_size(MAX_FRAME_BYTES)
        .max_frame_size(MAX_FRAME_BYTES)
        .on_upgrade(move |socket| connection(shared, socket, origin));
    // ADR-010: clients tell their user when a newer version is out.
    response.headers_mut().insert(
        VERSION_HEADER,
        axum::http::HeaderValue::from_static(env!("CARGO_PKG_VERSION")),
    );
    response
}

fn client_ip(config: &Config, addr: SocketAddr, headers: &HeaderMap) -> IpAddr {
    // A relay on [::] sees IPv4 peers as ::ffff:a.b.c.d.
    let peer = addr.ip().to_canonical();
    // ADR-063: a header from anyone else would let them pick their address.
    if config.trust_proxy
        && (peer.is_loopback() || config.trusted_proxies.contains(&peer))
        && let Some(ip) = headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit(',').next())
            .and_then(|v| v.trim().parse().ok())
    {
        return ip;
    }
    peer
}

async fn connection(shared: Arc<Shared>, mut ws: WebSocket, origin: Origin) {
    let limits = &shared.config.limits;
    let allowed = {
        let mut relay = shared.lock();
        // ADR-060: a reconnect does not refill the IP's byte budget; one
        // that cannot pay for a largest frame takes no new connection.
        let spent = match origin {
            Origin::Ip(ip) => relay.ingress.get_mut(&ip).is_some_and(|b| {
                b.refill(limits.bytes_per_ip, Instant::now());
                b.tokens < MAX_FRAME_BYTES as f64
            }),
            Origin::Onion => false,
        };
        if spent {
            over_budget(&mut relay, origin);
        }
        // Counted only once taken: a refused IP must not stay at zero for
        // ever (audit 2026-12-07, finding 11).
        let ok = !spent
            && relay.connections.get(&origin).copied().unwrap_or(0) < limits.connections(origin);
        if ok {
            *relay.connections.entry(origin).or_default() += 1;
            relay.stats.connections[via(origin)] += 1;
        }
        ok
    };
    if !allowed {
        let _ = send(&shared, &mut ws, &error(None, ErrorCode::RateLimited)).await;
        return;
    }

    // ADR-022: a slow reader holds at most one queue page here.
    let (tx, rx) = mpsc::channel(QUEUE_PAGE);
    let conn = {
        let mut relay = shared.lock();
        relay.next_conn += 1;
        Arc::new(Conn {
            id: relay.next_conn,
            tx,
            asleep: AtomicBool::new(false),
            kill: Notify::new(),
        })
    };
    let hello = match tokio::time::timeout(limits.hello_timeout, recv(&mut ws)).await {
        Ok(Ok(ClientFrame::Hello { version })) if version == VERSION => Ok(()),
        // A version 1 client reads this as its own `Error` (proto, ServerFrame).
        Ok(Ok(ClientFrame::Hello { .. })) => Err(ErrorCode::UnsupportedVersion),
        Ok(Ok(_)) => Err(ErrorCode::Malformed),
        Ok(Err(code)) => Err(code),
        Err(_) => Err(ErrorCode::Malformed),
    };
    let result = match hello {
        Ok(()) => serve_client(&shared, &mut ws, &conn, rx, origin).await,
        Err(code) => Err(code),
    };
    if let Err(code) = result {
        let _ = send(&shared, &mut ws, &error(None, code)).await;
    }

    let mut relay = shared.lock();
    relay.online.retain(|_, c| c.id != conn.id);
    if let Some(n) = relay.connections.get_mut(&origin) {
        *n -= 1;
        if *n == 0 {
            relay.connections.remove(&origin);
        }
    }
}

/// Envelopes read from the queue at once: a connection that subscribes and
/// then does not read must not pin a whole queue (10 MiB) in memory.
const QUEUE_PAGE: usize = 32;

/// What `handle` leaves for the async loop: the queue just subscribed to,
/// whose stored envelopes go out page by page.
type Backlog = Option<QueueId>;

async fn serve_client(
    shared: &Shared,
    ws: &mut WebSocket,
    conn: &Arc<Conn>,
    mut rx: mpsc::Receiver<ServerFrame>,
    origin: Origin,
) -> Result<(), ErrorCode> {
    let limits = &shared.config.limits;
    let now = Instant::now();
    let mut mine = ConnLimits {
        frames: Bucket::full(limits.frames_per_connection, now),
        bytes: Bucket::full(limits.bytes_per_connection, now),
        unknown_sends: 0,
        claims: Bucket::full(limits.claims_per_connection, now),
        reports: Bucket::full(limits.reports_per_connection, now),
        held: HashMap::new(),
    };
    // Per subscribed queue: envelopes up to this id went out in its pages.
    let mut sent_up_to: HashMap<QueueId, u64> = HashMap::new();
    let mut ping = tokio::time::interval(limits.ping_interval);
    let mut last_seen = Instant::now();
    let mut pinged = last_seen;
    loop {
        tokio::select! {
            msg = ws.recv() => {
                last_seen = Instant::now();
                conn.asleep.store(false, Ordering::Relaxed);
                match msg {
                    Some(Ok(Message::Binary(bytes))) => {
                        // Paid before decoding: a malformed frame costs the
                        // budget too (audit 2026-12-11, finding 5).
                        charge(shared, &mut mine, origin, bytes.len())?;
                        let frame = ClientFrame::decode(&bytes).map_err(ErrorCode::from)?;
                        let (replies, backlog) = handle(shared, conn, &mut mine, origin, frame)?;
                        for reply in replies {
                            send(shared, ws, &reply).await?;
                        }
                        if let Some(q) = backlog {
                            let up_to = send_backlog(shared, ws, q).await?;
                            sent_up_to.insert(q, up_to);
                        }
                    }
                    Some(Ok(Message::Ping(b) | Message::Pong(b))) => {
                        charge(shared, &mut mine, origin, b.len())?;
                    }
                    Some(Ok(Message::Text(_))) => return Err(ErrorCode::Malformed),
                    Some(Ok(Message::Close(_)) | Err(_)) | None => return Ok(()),
                }
            }
            frame = rx.recv() => match frame {
                // Queued while its pages went out, and sent with them.
                Some(ServerFrame::Deliver { recv_id, relay_id, .. })
                    if sent_up_to.get(&recv_id).is_some_and(|&n| relay_id <= n) => {}
                Some(frame) => send(shared, ws, &frame).await?,
                None => return Ok(()),
            },
            () = conn.kill.notified() => return Ok(()),
            _ = ping.tick() => {
                if last_seen.elapsed() > limits.idle_timeout {
                    return Ok(());
                }
                // ADR-012, the sleeping link: a phone in deep sleep answers no
                // ping, yet its kernel takes in what we send. Hold the link
                // (up to `idle_timeout`) and push for what goes into it.
                conn.asleep.store(last_seen < pinged, Ordering::Relaxed);
                pinged = Instant::now();
                write(ws, Message::Ping(Default::default()), limits.send_timeout).await?;
            }
        }
    }
}

/// Stored envelopes of a queue just subscribed to, page by page, then its
/// key count. Returns the last id sent.
async fn send_backlog(shared: &Shared, ws: &mut WebSocket, q: QueueId) -> Result<u64, ErrorCode> {
    let mut sent_up_to = 0;
    loop {
        let (page, last) = db(shared.lock().db.queued_after(&q, sent_up_to, QUEUE_PAGE))?;
        if page.is_empty() {
            break;
        }
        sent_up_to = last;
        for e in page {
            let frame = ServerFrame::Deliver {
                recv_id: q,
                relay_id: e.id,
                envelope: e.envelope,
            };
            send(shared, ws, &frame).await?;
        }
    }
    let count = key_count(&shared.lock().db, q)?;
    send(shared, ws, &count).await?;
    Ok(sent_up_to)
}

/// Takes one frame of `size` bytes, data or control, from the connection's
/// and the IP's budgets. `Err` closes the connection.
fn charge(
    shared: &Shared,
    mine: &mut ConnLimits,
    origin: Origin,
    size: usize,
) -> Result<(), ErrorCode> {
    let limits = &shared.config.limits;
    let now = Instant::now();
    // Flooding frames closes the connection.
    if !mine.frames.take(limits.frames_per_connection, now) {
        return Err(ErrorCode::RateLimited);
    }
    let mut relay = shared.lock();
    relay.stats.ingress[via(origin)] += size as u64;
    if !mine
        .bytes
        .take_n(limits.bytes_per_connection, size as f64, now)
    {
        return Err(over_budget(&mut relay, origin));
    }
    if let Origin::Ip(ip) = origin
        && !relay
            .ingress
            .entry(ip)
            .or_insert_with(|| Bucket::full(limits.bytes_per_ip, now))
            .take_n(limits.bytes_per_ip, size as f64, now)
    {
        return Err(over_budget(&mut relay, origin));
    }
    Ok(())
}

/// Handles one frame after `Hello`, already paid for. `Err` closes the connection.
fn handle(
    shared: &Shared,
    conn: &Arc<Conn>,
    mine: &mut ConnLimits,
    origin: Origin,
    frame: ClientFrame,
) -> Result<(Vec<ServerFrame>, Backlog), ErrorCode> {
    let limits = &shared.config.limits;
    let now = Instant::now();
    // Checked before the lock: Equi-X takes this connection's time, not the relay's.
    let paid = match &frame {
        ClientFrame::CreateQueueSolved {
            seed,
            nonce,
            solutions,
        } => origin == Origin::Onion && solved(seed, nonce, solutions, limits.puzzle_effort),
        _ => false,
    };
    let mut relay = shared.lock();
    let relay = &mut *relay;
    let unknown = |client_id| Ok((vec![error(client_id, ErrorCode::UnknownQueue)], None));
    // The owner's frames: a wrong token gets the same answer as no queue.
    let owned = |relay: &Relay, recv_id: &QueueId, token: &QueueToken| -> Result<bool, ErrorCode> {
        db(relay.db.owns(recv_id, token))
    };
    let reply = |frames| Ok((frames, None));

    match frame {
        ClientFrame::Hello { .. } => Err(ErrorCode::Malformed),

        ClientFrame::CreateQueue => {
            if !created(relay, limits, origin, now) {
                return reply(vec![error(None, ErrorCode::RateLimited)]);
            }
            reply(vec![new_queue(relay)?])
        }

        // ADR-056: only over Tor, where everyone shares `onion_queues`.
        ClientFrame::GetPuzzle if origin == Origin::Onion => reply(vec![ServerFrame::Puzzle {
            seed: relay.puzzles.seed(now)?,
            effort: limits.puzzle_effort,
        }]),
        ClientFrame::GetPuzzle => reply(vec![error(None, ErrorCode::Malformed)]),
        ClientFrame::CreateQueueSolved { seed, nonce, .. } => {
            if !paid || !relay.puzzles.spend(now, &seed, nonce)? {
                return reply(vec![error(None, ErrorCode::RateLimited)]);
            }
            reply(vec![new_queue(relay)?])
        }

        ClientFrame::DeleteQueue { recv_id, token } => {
            if !owned(relay, &recv_id, &token)? {
                return unknown(None);
            }
            db(relay.db.delete(&recv_id))?;
            relay.mem.remove(&recv_id);
            relay.online.remove(&recv_id);
            reply(vec![ServerFrame::QueueDeleted { recv_id }])
        }

        ClientFrame::Subscribe { recv_id, token } => {
            if !owned(relay, &recv_id, &token)? {
                return unknown(None);
            }
            db(relay.db.touch(&recv_id, unix_now()))?;
            // A newer connection takes the queue over; the old one just stops getting it.
            relay.online.insert(recv_id, Arc::clone(conn));
            Ok((vec![ServerFrame::Subscribed { recv_id }], Some(recv_id)))
        }

        ClientFrame::PublishKeys {
            recv_id,
            token,
            one_time,
            fallback,
        } => {
            if !owned(relay, &recv_id, &token)? {
                return unknown(None);
            }
            let q = relay
                .mem
                .entry(recv_id)
                .or_insert_with(|| QueueMem::new(limits, now));
            if !q.publishes.take(limits.publishes_per_queue, now) {
                return reply(vec![error(None, ErrorCode::RateLimited)]);
            }
            db(relay.db.publish(
                &recv_id,
                &one_time,
                fallback.as_ref(),
                limits.stored_one_time_keys,
            ))?;
            reply(vec![key_count(&relay.db, recv_id)?])
        }

        ClientFrame::ClaimKey { send_id } => {
            if !mine.claims.take(limits.claims_per_connection, now) {
                return reply(vec![error(None, ErrorCode::RateLimited)]);
            }
            let Some(recv_id) = db(relay.db.recv_id(&send_id))? else {
                return unknown(None);
            };
            // Past the per-queue limit only the fallback key is handed out.
            let one_time_allowed = relay
                .mem
                .entry(recv_id)
                .or_insert_with(|| QueueMem::new(limits, now))
                .claimed
                .take(limits.claims_per_queue, now);
            let Some(key) = db(relay.db.claim(&recv_id, one_time_allowed))? else {
                return reply(vec![error(None, ErrorCode::NoKeys)]);
            };
            if let Some(owner) = relay.online.get(&recv_id) {
                let _ = owner.tx.try_send(key_count(&relay.db, recv_id)?);
            }
            reply(vec![ServerFrame::ClaimedKey { send_id, key }])
        }

        ClientFrame::Send {
            client_id,
            send_id,
            envelope,
        } => {
            if let Some(to) = db(relay.db.recv_id(&send_id))? {
                // ADR-054: nothing written behind a refused send is stored before it.
                if let Some(&(held, code)) = mine.held.get(&send_id)
                    && client_id > held
                {
                    return reply(vec![error(Some(client_id), code)]);
                }
                return match put(relay, limits, to, envelope, now)? {
                    None => {
                        mine.held.remove(&send_id);
                        reply(vec![ServerFrame::Accepted { client_id }])
                    }
                    Some(code) => {
                        if mine.held.len() < MAX_HELD || mine.held.contains_key(&send_id) {
                            mine.held.insert(send_id, (client_id, code));
                        }
                        reply(vec![error(Some(client_id), code)])
                    }
                };
            }
            // ADR-027: a group's message goes to each reader's queue. One
            // reader with a full queue does not hold up the others.
            let Some(group) = db(relay.db.group_of(&send_id, unix_now()))? else {
                return unknown_send(relay, mine, origin, client_id);
            };
            // ADR-075 amendment 1: no valid group write is larger; refused
            // before it takes a token or reaches any reader.
            if envelope.body.len() > MAX_GROUP_BODY_BYTES {
                return reply(vec![error(Some(client_id), ErrorCode::TooLarge)]);
            }
            let g = relay
                .mem
                .entry(group)
                .or_insert_with(|| QueueMem::new(limits, now));
            if !g.sends.take(limits.sends_per_queue, now) {
                return reply(vec![error(Some(client_id), ErrorCode::RateLimited)]);
            }
            // Accepted if any reader's queue took it; refused by all, the
            // sender hears why and its link tries again (ADR-020). No reader
            // at all: nowhere to keep it, refused for good (audit G5).
            // Audit 2026-12-08, finding 7: one transaction for every reader,
            // each still within its own quota; deliveries after the commit.
            let readers = db(relay.db.readers(&group))?;
            let (mut stored, mut refused) = (Vec::new(), None);
            db(relay.db.begin())?;
            for reader in readers {
                match admit(relay, limits, reader, &envelope, now, true) {
                    Ok(Ok(relay_id)) => stored.push((reader, relay_id)),
                    Ok(Err(code)) => refused = Some(code),
                    // shortcut: the in-memory byte counts keep a rolled-back
                    // write until restart; only on a database error.
                    Err(e) => {
                        relay.db.rollback();
                        return Err(e);
                    }
                }
            }
            if let Err(e) = db(relay.db.commit()) {
                relay.db.rollback();
                return Err(e);
            }
            let any = !stored.is_empty();
            for (reader, relay_id) in stored {
                notify(relay, reader, relay_id, envelope.clone(), now)?;
            }
            match (any, refused) {
                (true, _) => reply(vec![ServerFrame::Accepted { client_id }]),
                (false, Some(code)) => reply(vec![error(Some(client_id), code)]),
                (false, None) => unknown_send(relay, mine, origin, client_id),
            }
        }

        ClientFrame::CreateGroup => {
            if !created(relay, limits, origin, now) {
                return reply(vec![error(None, ErrorCode::RateLimited)]);
            }
            let (group_id, send_id, token) = (random()?, random()?, random()?);
            db(relay
                .db
                .create_group(&group_id, &send_id, &token, unix_now()))?;
            reply(vec![ServerFrame::GroupCreated {
                group_id,
                send_id,
                token,
            }])
        }

        ClientFrame::AddReader { group_id, token } => {
            if !db(relay.db.owns_group(&group_id, &token))? {
                return unknown(None);
            }
            if db(relay.db.readers(&group_id))?.len() >= MAX_GROUP_MEMBERS {
                return reply(vec![error(None, ErrorCode::QueueFull)]);
            }
            if !created(relay, limits, origin, now) {
                return reply(vec![error(None, ErrorCode::RateLimited)]);
            }
            let (recv_id, send_id, token) = (random()?, random()?, random()?);
            let group = Some(&group_id);
            db(relay
                .db
                .create(&recv_id, &send_id, &token, unix_now(), group))?;
            reply(vec![ServerFrame::ReaderAdded {
                group_id,
                recv_id,
                send_id,
                token,
            }])
        }

        frame @ (ClientFrame::RemoveReader { .. } | ClientFrame::RemoveReaderAt { .. }) => {
            let (group_id, token, recv_id) = match frame {
                ClientFrame::RemoveReader {
                    group_id,
                    token,
                    recv_id,
                } => (group_id, token, Some(recv_id)),
                // ADR-042: named by its send_id, found only in this group below.
                ClientFrame::RemoveReaderAt {
                    group_id,
                    token,
                    send_id,
                } => (group_id, token, db(relay.db.recv_id(&send_id))?),
                _ => return unknown(None),
            };
            let Some(recv_id) = recv_id else {
                return unknown(None);
            };
            if !db(relay.db.owns_group(&group_id, &token))?
                || !db(relay.db.is_reader(&group_id, &recv_id))?
            {
                return unknown(None);
            }
            db(relay.db.delete(&recv_id))?;
            relay.mem.remove(&recv_id);
            relay.online.remove(&recv_id);
            reply(vec![ServerFrame::ReaderRemoved { recv_id }])
        }

        ClientFrame::DeleteGroup { group_id, token } => {
            if !db(relay.db.owns_group(&group_id, &token))? {
                return unknown(None);
            }
            for reader in db(relay.db.readers(&group_id))? {
                relay.mem.remove(&reader);
                relay.online.remove(&reader);
            }
            db(relay.db.delete_group(&group_id))?;
            relay.mem.remove(&group_id);
            reply(vec![ServerFrame::GroupDeleted { group_id }])
        }

        ClientFrame::Report {
            recv_id,
            token,
            text,
        } => {
            // Same answer on every path. No ban: the relay knows no sender (ADR-023).
            if mine.reports.take(limits.reports_per_connection, now)
                && owned(relay, &recv_id, &token)?
                && relay
                    .mem
                    .entry(recv_id)
                    .or_insert_with(|| QueueMem::new(limits, now))
                    .reports
                    .take(limits.reports_per_queue, now)
                && let Some(path) = &shared.config.reports
                && let Err(e) = journal(path, &text)
            {
                tracing::warn!("cannot write report journal: {e}");
            }
            reply(vec![ServerFrame::Reported])
        }

        // Only a subscriber of the queue may acknowledge what is in it.
        ClientFrame::Ack { recv_id, relay_id } => {
            if relay.online.get(&recv_id).is_some_and(|c| c.id == conn.id) {
                db(relay.db.ack(&recv_id, relay_id))?;
            }
            reply(vec![])
        }

        // ADR-012. Only the shape is checked here; the address when it is used.
        ClientFrame::SetPush {
            recv_id,
            token,
            endpoint,
        } => {
            if !owned(relay, &recv_id, &token)? {
                return unknown(None);
            }
            if endpoint
                .as_deref()
                .is_some_and(|u| push::parse(u).is_none())
            {
                return reply(vec![error(None, ErrorCode::Malformed)]);
            }
            db(relay.db.set_push(&recv_id, endpoint.as_deref()))?;
            reply(vec![ServerFrame::PushSet])
        }
    }
}

/// ADR-022: the report journal stops growing here.
const MAX_JOURNAL: u64 = 10 << 20;

/// One JSON line per report: time and the disclosed text. No queue, no IP
/// (rule 14). The operator deletes entries once reviewed.
// file IO under the global lock; reports are rare and rate-limited.
fn journal(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let line = serde_json::json!({ "at": at, "text": text });
    // ADR-022: past the cap a report's text is not kept.
    if std::fs::metadata(path).is_ok_and(|m| m.len() >= MAX_JOURNAL) {
        static WARNED: AtomicBool = AtomicBool::new(false);
        if !WARNED.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                "report journal is full ({MAX_JOURNAL} bytes); new report texts are dropped"
            );
        }
        return Ok(());
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    writeln!(opts.open(path)?, "{line}")
}

/// One more queue from `origin` (a queue, a group or a reader), if its budget allows.
fn new_queue(relay: &mut Relay) -> Result<ServerFrame, ErrorCode> {
    let (recv_id, send_id, token) = (random()?, random()?, random()?);
    db(relay
        .db
        .create(&recv_id, &send_id, &token, unix_now(), None))?;
    Ok(ServerFrame::QueueCreated {
        recv_id,
        send_id,
        token,
    })
}

fn created(relay: &mut Relay, limits: &Limits, origin: Origin, now: Instant) -> bool {
    let rate = limits.queues(origin);
    relay
        .creations
        .entry(origin)
        .or_insert_with(|| Bucket::full(rate, now))
        .take(rate, now)
}

/// Stores `envelope` in queue `to`, hands it to the reader if connected, or
/// wakes them. `Some(code)`: the queue refused it.
fn put(
    relay: &mut Relay,
    limits: &Limits,
    to: QueueId,
    envelope: Envelope,
    now: Instant,
) -> Result<Option<ErrorCode>, ErrorCode> {
    match admit(relay, limits, to, &envelope, now, false)? {
        Ok(relay_id) => notify(relay, to, relay_id, envelope, now).map(|()| None),
        Err(code) => Ok(Some(code)),
    }
}

/// Stores `envelope` in queue `to` if its quotas allow: the id it got, or
/// why not. Delivery is `notify`'s, once the write is committed.
fn admit(
    relay: &mut Relay,
    limits: &Limits,
    to: QueueId,
    envelope: &Envelope,
    now: Instant,
    // ADR-075: a group's fan-out was paced once, by the group; each reader
    // keeps only its quota.
    fan_out: bool,
) -> Result<Result<u64, ErrorCode>, ErrorCode> {
    let invite = db(relay.db.is_invite(&to))?;
    let q = relay
        .mem
        .entry(to)
        .or_insert_with(|| QueueMem::new(limits, now));
    let paced = match envelope.body.len() > MEDIUM_BODY_BYTES {
        _ if fan_out => true,
        // ADR-050: strangers write here, so no parts budget, and size costs pace.
        _ if invite => {
            let cost = envelope.body.len().div_ceil(MEDIUM_BODY_BYTES).max(1);
            q.sends.take_n(limits.sends_per_queue, cost as f64, now)
        }
        true => q.parts.take(limits.parts_per_queue, now),
        false => q.sends.take(limits.sends_per_queue, now),
    };
    if !paced {
        return Ok(Err(ErrorCode::RateLimited));
    }
    let size = envelope.body.len() as u64;
    let (count, bytes, born) = db(relay.db.queue_stats(&to))?;
    let total = relay.db.total_queue_bytes() + size;
    let over = total > limits.max_queue_bytes
        && (bytes + size > limits.fair_share_bytes
            || total > limits.max_queue_bytes + limits.max_queue_bytes / 10);
    // ADR-055 B: fresh queues filled on purpose meet their own pool first.
    let unix = unix_now();
    let young = unix - born < limits.young_queue_age.as_secs() as i64;
    let crowded = young
        && relay.db.young_queue_bytes() + size > limits.young_queue_bytes
        && bytes + size > limits.fair_share_bytes;
    if count >= limits.queue_envelopes
        || bytes + size > limits.queue_bytes as u64
        || over
        || crowded
    {
        return Ok(Err(ErrorCode::QueueFull));
    }
    let relay_id = db(relay.db.enqueue(&to, envelope, unix))?;
    if young {
        relay.db.count_young(size);
    }
    relay.stats.envelopes += 1;
    relay.stats.envelope_bytes += size;
    Ok(Ok(relay_id))
}

/// Hands stored envelope `relay_id` to the reader of `to`, or wakes it.
fn notify(
    relay: &mut Relay,
    to: QueueId,
    relay_id: u64,
    envelope: Envelope,
    now: Instant,
) -> Result<(), ErrorCode> {
    let deliver = ServerFrame::Deliver {
        recv_id: to,
        relay_id,
        envelope,
    };
    // A full channel means the reader lags: end its connection so it
    // reconnects and gets the whole queue (ADR-007).
    // Not here, or asleep (ADR-012): wake it, if it asked for that.
    let wake = match relay.online.get(&to) {
        Some(owner) => {
            if owner.tx.try_send(deliver).is_err() {
                owner.kill.notify_one();
            }
            owner.asleep.load(Ordering::Relaxed)
        }
        None => true,
    };
    if wake
        && let Some(q) = relay.mem.get_mut(&to)
        && q.pushed.is_none_or(|at| now.duration_since(at) >= PUSH_GAP)
        && let Some(url) = db(relay.db.push(&to))?
    {
        q.pushed = Some(now);
        tokio::spawn(push::wake(url));
    }
    Ok(())
}

/// ADR-060: a `Send` to a queue that does not exist; the connection goes
/// once it has sent `MAX_UNKNOWN_SENDS` of them.
fn unknown_send(
    relay: &mut Relay,
    mine: &mut ConnLimits,
    origin: Origin,
    client_id: u64,
) -> Result<(Vec<ServerFrame>, Backlog), ErrorCode> {
    relay.stats.unknown_sends += 1;
    mine.unknown_sends += 1;
    if mine.unknown_sends >= MAX_UNKNOWN_SENDS {
        return Err(over_budget(relay, origin));
    }
    Ok((vec![error(Some(client_id), ErrorCode::UnknownQueue)], None))
}

/// ADR-060: counts a connection closed or refused over a budget.
fn over_budget(relay: &mut Relay, origin: Origin) -> ErrorCode {
    relay.stats.over_budget[via(origin)] += 1;
    ErrorCode::RateLimited
}

/// Index of the direct/onion pair in `Stats`.
fn via(origin: Origin) -> usize {
    usize::from(origin == Origin::Onion)
}

fn error(client_id: Option<u64>, code: ErrorCode) -> ServerFrame {
    ServerFrame::Error { client_id, code }
}

async fn send(shared: &Shared, ws: &mut WebSocket, frame: &ServerFrame) -> Result<(), ErrorCode> {
    let timeout = shared.config.limits.send_timeout;
    write(ws, Message::Binary(frame.encode().into()), timeout).await?;
    // Only frames that left: a dropped peer must not count as `internal`.
    if let ServerFrame::Error { code, .. } = frame {
        shared.lock().stats.errors[error_index(*code)] += 1;
    }
    Ok(())
}

/// ADR-052: relay-wide totals since start, never per queue or per IP.
#[derive(Default)]
struct Stats {
    /// Accepted connections: direct, onion.
    connections: [u64; 2],
    envelopes: u64,
    envelope_bytes: u64,
    errors: [u64; ERROR_NAMES.len()],
    /// ADR-060, each direct, onion.
    ingress: [u64; 2],
    over_budget: [u64; 2],
    unknown_sends: u64,
}

const ERROR_NAMES: [&str; 8] = [
    "unsupported_version",
    "malformed",
    "too_large",
    "rate_limited",
    "no_keys",
    "unknown_queue",
    "queue_full",
    "internal",
];

/// Exhaustive, so a new `ErrorCode` cannot be counted under a wrong name.
fn error_index(code: ErrorCode) -> usize {
    match code {
        ErrorCode::UnsupportedVersion => 0,
        ErrorCode::Malformed => 1,
        ErrorCode::TooLarge => 2,
        ErrorCode::RateLimited => 3,
        ErrorCode::NoKeys => 4,
        ErrorCode::UnknownQueue => 5,
        ErrorCode::QueueFull => 6,
        ErrorCode::Internal => 7,
    }
}

/// ADR-052: Prometheus text format, aggregates only.
async fn metrics(State(shared): State<Arc<Shared>>) -> impl IntoResponse {
    use std::fmt::Write;
    let relay = shared.lock();
    let s = &relay.stats;
    let (mut direct, mut onion) = (0, 0);
    for (origin, &n) in &relay.connections {
        match origin {
            Origin::Ip(_) => direct += n as u64,
            Origin::Onion => onion += n as u64,
        }
    }
    let mut out = String::new();
    let mut put = |name: &str, kind: &str, help: &str, lines: Vec<(String, u64)>| {
        let _ = writeln!(out, "# HELP termchat_relay_{name} {help}");
        let _ = writeln!(out, "# TYPE termchat_relay_{name} {kind}");
        for (labels, value) in lines {
            let _ = writeln!(out, "termchat_relay_{name}{labels} {value}");
        }
    };
    let one = |v: u64| vec![(String::new(), v)];
    let via = |d: u64, o: u64| {
        vec![
            (r#"{via="direct"}"#.into(), d),
            (r#"{via="onion"}"#.into(), o),
        ]
    };
    let version = format!(r#"{{version="{}"}}"#, env!("CARGO_PKG_VERSION"));
    put(
        "build_info",
        "gauge",
        "The running version.",
        vec![(version, 1)],
    );
    put(
        "connections",
        "gauge",
        "Open connections.",
        via(direct, onion),
    );
    let [total_direct, total_onion] = s.connections;
    put(
        "connections_total",
        "counter",
        "Connections accepted since start.",
        via(total_direct, total_onion),
    );
    put(
        "queues_online",
        "gauge",
        "Queues with a reader connected.",
        one(relay.online.len() as u64),
    );
    put(
        "stored_bytes",
        "gauge",
        "Ciphertext waiting on disk.",
        one(relay.db.total_queue_bytes()),
    );
    put(
        "envelopes_total",
        "counter",
        "Envelopes accepted into queues.",
        one(s.envelopes),
    );
    put(
        "envelope_bytes_total",
        "counter",
        "Bytes of accepted envelopes, padded.",
        one(s.envelope_bytes),
    );
    let [d, o] = s.ingress;
    put(
        "ingress_bytes_total",
        "counter",
        "Bytes of binary frames received.",
        via(d, o),
    );
    put(
        "unknown_sends_total",
        "counter",
        "Send frames to a queue that does not exist.",
        one(s.unknown_sends),
    );
    let [d, o] = s.over_budget;
    put(
        "closed_over_budget_total",
        "counter",
        "Connections closed or refused over a byte or unknown-send budget.",
        via(d, o),
    );
    let errors = ERROR_NAMES.iter().zip(s.errors);
    put(
        "errors_total",
        "counter",
        "Error frames sent to clients.",
        errors
            .map(|(n, v)| (format!(r#"{{code="{n}"}}"#), v))
            .collect(),
    );
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "text/plain; version=0.0.4",
        )],
        out,
    )
}

/// A peer that does not read for `timeout` is gone as far as we are concerned.
async fn write(ws: &mut WebSocket, msg: Message, timeout: Duration) -> Result<(), ErrorCode> {
    tokio::time::timeout(timeout, ws.send(msg))
        .await
        .map_err(|_| ErrorCode::Internal)?
        .map_err(|_| ErrorCode::Internal)
}

async fn recv(ws: &mut WebSocket) -> Result<ClientFrame, ErrorCode> {
    // Before Hello there is no budget yet: a few control frames, no more
    // (audit 2026-12-11, finding 5).
    for _ in 0..HELLO_CONTROL_FRAMES {
        match ws.recv().await {
            Some(Ok(Message::Binary(bytes))) => {
                return ClientFrame::decode(&bytes).map_err(ErrorCode::from);
            }
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
            _ => return Err(ErrorCode::Malformed),
        }
    }
    Err(ErrorCode::RateLimited)
}

const HELLO_CONTROL_FRAMES: usize = 8;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// ADR-063: only a proxy on this machine names the client.
    #[test]
    fn forwarded_for_counts_only_from_loopback() {
        let config = Config {
            trust_proxy: true,
            trusted_proxies: Vec::new(),
            db: None,
            reports: None,
            limits: Limits::default(),
        };
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "1.1.1.1, 9.9.9.9".parse().unwrap());
        let local: SocketAddr = "127.0.0.1:5000".parse().unwrap();
        let remote: SocketAddr = "8.8.8.8:5000".parse().unwrap();
        let picked: IpAddr = "9.9.9.9".parse().unwrap();
        assert_eq!(client_ip(&config, local, &headers), picked);
        assert_eq!(client_ip(&config, remote, &headers), remote.ip());
        // Amendment 1: a named proxy counts, any other peer still does not.
        let caddy: SocketAddr = "172.30.53.2:5000".parse().unwrap();
        let other: SocketAddr = "172.30.53.3:5000".parse().unwrap();
        let named = Config {
            trusted_proxies: vec![caddy.ip()],
            ..config.clone()
        };
        assert_eq!(client_ip(&named, caddy, &headers), picked);
        let mapped: SocketAddr = "[::ffff:172.30.53.2]:5000".parse().unwrap();
        assert_eq!(client_ip(&named, mapped, &headers), picked);
        assert_eq!(client_ip(&named, other, &headers), other.ip());
        assert_eq!(client_ip(&config, caddy, &headers), caddy.ip());
        let off = Config {
            trust_proxy: false,
            ..named
        };
        assert_eq!(client_ip(&off, local, &headers), local.ip());
        assert_eq!(client_ip(&off, caddy, &headers), caddy.ip());
    }

    #[test]
    fn a_queue_at_rest_is_forgotten_and_a_busy_one_kept() {
        let l = super::Limits::default();
        let start = std::time::Instant::now();
        let mut q = super::QueueMem::new(&l, start);
        assert!(q.rested(&l, start));
        assert!(q.sends.take(l.sends_per_queue, start));
        assert!(!q.rested(&l, start));
        assert!(q.rested(&l, start + std::time::Duration::from_secs(86_400)));
        q.pushed = Some(start);
        assert!(!q.rested(&l, start + std::time::Duration::from_secs(1)));
    }

    #[test]
    fn journal_holds_only_time_and_text() {
        let path = std::env::temp_dir().join(format!("termchat-reports-{}", std::process::id()));
        journal(&path, "line \"one\"\nline two").unwrap();
        let line = std::fs::read_to_string(&path).unwrap();
        let v: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(v["text"], "line \"one\"\nline two");
        assert_eq!(v.as_object().unwrap().len(), 2, "no queue, no IP");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        std::fs::remove_file(&path).unwrap();
    }
}
