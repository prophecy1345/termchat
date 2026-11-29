//! ADR-049: `termchat mcp`, a pager for coding agents. MCP over stdio, as a
//! client of the running daemon: `notify` sends, `ask` waits for yes or no.
//! One recipient, fixed on the command line; nothing is read but answers.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::{mpsc, oneshot};

use super::{Fail, daemon, data, fail, parse_expires, seconds};

const USAGE: &str = "usage: termchat mcp (--to CONTACT | --notes) [--expires 30s|5m|1h|1d]
                    [--phone-after 0s..60m]
  An MCP server over stdin and stdout for coding agents, through the running
  daemon. Tools: notify (send a text) and ask (a yes or no question).
  --phone-after: ask on the computer first, the phone after that long.
  Claude Code: claude mcp add termchat -- termchat mcp --notes";

/// Text of one `notify` or `ask`, in bytes.
const MAX_TEXT: usize = 4_000;
/// One JSON-RPC line from the agent.
const MAX_LINE: u64 = 1 << 20;
/// Messages a minute and an hour, `notify` and `ask` together.
const PER_MINUTE: usize = 10;
const PER_HOUR: usize = 60;
const PROTOCOL: &str = "2025-06-18";
/// Versions whose tools part this server speaks; others get `PROTOCOL`.
const KNOWN: [&str; 2] = ["2025-03-26", PROTOCOL];

/// Where every message goes; the agent cannot change it.
#[derive(Clone)]
struct Target {
    to: Option<String>,
    expires: Option<u32>,
    /// ADR-049, amendment 1: ask on the computer first, the phone after this.
    phone_after: Option<Duration>,
    home: PathBuf,
}

/// The MCP client on the other end: what it can do, and our requests to it
/// that wait for an answer.
struct Client {
    tx: mpsc::UnboundedSender<Value>,
    elicit: AtomicBool,
    waiting: Mutex<HashMap<String, oneshot::Sender<Value>>>,
    next: AtomicU64,
}

impl Client {
    /// Shows `question` in the client as a yes or no choice; its answer comes
    /// through the receiver.
    fn elicit(&self, question: &str) -> (String, oneshot::Receiver<Value>) {
        let id = format!("termchat-{}", self.next.fetch_add(1, Ordering::Relaxed));
        let (tx, rx) = oneshot::channel();
        if let Ok(mut w) = self.waiting.lock() {
            w.insert(id.clone(), tx);
        }
        let _ = self.tx.send(json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "elicitation/create",
            "params": {
                "message": question,
                "requestedSchema": {
                    "type": "object",
                    "properties": { "answer": {
                        "type": "string", "title": "Answer", "enum": ["yes", "no"],
                    }},
                    "required": ["answer"],
                },
            },
        }));
        (id, rx)
    }

    /// The question went away: answered elsewhere, or out of time.
    fn withdraw(&self, id: &str, reason: &str) {
        let known = self
            .waiting
            .lock()
            .is_ok_and(|mut w| w.remove(id).is_some());
        if known {
            let _ = self.tx.send(json!({
                "jsonrpc": "2.0",
                "method": "notifications/cancelled",
                "params": { "requestId": id, "reason": reason },
            }));
        }
    }

    /// An answer to one of our requests.
    fn answered(&self, msg: Value) {
        let id = msg["id"].as_str().unwrap_or_default();
        let waiter = self.waiting.lock().ok().and_then(|mut w| w.remove(id));
        if let Some(waiter) = waiter {
            let _ = waiter.send(msg);
        }
    }
}

/// What the computer said: `yes`, `no`, or nothing (closed, failed), and
/// then the phone is asked.
fn on_computer(msg: &Value) -> Option<&'static str> {
    let result = &msg["result"];
    match result["action"].as_str()? {
        "accept" => match result["content"]["answer"].as_str()? {
            "yes" => Some("yes"),
            "no" => Some("no"),
            _ => None,
        },
        "decline" => Some("no"),
        _ => None,
    }
}

impl Target {
    fn request(&self, cmd: &str, text: &str) -> Value {
        let mut r = json!({ "cmd": cmd, "text": text });
        match &self.to {
            Some(to) => r["to"] = json!(to),
            None => r["notes"] = json!(true),
        }
        r
    }
}

pub(super) async fn run(args: &[String]) -> Result<(), Fail> {
    let (mut to, mut notes, mut expires, mut phone_after) = (None, false, None, None);
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = || {
            it.next()
                .cloned()
                .ok_or_else(|| Fail(2, format!("{arg} needs a value\n{USAGE}")))
        };
        match arg.as_str() {
            "--to" => to = Some(value()?),
            "--notes" => notes = true,
            "--expires" => expires = Some(parse_expires(&value()?)?),
            "--phone-after" => {
                let s = seconds(&value()?).filter(|s| *s <= 3600);
                let s = s.ok_or_else(|| Fail(2, format!("--phone-after is 0s to 60m\n{USAGE}")))?;
                phone_after = Some(Duration::from_secs(s));
            }
            "--help" | "-h" => return fail(2, USAGE),
            other => return fail(2, format!("unknown option {other}\n{USAGE}")),
        }
    }
    if to.is_some() == notes {
        return fail(2, format!("give --to CONTACT or --notes\n{USAGE}"));
    }
    let target = Target {
        to,
        expires,
        phone_after,
        home: data::home(),
    };
    serve(target, tokio::io::stdin(), tokio::io::stdout()).await
}

async fn serve(
    target: Target,
    input: impl tokio::io::AsyncRead + Unpin,
    mut output: impl tokio::io::AsyncWrite + Unpin + Send + 'static,
) -> Result<(), Fail> {
    let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
    // One writer, so answers of calls that ran side by side never mix.
    let writer = tokio::spawn(async move {
        while let Some(v) = rx.recv().await {
            let line = format!("{v}\n");
            if output.write_all(line.as_bytes()).await.is_err() || output.flush().await.is_err() {
                break;
            }
        }
    });
    let sent = Arc::new(Mutex::new(VecDeque::new()));
    let client = Arc::new(Client {
        tx: tx.clone(),
        elicit: AtomicBool::new(false),
        waiting: Mutex::new(HashMap::new()),
        next: AtomicU64::new(1),
    });
    let mut input = BufReader::new(input);
    loop {
        let mut line = String::new();
        let n = (&mut input)
            .take(MAX_LINE)
            .read_line(&mut line)
            .await
            .map_err(|e| Fail(1, format!("mcp: cannot read stdin: {e}")))?;
        if n == 0 {
            break;
        }
        if !line.ends_with('\n') && n as u64 == MAX_LINE {
            return fail(1, "mcp: a request over 1 MiB");
        }
        if line.trim().is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            let _ = tx.send(error(Value::Null, -32700, "parse error"));
            continue;
        };
        // An answer to a request of ours carries no method.
        if msg.get("method").is_none() {
            client.answered(msg);
            continue;
        }
        // Before any call is spawned: a call right behind `initialize`
        // must already know what the client can show.
        if msg["method"] == "initialize" {
            let can = msg["params"]["capabilities"]["elicitation"].is_object();
            client.elicit.store(can, Ordering::Relaxed);
        }
        let (target, sent, tx) = (target.clone(), sent.clone(), tx.clone());
        let client = client.clone();
        // `ask` waits for minutes; pings and other calls go on meanwhile.
        tokio::spawn(async move {
            if let Some(answer) = answer(&target, &sent, &client, msg).await {
                let _ = tx.send(answer);
            }
        });
    }
    // Asks still waiting on the computer end with the client.
    if let Ok(mut w) = client.waiting.lock() {
        w.clear();
    }
    drop(client);
    drop(tx);
    let _ = writer.await;
    Ok(())
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// The answer to one JSON-RPC message; `None` for a notification.
async fn answer(
    target: &Target,
    sent: &Mutex<VecDeque<Instant>>,
    client: &Client,
    msg: Value,
) -> Option<Value> {
    let id = msg.get("id").cloned()?;
    let method = msg["method"].as_str().unwrap_or_default();
    let result = match method {
        "initialize" => {
            let asked = msg["params"]["protocolVersion"].as_str();
            let version = asked.filter(|v| KNOWN.contains(v)).unwrap_or(PROTOCOL);
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "termchat", "version": env!("CARGO_PKG_VERSION") },
            })
        }
        "ping" => json!({}),
        "tools/list" => tools(target),
        "tools/call" => {
            let args = &msg["params"]["arguments"];
            let outcome = match msg["params"]["name"].as_str() {
                Some("notify") => notify(target, sent, args).await,
                Some("ask") => ask(target, sent, client, args).await,
                _ => return Some(error(id, -32602, "unknown tool")),
            };
            let (text, is_error) = match outcome {
                Ok(text) => (text, false),
                Err(text) => (text, true),
            };
            json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
        }
        _ => return Some(error(id, -32601, "method not found")),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn tools(target: &Target) -> Value {
    let whom = match &target.to {
        Some(_) => "the owner's chosen contact in termchat.app",
        None => "the owner's own Notes in termchat.app, on their phone",
    };
    json!({ "tools": [
        {
            "name": "notify",
            "description": format!("Send a short text to {whom}, end-to-end encrypted. \
                Use it when a long task is done or blocked. Plain text or Markdown, \
                at most {MAX_TEXT} bytes. Keep secrets and code out of it."),
            "inputSchema": {
                "type": "object",
                "properties": { "text": { "type": "string" } },
                "required": ["text"],
            },
        },
        {
            "name": "ask",
            "description": format!("Ask {whom} a yes or no question and wait for the \
                answer: yes, no, or no answer. Say exactly what you will do after a yes. \
                The answer is advice; your own permissions still apply."),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "question": { "type": "string" },
                    "minutes": { "type": "integer", "minimum": 1, "maximum": 60, "default": 10 },
                },
                "required": ["question"],
            },
        },
    ]})
}

/// A text argument within the limit, or why not.
fn text_arg(args: &Value, key: &str) -> Result<String, String> {
    let text = args[key].as_str().unwrap_or_default();
    if text.trim().is_empty() {
        return Err(format!("{key} is empty"));
    }
    if text.len() > MAX_TEXT {
        return Err(format!("{key} is over {MAX_TEXT} bytes"));
    }
    Ok(text.to_string())
}

/// One of `PER_MINUTE` and `PER_HOUR` messages, or false.
fn take_slot(sent: &Mutex<VecDeque<Instant>>, now: Instant) -> bool {
    let Ok(mut sent) = sent.lock() else {
        return false;
    };
    let hour = Duration::from_secs(3600);
    while sent.front().is_some_and(|&t| now.duration_since(t) >= hour) {
        sent.pop_front();
    }
    let minute = Duration::from_secs(60);
    let last_minute = sent
        .iter()
        .filter(|&&t| now.duration_since(t) < minute)
        .count();
    if sent.len() >= PER_HOUR || last_minute >= PER_MINUTE {
        return false;
    }
    sent.push_back(now);
    true
}

const RATE: &str = "rate limit: at most 10 messages a minute and 60 an hour; try later";

async fn notify(
    target: &Target,
    sent: &Mutex<VecDeque<Instant>>,
    args: &Value,
) -> Result<String, String> {
    let text = text_arg(args, "text")?;
    if !take_slot(sent, Instant::now()) {
        return Err(RATE.into());
    }
    let mut request = target.request("send", &text);
    request["timeout"] = json!(60);
    if let Some(s) = target.expires {
        request["expires"] = json!(s);
    }
    let line = call(&target.home, &request).await?;
    let v: Value = serde_json::from_str(&line).map_err(|_| "termchat daemon: bad answer")?;
    match v["ok"].as_bool() {
        Some(true) => Ok("sent".into()),
        _ => Err(v["error"].as_str().unwrap_or("not sent").to_string()),
    }
}

async fn ask(
    target: &Target,
    sent: &Mutex<VecDeque<Instant>>,
    client: &Client,
    args: &Value,
) -> Result<String, String> {
    let question = text_arg(args, "question")?;
    let minutes = match &args["minutes"] {
        Value::Null => 10,
        m => m
            .as_u64()
            .filter(|m| (1..=60).contains(m))
            .ok_or("minutes is 1 to 60")?,
    };
    if !take_slot(sent, Instant::now()) {
        return Err(RATE.into());
    }
    let total = Duration::from_secs(minutes * 60);
    let after = target
        .phone_after
        .filter(|_| client.elicit.load(Ordering::Relaxed));
    let Some(after) = after else {
        return on_phone(target, &question, total).await;
    };
    // ADR-049, amendment 1: the computer first; the first answer wins.
    let start = Instant::now();
    let (id, mut shown) = client.elicit(&question);
    let mut open = true;
    match tokio::time::timeout(after.min(total), &mut shown).await {
        Ok(Ok(msg)) => {
            open = false;
            if let Some(a) = on_computer(&msg) {
                return Ok(a.into());
            }
        }
        Ok(Err(_)) => open = false,
        Err(_) if after >= total => {
            client.withdraw(&id, "no answer in time");
            return Ok("no answer".into());
        }
        Err(_) => {}
    }
    let phone = on_phone(target, &question, total.saturating_sub(start.elapsed()));
    tokio::pin!(phone);
    if open
        && let Ok(msg) = tokio::select! {
            got = &mut shown => got,
            r = &mut phone => {
                client.withdraw(&id, "answered on the phone");
                return r;
            }
        }
        && let Some(a) = on_computer(&msg)
    {
        // Dropping `phone` closes its socket: the daemon stops waiting.
        let mut note = target.request("send", &format!("answered on the computer: {a}"));
        note["timeout"] = json!(60);
        if let Some(s) = target.expires {
            note["expires"] = json!(s);
        }
        let _ = call(&target.home, &note).await;
        return Ok(a.into());
    }
    phone.await
}

/// `question` to the phone with its one-time code, as `termchat ask`.
async fn on_phone(target: &Target, question: &str, wait: Duration) -> Result<String, String> {
    let mut request = target.request("ask", question);
    request["timeout"] = json!(wait.as_secs().max(1));
    let line = call(&target.home, &request).await?;
    match daemon::approval_result(&line) {
        Ok(()) => Ok("yes".into()),
        Err(Fail(1, _)) => Ok("no".into()),
        Err(Fail(4, _)) => Ok("no answer".into()),
        Err(Fail(_, why)) => Err(why),
    }
}

/// One request to the daemon of this identity; its first answer line.
async fn call(home: &Path, request: &Value) -> Result<String, String> {
    const NONE: &str = "termchat daemon is not running for this identity";
    let stream = UnixStream::connect(home.join(daemon::SOCKET))
        .await
        .map_err(|_| NONE)?;
    // As for `ask`: a socket of another user never gets the question.
    let mine = stream
        .peer_cred()
        .is_ok_and(|cred| cred.uid() == rustix::process::geteuid().as_raw());
    if !mine {
        return Err("the daemon socket belongs to another user".into());
    }
    let (read, mut write) = stream.into_split();
    let gone = |_| "the termchat daemon closed the connection".to_string();
    write
        .write_all(format!("{request}\n").as_bytes())
        .await
        .map_err(gone)?;
    let mut line = String::new();
    BufReader::new(read)
        .take(64 << 10)
        .read_line(&mut line)
        .await
        .map_err(gone)?;
    if !line.ends_with('\n') {
        return Err("the termchat daemon closed the connection".into());
    }
    Ok(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> Target {
        Target {
            to: None,
            expires: None,
            phone_after: None,
            home: std::env::temp_dir().join(format!("termchat-mcp-none-{}", std::process::id())),
        }
    }

    async fn talk(lines: &[&str]) -> Vec<Value> {
        let input = lines.join("\n") + "\n";
        let (out, mut back) = tokio::io::duplex(1 << 16);
        assert!(serve(target(), input.as_bytes(), out).await.is_ok());
        let mut text = String::new();
        back.read_to_string(&mut text).await.unwrap();
        let mut answers: Vec<Value> = text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        answers.sort_by_key(|v| v["id"].as_i64().unwrap_or(-1));
        answers
    }

    #[tokio::test]
    async fn speaks_json_rpc_and_refuses_what_it_does_not_know() {
        let a = talk(&[
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"read_messages"}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"resources/list"}"#,
            r#"not json"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"notify","arguments":{"text":"done","to":"mallory"}}}"#,
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"ask","arguments":{"question":"go?","minutes":90}}}"#,
            r#"{"jsonrpc":"2.0","id":7,"method":"ping"}"#,
        ])
        .await;
        // The notification gets no answer; the bad line gets one with no id.
        assert_eq!(a.len(), 8);
        assert_eq!(a[0]["error"]["code"], -32700);
        assert_eq!(a[1]["result"]["protocolVersion"], "2025-03-26");
        let names: Vec<_> = a[2]["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["notify", "ask"]);
        assert_eq!(a[3]["error"]["code"], -32602);
        assert_eq!(a[4]["error"]["code"], -32601);
        // No daemon here; a `to` in the arguments changes nothing.
        assert_eq!(a[5]["result"]["isError"], true);
        let text = a[5]["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("daemon is not running"), "{text}");
        assert_eq!(a[6]["result"]["content"][0]["text"], "minutes is 1 to 60");
        assert_eq!(a[7]["result"], json!({}));
    }

    /// A client that can show questions, talking to a server that asks the
    /// computer first: lines go in one by one, answers come back as read.
    struct Live {
        to: tokio::io::DuplexStream,
        from: BufReader<tokio::io::DuplexStream>,
    }

    impl Live {
        async fn start(after: Duration, elicit: bool) -> Self {
            let (to, input) = tokio::io::duplex(1 << 16);
            let (out, from) = tokio::io::duplex(1 << 16);
            let t = Target {
                phone_after: Some(after),
                ..target()
            };
            tokio::spawn(serve(t, input, out));
            let caps = if elicit {
                json!({ "elicitation": {} })
            } else {
                json!({})
            };
            let mut live = Live {
                to,
                from: BufReader::new(from),
            };
            live.send(json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": { "protocolVersion": PROTOCOL, "capabilities": caps } }))
                .await;
            assert_eq!(live.next().await["id"], 1);
            live.send(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": "ask", "arguments": { "question": "drop it?", "minutes": 1 } } }))
                .await;
            live
        }

        async fn send(&mut self, v: Value) {
            self.to
                .write_all(format!("{v}\n").as_bytes())
                .await
                .unwrap();
        }

        async fn next(&mut self) -> Value {
            let mut line = String::new();
            let read = self.from.read_line(&mut line);
            tokio::time::timeout(Duration::from_secs(10), read)
                .await
                .unwrap()
                .unwrap();
            serde_json::from_str(&line).unwrap()
        }

        async fn answer(&mut self) -> String {
            let v = self.next().await;
            assert_eq!(v["id"], 2, "{v}");
            v["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .to_string()
        }
    }

    #[tokio::test]
    async fn the_computer_answers_first_and_the_phone_is_not_asked() {
        for (reply, want) in [
            (
                json!({ "action": "accept", "content": { "answer": "yes" } }),
                "yes",
            ),
            (
                json!({ "action": "accept", "content": { "answer": "no" } }),
                "no",
            ),
            (json!({ "action": "decline" }), "no"),
        ] {
            let mut c = Live::start(Duration::from_secs(60), true).await;
            let shown = c.next().await;
            assert_eq!(shown["method"], "elicitation/create");
            assert_eq!(shown["params"]["message"], "drop it?");
            c.send(json!({ "jsonrpc": "2.0", "id": shown["id"], "result": reply }))
                .await;
            // No daemon here: had the phone been asked, this would say so.
            assert_eq!(c.answer().await, want);
        }
    }

    #[tokio::test]
    async fn no_answer_on_the_computer_goes_to_the_phone_and_withdraws() {
        let mut c = Live::start(Duration::from_millis(200), true).await;
        let shown = c.next().await;
        assert_eq!(shown["method"], "elicitation/create");
        // The phone is asked; with no daemon that fails at once, and the
        // question on the computer is withdrawn.
        let cancelled = c.next().await;
        assert_eq!(cancelled["method"], "notifications/cancelled");
        assert_eq!(cancelled["params"]["requestId"], shown["id"]);
        assert!(c.answer().await.contains("daemon is not running"));
    }

    #[tokio::test]
    async fn closing_the_dialog_or_a_client_that_cannot_show_goes_to_the_phone() {
        let mut c = Live::start(Duration::from_secs(60), true).await;
        let shown = c.next().await;
        c.send(json!({ "jsonrpc": "2.0", "id": shown["id"], "result": { "action": "cancel" } }))
            .await;
        assert!(c.answer().await.contains("daemon is not running"));
        let mut c = Live::start(Duration::from_secs(60), false).await;
        assert!(c.answer().await.contains("daemon is not running"));
    }

    #[test]
    fn the_target_is_fixed_and_texts_are_bounded() {
        let mut t = target();
        let r = t.request("send", "hi");
        assert_eq!((r["notes"].clone(), r.get("to")), (json!(true), None));
        t.to = Some("alice".into());
        let r = t.request("ask", "go?");
        assert_eq!((r["to"].clone(), r.get("notes")), (json!("alice"), None));
        let args = json!({ "text": "a".repeat(MAX_TEXT + 1) });
        assert!(text_arg(&args, "text").is_err());
        assert!(text_arg(&json!({ "text": "  " }), "text").is_err());
        assert!(text_arg(&json!({ "text": "a".repeat(MAX_TEXT) }), "text").is_ok());
    }

    #[test]
    fn ten_a_minute_and_sixty_an_hour() {
        let sent = Mutex::new(VecDeque::new());
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        for _ in 0..PER_MINUTE {
            assert!(take_slot(&sent, t0));
        }
        assert!(!take_slot(&sent, at(59)));
        // Each minute ten more, until the hour's sixty are used.
        for m in 1..6 {
            for _ in 0..PER_MINUTE {
                assert!(take_slot(&sent, at(60 * m)));
            }
        }
        assert!(!take_slot(&sent, at(400)));
        assert!(!take_slot(&sent, at(3599)));
        assert!(take_slot(&sent, at(3600)));
    }
}
