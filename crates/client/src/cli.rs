//! Scriptable mode (ADR-024): `termchat <command>` runs without the TUI and exits.
//!
//! Exit codes: 0 done, 1 password/state/input error, 2 bad arguments,
//! 3 no such contact or more than one, 4 the relay did not take it in time
//! (it stays queued), 5 cannot send to that contact. See ADR-032 for `ask`
//! and ADR-035 for `run`, which exits with its command's status.

use std::io::{BufRead, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use termchat_engine::data::{self, Msg, Status};
use termchat_engine::engine::{
    DEFAULT_ONION, DEFAULT_RELAY, Fetched, NEEDS_INVITE, REACTION_NAMES,
};
use termchat_engine::{Engine, Setup, Unlocked, clean, engine::clean_text};
use zeroize::Zeroizing;

#[cfg(unix)]
mod daemon;
mod group;
mod help;
#[cfg(unix)]
mod hook;
#[cfg(unix)]
mod mcp;
mod run;
mod signatures;
mod unit;

pub const COMMANDS: [&str; 25] = [
    "--help",
    "-h",
    "help",
    "unread",
    "init",
    "daemon",
    "sign",
    "verify",
    "invite",
    "add",
    "contacts",
    "groups",
    "send",
    "send-file",
    "pack",
    "recv",
    "watch",
    "ask",
    "ask-secret",
    "run",
    "hook",
    "mcp",
    "page",
    "resolve",
    "systemd-unit",
];

/// `send --expires`: from 10 seconds to a week, the longest timer in the apps.
const EXPIRES: std::ops::RangeInclusive<u64> = 10..=604_800;

fn expires(seconds: u64) -> Result<u32, Fail> {
    u32::try_from(seconds)
        .ok()
        .filter(|s| EXPIRES.contains(&u64::from(*s)))
        .ok_or_else(|| Fail(2, "--expires takes 10s to 7d".into()))
}

/// `30s`, `5m`, `1h` or `1d` in seconds; a bare number counts as seconds.
/// `None` for anything else, or too large.
pub(crate) fn seconds(text: &str) -> Option<u64> {
    let (count, scale) = match text.char_indices().last() {
        Some((at, 's')) => (&text[..at], 1),
        Some((at, 'm')) => (&text[..at], 60),
        Some((at, 'h')) => (&text[..at], 3600),
        Some((at, 'd')) => (&text[..at], 86_400),
        _ => (text, 1),
    };
    count
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| count.parse::<u64>().ok())
        .flatten()
        .and_then(|n| n.checked_mul(scale))
}

fn parse_expires(text: &str) -> Result<u32, Fail> {
    expires(seconds(text).unwrap_or(0))
}

/// A failure and its exit code.
struct Fail(i32, String);

fn fail<T>(code: i32, why: impl Into<String>) -> Result<T, Fail> {
    Err(Fail(code, why.into()))
}

impl Args {
    /// `ask` and `ask-secret` (ADR-032, ADR-051): a question that waits.
    fn asks(&self) -> bool {
        self.command == "ask" || self.command == "ask-secret"
    }
}

#[derive(Default)]
struct Args {
    command: String,
    positional: Vec<String>,
    nickname: Option<String>,
    relay: Option<String>,
    onion: Option<String>,
    tor: bool,
    allow_sign: bool,
    detached: bool,
    contacts: bool,
    password_file: Option<PathBuf>,
    password_stdin: bool,
    timeout: Option<u64>,
    wait: Option<u64>,
    follow: bool,
    json: bool,
    save_dir: Option<PathBuf>,
    from: Option<String>,
    group: Option<group::Selector>,
    every: Option<u64>,
    after: Option<u64>,
    notify: Option<String>,
    to: Option<String>,
    name: Option<String>,
    lines: Option<usize>,
    failures_only: bool,
    expires: Option<u32>,
    then: Vec<String>,
    key: Option<String>,
    escalate: Option<u64>,
    give_up: Option<u64>,
}

/// ADR-040: `90`, `90s`, `5m`, `2h` or `1d`, in seconds.
fn span(text: &str, flag: &str) -> Result<u64, Fail> {
    seconds(text)
        .filter(|&n| n > 0)
        .ok_or_else(|| Fail(2, format!("{flag} takes a time like 90s, 5m, 2h or 1d")))
}

fn parse(args: &[String]) -> Result<Args, Fail> {
    let mut a = Args {
        command: args.first().cloned().unwrap_or_default(),
        ..Args::default()
    };
    let hint = help::hint(&a.command);
    let mut it = args.iter().skip(1);
    let value = |it: &mut std::iter::Skip<std::slice::Iter<String>>, flag: &str| {
        it.next()
            .cloned()
            .ok_or_else(|| Fail(2, format!("{flag} needs a value\n{hint}")))
    };
    // Audit 2026-12-14 #2: a count past the clock's range would panic as a deadline.
    let secs = |s: String, flag: &str| {
        s.parse::<u64>()
            .ok()
            .filter(|&n| Instant::now().checked_add(Duration::from_secs(n)).is_some())
            .ok_or_else(|| Fail(2, format!("{flag} takes whole seconds")))
    };
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--allow-sign" if a.command == "daemon" => a.allow_sign = true,
            "--detached" if a.command == "sign" => a.detached = true,
            "--contacts" if a.command == "verify" => a.contacts = true,
            flag if matches!(a.command.as_str(), "sign" | "verify")
                && flag.starts_with("--")
                && !matches!(flag, "--password-file" | "--password-stdin") =>
            {
                return fail(2, hint);
            }
            "--nickname" => a.nickname = Some(value(&mut it, arg)?),
            "--relay" => a.relay = Some(value(&mut it, arg)?),
            "--onion" => a.onion = Some(value(&mut it, arg)?),
            "--tor" => a.tor = true,
            "--password-file" => a.password_file = Some(value(&mut it, arg)?.into()),
            "--password-stdin" => a.password_stdin = true,
            "--timeout" => {
                let timeout = value(&mut it, arg)?;
                a.timeout = Some(if a.asks() {
                    let (count, scale) = timeout
                        .strip_suffix('m')
                        .map_or((timeout.as_str(), 1), |m| (m, 60));
                    count
                        .parse::<u64>()
                        .ok()
                        .and_then(|n| n.checked_mul(scale))
                        .filter(|&n| n > 0 && count.bytes().all(|b| b.is_ascii_digit()))
                        .filter(|&n| Instant::now().checked_add(Duration::from_secs(n)).is_some())
                        .ok_or_else(|| {
                            Fail(
                                2,
                                "ask timeout takes positive whole seconds or minutes (10m)".into(),
                            )
                        })?
                } else {
                    secs(timeout, arg)?
                });
            }
            "--wait" => a.wait = Some(secs(value(&mut it, arg)?, arg)?),
            "--follow" => a.follow = true,
            "--json" => a.json = true,
            "--save-dir" => a.save_dir = Some(data::expand(&value(&mut it, arg)?)),
            "--from" => a.from = Some(value(&mut it, arg)?),
            "--group" | "--group-id" => {
                if a.group.is_some() {
                    return fail(2, "use one group selector");
                }
                let query = value(&mut it, arg)?;
                a.group = Some(if arg == "--group" {
                    group::Selector::Name(query)
                } else {
                    group::Selector::Id(group::parse_id(&query)?)
                });
            }
            "--every" if a.command == "page" => a.every = Some(span(&value(&mut it, arg)?, arg)?),
            "--every" => a.every = Some(secs(value(&mut it, arg)?, arg)?),
            "--then" => a.then.push(value(&mut it, arg)?),
            "--key" => a.key = Some(value(&mut it, arg)?),
            "--escalate" => a.escalate = Some(span(&value(&mut it, arg)?, arg)?),
            "--give-up" => a.give_up = Some(span(&value(&mut it, arg)?, arg)?),
            "--after" => a.after = Some(secs(value(&mut it, arg)?, arg)?),
            "--notify" => a.notify = Some(value(&mut it, arg)?),
            "--to" => a.to = Some(value(&mut it, arg)?),
            "--name" => a.name = Some(value(&mut it, arg)?),
            "--lines" => {
                let lines = value(&mut it, arg)?;
                a.lines = Some(
                    lines
                        .parse()
                        .ok()
                        .filter(|&n| n <= run::MAX_LINES)
                        .ok_or_else(|| Fail(2, format!("--lines takes 0 to {}", run::MAX_LINES)))?,
                );
            }
            "--failures-only" => a.failures_only = true,
            "--expires" => a.expires = Some(parse_expires(&value(&mut it, arg)?)?),
            "--" if a.asks()
                || a.command == "run"
                || (a.command == "send" && a.group.is_some()) =>
            {
                a.positional.extend(it.cloned());
                break;
            }
            s if a.asks() && s.starts_with("--") => {
                return fail(2, format!("unknown ask option\n{hint}"));
            }
            s if s.starts_with("--") => return fail(2, format!("unknown option {s}\n{hint}")),
            _ => a.positional.push(arg.clone()),
        }
    }
    if a.password_file.is_some() && a.password_stdin {
        return fail(2, "use one of --password-file and --password-stdin");
    }
    // Before the password is asked for: a typo should not cost a prompt.
    let n = a.positional.len();
    let ok = match a.command.as_str() {
        "init" => n == 0 && a.nickname.is_some(),
        "invite" | "contacts" | "groups" | "recv" | "daemon" => n == 0,
        "sign" => n == 1 || (n == 0 && !a.detached && !a.password_stdin),
        "verify" => {
            n <= 2
                && (n > 0 || !a.password_stdin)
                && (a.contacts || (!a.password_stdin && a.password_file.is_none()))
        }
        "add" => n == 1,
        "send" if a.group.is_some() => {
            n <= 1 && (n == 1 || !a.password_stdin) && a.expires.is_none()
        }
        "send" => n == 1 || n == 2,
        "send-file" => n == 2,
        "ask" | "ask-secret" => matches!(a.positional.as_slice(), [to, question]
            if !to.trim().is_empty() && !question.trim().is_empty()),
        "watch" => {
            let valid = |s: Option<u64>| s.is_some_and(|s| s > 0);
            match a.positional.as_slice() {
                [role, _] if role == "send" => {
                    valid(a.every) && a.after.is_none() && a.notify.is_none()
                }
                [role, _] if role == "monitor" => {
                    valid(a.after) && a.every.is_none() && a.notify.is_some()
                }
                _ => false,
            }
        }
        // ADR-040: one text and a chain; the daemon checks the limits.
        "page" => {
            n == 1
                && !a.positional[0].trim().is_empty()
                && a.to.is_some()
                && a.group.is_none()
                && a.key.as_ref().is_none_or(|k| !k.trim().is_empty())
        }
        "resolve" => n == 0 && a.key.as_ref().is_some_and(|k| !k.trim().is_empty()),
        // PLAN D3.5: prints text, opens nothing.
        "systemd-unit" => {
            (n == 1) != a.group.is_some()
                && !a.password_stdin
                && a.wait.is_none()
                && !a.follow
                && !a.json
                && a.timeout.is_none()
        }
        // ADR-035: one recipient, a command, and no stdin taken from it.
        "run" => {
            n >= 1
                && !a.positional[0].is_empty()
                && a.to.is_some() != a.group.is_some()
                && !a.password_stdin
                && a.wait.is_none()
                && !a.follow
                && !a.json
                && a.from.is_none()
                && a.save_dir.is_none()
                && a.name
                    .as_ref()
                    .is_none_or(|l| !l.trim().is_empty() && l.len() <= run::MAX_NAME)
        }
        _ => false,
    };
    let run_only = a.name.is_some() || a.lines.is_some() || a.failures_only;
    let page_only = !a.then.is_empty() || a.escalate.is_some() || a.give_up.is_some();
    let paging = a.command == "page" || a.command == "resolve";
    if !ok
        || (!matches!(a.command.as_str(), "watch" | "page") && a.every.is_some())
        || (a.command != "watch" && (a.after.is_some() || a.notify.is_some()))
        || (a.command != "run" && run_only)
        || (!matches!(a.command.as_str(), "run" | "page") && a.to.is_some())
        || (a.command != "page" && page_only)
        || (!paging && a.key.is_some())
        || (a.command != "send" && a.expires.is_some())
    {
        return fail(2, format!("wrong arguments for {}\n{hint}", a.command));
    }
    if a.group.is_some() || a.command == "groups" {
        group::validate_args(&a)?;
    }
    Ok(a)
}

fn pack_check(args: &[String]) -> Result<(), Fail> {
    if args.len() != 3 || args.get(1).map(String::as_str) != Some("check") {
        return fail(2, format!("pack takes check FILE\n{}", help::hint("pack")));
    }
    let path = args.get(2).ok_or_else(|| Fail(2, help::hint("pack")))?;
    let bytes = termchat_engine::emoji::read_pack_file(path.as_ref())
        .map_err(|e| Fail(1, format!("cannot read {path}: {e}")))?;
    match termchat_engine::emoji::check_pack(&bytes) {
        Ok(pack) => {
            let hash = termchat_engine::emoji::pack_hash(&pack);
            println!("valid emoji pack");
            println!("name: {}", pack.name);
            println!("version: {}", pack.version);
            println!("sprites: {}", pack.sprites.len());
            println!(
                "canonical size: {} bytes",
                termchat_engine::emoji::canonical_size(&pack)
            );
            println!("short hash: {}", termchat_engine::emoji::short_hash(&hash));
            Ok(())
        }
        Err(e) => {
            println!("invalid emoji pack");
            println!("reason: {e}");
            Err(Fail(1, String::new()))
        }
    }
}

/// Runs one command; the exit code.
pub async fn run(args: &[String]) -> i32 {
    match command(args).await {
        Ok(()) => 0,
        Err(Fail(code, why)) => {
            // An empty reason is `run` passing on its command's status.
            if !why.is_empty() {
                eprintln!("termchat: {why}");
            }
            code
        }
    }
}

#[cfg(unix)]
async fn unread(args: &[String]) -> Result<(), Fail> {
    let format = match args {
        [] => "plain",
        [flag, value]
            if flag == "--format" && matches!(value.as_str(), "plain" | "tmux" | "waybar") =>
        {
            value
        }
        _ => return fail(2, "usage: termchat unread [--format plain|tmux|waybar]"),
    };
    let home = data::home();
    let request = serde_json::json!({"cmd": "unread"});
    let reply = tokio::time::timeout(Duration::from_secs(2), daemon::call(&home, &request))
        .await
        .unwrap_or_else(|_| Err("termchat daemon timed out".into()));
    let line = match reply {
        Ok(line) => line,
        Err(why) if format == "plain" => return fail(1, why),
        Err(why) => {
            eprintln!("termchat: {why}");
            return Ok(());
        }
    };
    let value: serde_json::Value =
        serde_json::from_str(&line).map_err(|_| Fail(1, "daemon: bad answer".into()))?;
    let count = value["unread"]
        .as_u64()
        .filter(|_| value["ok"] == true)
        .ok_or_else(|| Fail(1, "daemon: expected unread count".into()))?;
    println!("{}", unread_label(format, count));
    Ok(())
}

#[cfg(unix)]
fn unread_label(format: &str, count: u64) -> String {
    match format {
        "tmux" if count == 0 => String::new(),
        "tmux" => format!("{count} unread"),
        "waybar" => serde_json::json!({
            "text": if count == 0 { String::new() } else { count.to_string() },
            "tooltip": format!("{count} unread"),
            "class": if count == 0 { "none" } else { "unread" },
        })
        .to_string(),
        _ => count.to_string(),
    }
}

async fn command(args: &[String]) -> Result<(), Fail> {
    let name = args.first().map_or("--help", String::as_str);
    // `run -- make --help` is the command's own flag, not ours.
    let asks_help = args[1.min(args.len())..]
        .iter()
        .take_while(|a| *a != "--")
        .any(|a| a == "--help" || a == "-h");
    let text = match name {
        "--help" | "-h" => Some(help::overview()),
        "help" => match args.get(1) {
            None => Some(help::overview()),
            Some(n) => Some(help::command(n).ok_or_else(|| Fail(2, help::unknown(n)))?),
        },
        _ if !COMMANDS.contains(&name) => return fail(2, help::unknown(name)),
        _ if asks_help => help::command(name),
        _ => None,
    };
    if let Some(text) = text {
        // Colour only for a person at a terminal (no-color.org).
        let colour = std::io::stdout().is_terminal()
            && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
            && std::env::var("TERM").map_or(true, |t| t != "dumb");
        println!("{}", if colour { help::paint(&text) } else { text });
        return Ok(());
    }
    if args.first().is_some_and(|c| c == "unread") {
        #[cfg(unix)]
        return unread(&args[1..]).await;
        #[cfg(not(unix))]
        return fail(2, "termchat unread needs Linux or macOS");
    }
    if args.first().is_some_and(|c| c == "pack") {
        return pack_check(args);
    }
    // ADR-039: flags of its own, no identity options.
    if args.first().is_some_and(|c| c == "hook") {
        #[cfg(unix)]
        return hook::run(&args[1..]).await;
        #[cfg(not(unix))]
        return fail(2, "termchat hook needs Linux or macOS");
    }
    // ADR-049: flags of its own; the daemon holds the identity.
    if args.first().is_some_and(|c| c == "mcp") {
        #[cfg(unix)]
        return mcp::run(&args[1..]).await;
        #[cfg(not(unix))]
        return fail(2, "termchat mcp needs Linux or macOS");
    }
    let a = parse(args)?;
    if a.command == "run" {
        return run_job(a).await;
    }
    if a.command == "systemd-unit" {
        let exe = std::env::current_exe().map_err(|e| Fail(1, e.to_string()))?;
        let pw = a
            .password_file
            .as_ref()
            .map(|p| std::path::absolute(p).unwrap_or_else(|_| p.clone()));
        let home = std::path::absolute(data::home()).unwrap_or_else(|_| data::home());
        let user = std::env::var("USER").ok();
        let text = unit::unit(
            a.positional.first().map(String::as_str),
            a.group.as_ref(),
            &exe,
            &home,
            user.as_deref(),
            pw.as_deref(),
        )?;
        print!("{text}");
        return Ok(());
    }
    execute(&a).await
}

/// ADR-035: check the recipient, run the command, then report on it.
async fn run_job(a: Args) -> Result<(), Fail> {
    execute(&a).await?;
    let (program, args) = a
        .positional
        .split_first()
        .ok_or_else(|| Fail(2, help::hint("run")))?;
    let label = a.name.clone().unwrap_or_else(|| run::label(program));
    let lines = a.lines.unwrap_or(run::DEFAULT_LINES);
    let (program, args) = (program.clone(), args.to_vec());
    let outcome = {
        // Signals go to the command; termchat stays to report how it ended.
        #[cfg(unix)]
        let _keep = (
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt()),
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()),
        );
        tokio::task::spawn_blocking(move || run::run(&label, &program, &args, lines))
            .await
            .map_err(|why| Fail(1, format!("run: {why}")))?
    };
    if a.failures_only && outcome.code == 0 {
        return Ok(());
    }
    let report = Args {
        command: "send".into(),
        positional: a.to.iter().cloned().chain([outcome.text]).collect(),
        group: a.group.clone(),
        password_file: a.password_file.clone(),
        timeout: a.timeout,
        ..Args::default()
    };
    match (execute(&report).await, outcome.code) {
        (Ok(()), 0) => Ok(()),
        (Err(f), 0) => Err(f),
        (sent, code) => {
            if let Err(Fail(_, why)) = sent {
                eprintln!("termchat: the report was not sent: {why}");
            }
            Err(Fail(code, String::new()))
        }
    }
}

async fn execute(a: &Args) -> Result<(), Fail> {
    let path = data::home().join("state");
    if matches!(a.command.as_str(), "sign" | "verify") {
        return signatures::run(a, &path).await;
    }
    if a.command == "init" {
        return init(a, &path).await;
    }
    if a.asks() {
        #[cfg(unix)]
        return daemon::ask(a, &data::home()).await.unwrap_or_else(|| {
            fail(
                6,
                format!(
                    "{} needs a running termchat daemon for this identity",
                    a.command
                ),
            )
        });
        #[cfg(not(unix))]
        return fail(2, format!("termchat {} needs Linux or macOS", a.command));
    }
    if a.command == "page" || a.command == "resolve" {
        #[cfg(unix)]
        return daemon::ask(a, &data::home())
            .await
            .unwrap_or_else(|| fail(6, "page needs a running termchat daemon for this identity"));
        #[cfg(not(unix))]
        return fail(2, "termchat page needs Linux or macOS");
    }
    if a.command == "watch" {
        #[cfg(unix)]
        return daemon::ask(a, &data::home())
            .await
            .unwrap_or_else(|| fail(1, "watch needs a running termchat daemon for this identity"));
        #[cfg(not(unix))]
        return fail(2, "termchat watch needs Linux or macOS");
    }
    // ADR-029: a running daemon answers without a password.
    #[cfg(unix)]
    if a.command != "daemon"
        && let Some(answer) = daemon::ask(a, &data::home()).await
    {
        return answer;
    }
    #[cfg(not(unix))]
    if a.command == "daemon" {
        return fail(2, "termchat daemon needs Linux or macOS");
    }
    let _lock = lock(&path)?;
    if !path.exists() {
        return fail(1, "no identity here yet: run termchat init first");
    }
    // ADR-035: a job's stdin and terminal belong to the command it runs.
    if a.command == "run" && a.password_file.is_none() {
        return fail(2, "run needs a running daemon or --password-file");
    }
    let mut e = unlock(a, &path)?;
    e.connect_now().map_err(|why| Fail(1, why))?;
    let deadline = group::deadline(a.timeout.unwrap_or(60))?;
    if a.group.is_some() || a.command == "groups" {
        let done = group::run(&mut e, a, deadline).await;
        // ADR-053: what came in is saved and acknowledged before we exit.
        e.ack_saved();
        if done.is_ok() && a.command == "send" {
            pump(&mut e, deadline, Engine::all_answered).await;
        }
        return done;
    }
    let done = match a.command.as_str() {
        "invite" => invite(&mut e, deadline).await,
        "add" => add(&mut e, a, deadline).await,
        "contacts" => {
            contacts(&e);
            Ok(())
        }
        "send" => send(&mut e, a, deadline).await,
        "send-file" => send_file(&mut e, a, deadline).await,
        "recv" => recv(&mut e, a).await,
        "run" => writable(&mut e, a.to.as_deref().unwrap_or_default(), deadline)
            .await
            .map(drop),
        #[cfg(unix)]
        "daemon" => daemon::serve(&mut e, &data::home(), a.allow_sign).await,
        other => fail(2, help::unknown(other)),
    };
    // ADR-053: what came in is saved and acknowledged before we exit.
    e.ack_saved();
    // What went to the link must reach the relay before we exit: the ratchet
    // has moved on, so a frame lost now is a hole the contact sees for good.
    if !pump(&mut e, deadline, Engine::all_answered).await && done.is_ok() {
        eprintln!("termchat: the relay did not answer everything in time");
    }
    done
}

fn unlock(a: &Args, path: &Path) -> Result<Box<Engine>, Fail> {
    let password = password(a, false)?;
    let open = if matches!(a.command.as_str(), "sign" | "verify") {
        Engine::unlock_offline
    } else {
        Engine::unlock
    };
    match open(path, password.as_bytes()) {
        Ok(Unlocked::Open(e)) => Ok(e),
        // The duress password erased everything (ADR-003): say no more than
        // a wrong password would.
        Ok(Unlocked::Wiped) => fail(1, "wrong password"),
        Err(why) => fail(1, why),
    }
}

/// One process holds a state file: say so at once rather than wait.
fn lock(path: &Path) -> Result<Option<std::fs::File>, Fail> {
    match data::lock(path) {
        Ok(Some(file)) => Ok(Some(file)),
        Ok(None) => fail(1, "this identity is open in another termchat"),
        // A folder without locks (some network drives) must not stop termchat.
        Err(_) => Ok(None),
    }
}

/// From the file, stdin, or typed without echo (ADR-024, section 2); never
/// from the environment. `twice` asks again to confirm a new one.
fn password(a: &Args, twice: bool) -> Result<Zeroizing<String>, Fail> {
    if let Some(file) = &a.password_file {
        check_private(file)?;
        let text = Zeroizing::new(
            std::fs::read_to_string(file)
                .map_err(|e| Fail(1, format!("cannot read {}: {e}", file.display())))?,
        );
        return Ok(Zeroizing::new(first_line(&text)));
    }
    if a.password_stdin {
        let mut line = Zeroizing::new(String::new());
        std::io::stdin()
            .lock()
            .read_line(&mut line)
            .map_err(|e| Fail(1, format!("cannot read stdin: {e}")))?;
        return Ok(Zeroizing::new(first_line(&line)));
    }
    if !std::io::stdin().is_terminal() {
        return fail(
            2,
            "no terminal to type the password: use --password-file or --password-stdin",
        );
    }
    let first = hidden("password: ")?;
    if twice && *hidden("again: ")? != *first {
        return fail(1, "the passwords differ");
    }
    Ok(first)
}

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().to_string()
}

/// The password file must be the user's own and readable by nobody else.
fn check_private(file: &Path) -> Result<(), Fail> {
    let meta = std::fs::metadata(file)
        .map_err(|e| Fail(1, format!("cannot read {}: {e}", file.display())))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.uid() != rustix::process::geteuid().as_raw() {
            return fail(1, format!("{} belongs to another user", file.display()));
        }
        if meta.mode() & 0o077 != 0 {
            return fail(
                1,
                format!("others can read {}: run chmod 600 on it", file.display()),
            );
        }
    }
    #[cfg(not(unix))]
    let _ = meta;
    Ok(())
}

/// Typed at the terminal, shown as nothing.
fn hidden(prompt: &str) -> Result<Zeroizing<String>, Fail> {
    use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers, read};
    eprint!("{prompt}");
    let _ = std::io::stderr().flush();
    let io = |e: std::io::Error| Fail(1, format!("terminal: {e}"));
    crossterm::terminal::enable_raw_mode().map_err(io)?;
    let mut out = Zeroizing::new(String::new());
    let result = loop {
        match read() {
            Ok(Event::Key(k)) if k.kind == KeyEventKind::Press => match k.code {
                KeyCode::Enter => break Ok(()),
                KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                    break fail(1, "cancelled");
                }
                KeyCode::Esc => break fail(1, "cancelled"),
                KeyCode::Backspace => {
                    out.pop();
                }
                KeyCode::Char(c) => out.push(c),
                _ => {}
            },
            Ok(_) => {}
            Err(e) => break Err(io(e)),
        }
    };
    let _ = crossterm::terminal::disable_raw_mode();
    eprintln!();
    result.map(|()| out)
}

/// Feeds relay events and timers until `done` holds or `deadline` passes.
async fn pump(e: &mut Engine, deadline: Instant, done: impl Fn(&Engine) -> bool) -> bool {
    loop {
        if done(e) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::select! {
            Some(ev) = e.events.recv() => e.on_relay(ev),
            () = tokio::time::sleep(Duration::from_millis(200)) => {}
        }
        e.tick();
        e.happened.clear();
    }
}

async fn init(a: &Args, path: &Path) -> Result<(), Fail> {
    let _lock = lock(path)?;
    if path.exists() {
        return fail(
            1,
            format!("an identity already exists in {}", path.display()),
        );
    }
    let nickname = a
        .nickname
        .clone()
        .ok_or_else(|| Fail(2, format!("init needs --nickname\n{}", help::hint("init"))))?;
    let relay = a.relay.clone().unwrap_or_else(|| DEFAULT_RELAY.into());
    let onion = match (&a.onion, &a.relay) {
        (Some(o), _) => Some(o.clone()),
        // The project's onion address goes only with the project's relay.
        (None, None) => Some(DEFAULT_ONION.to_string()),
        (None, Some(_)) => None,
    };
    let password = password(a, true)?;
    let setup = Setup {
        relay_url: &relay,
        onion_url: onion.as_deref(),
        tor: a.tor,
        nickname: &nickname,
        password: &password,
    };
    let mut e = Engine::setup(path, &setup).map_err(|why| Fail(1, why))?;
    let deadline = Instant::now() + Duration::from_secs(a.timeout.unwrap_or(60));
    keys_out(&mut e, deadline).await;
    println!(
        "identity made in {}; fingerprint {}",
        path.parent().unwrap_or(path).display(),
        termchat_core::fingerprint(&e.me())
    );
    Ok(())
}

async fn invite(e: &mut Engine, deadline: Instant) -> Result<(), Fail> {
    if !keys_out(e, deadline).await {
        return fail(4, "could not reach the relay in time");
    }
    let invite = e.invite().map_err(|why| Fail(4, why))?;
    println!("{invite}");
    Ok(())
}

/// The invite queue is made and its keys are on their way: without them,
/// whoever takes the invite cannot write until this identity runs again.
async fn keys_out(e: &mut Engine, deadline: Instant) -> bool {
    let ready = pump(e, deadline, |e| {
        e.data.invite_queue.is_some() && e.data.fallback_published
    })
    .await;
    // ponytail: a fixed second for the frame to leave; an ack from the relay
    // would be exact, if one is ever added.
    let flush = Instant::now() + Duration::from_secs(1);
    pump(e, flush.min(deadline), |_| false).await;
    ready
}

async fn add(e: &mut Engine, a: &Args, deadline: Instant) -> Result<(), Fail> {
    let [invite] = a.positional.as_slice() else {
        return fail(2, format!("add takes one invite\n{}", help::hint("add")));
    };
    let i = e.add(invite, false).map_err(|why| Fail(1, why))?;
    let sent = pump(e, deadline, |e| {
        let c = &e.data.contacts[i];
        !c.request_pending && !c.offer_pending && c.mine.is_some()
    })
    .await;
    let name = e.name(&e.data.contacts[i]);
    if !sent {
        return fail(
            4,
            format!("request to {name} not sent in time; it goes with the next command"),
        );
    }
    println!("request sent to {name}; they accept it on their device");
    Ok(())
}

fn contacts(e: &Engine) {
    for ([name, fingerprint, state], _) in contact_rows(e) {
        println!("{name}\t{fingerprint}\t{state}");
    }
}

/// Name, fingerprint and state of each contact, and whether it is verified.
fn contact_rows(e: &Engine) -> impl Iterator<Item = ([String; 3], bool)> {
    e.data.contacts.iter().filter(|c| !c.own).map(|c| {
        let state = match () {
            _ if e.is_request(&c.key) => "request",
            _ if c.left => "left",
            _ if c.blocked => "blocked",
            _ if e.needs_invite(c) => "needs a new invite",
            _ if c.theirs.is_none() => "waiting for them",
            _ => "ok",
        };
        let row = [
            e.name(c),
            termchat_core::fingerprint(&c.key),
            state.to_string(),
        ];
        (row, c.verified)
    })
}

/// The contact `query` names. Not found: what waits on the relay may be
/// the very name (their `ContactAccept`), so connect, take it in, look again.
async fn locate(e: &mut Engine, query: &str, deadline: Instant) -> Result<usize, Fail> {
    if let Ok(i) = e.find(query) {
        return Ok(i);
    }
    pump(e, deadline, Engine::all_connected).await;
    let settle = Instant::now() + Duration::from_secs(3);
    pump(e, settle.min(deadline), |e| e.find(query).is_ok()).await;
    e.find(query).map_err(|why| Fail(3, why))
}

/// The contact `query` names, if it can be written to.
async fn writable(e: &mut Engine, query: &str, deadline: Instant) -> Result<usize, Fail> {
    let i = locate(e, query, deadline).await?;
    can_write(e, i)
}

/// Contact `i`, if it can be written to.
fn can_write(e: &Engine, i: usize) -> Result<usize, Fail> {
    let c = &e.data.contacts[i];
    let why = match () {
        _ if c.left => "this contact left",
        _ if c.blocked => "this contact is blocked",
        _ if e.needs_invite(c) => NEEDS_INVITE,
        _ if e.is_request(&c.key) => "accept their request first, in an app",
        _ => return Ok(i),
    };
    fail(5, why)
}

async fn send(e: &mut Engine, a: &Args, deadline: Instant) -> Result<(), Fail> {
    let query = &a.positional[0];
    let text = send_input(a, a.positional.get(1))?;
    let text = text.strip_suffix('\n').unwrap_or(&text);
    if text.trim().is_empty() {
        return fail(2, "nothing to send");
    }
    let i = writable(e, query, deadline).await?;
    match a.expires {
        None => e.send(i, text),
        Some(s) => e.send_expiring(i, text, s),
    }
    .map_err(|why| Fail(5, why))?;
    let m = last_mark(e, i);
    delivered(e, i, m, deadline).await
}

fn send_input(a: &Args, text: Option<&String>) -> Result<Zeroizing<String>, Fail> {
    if let Some(text) = text {
        return Ok(Zeroizing::new(text.clone()));
    }
    if a.password_stdin {
        return fail(2, "with --password-stdin the text goes as an argument");
    }
    let mut text = Zeroizing::new(String::new());
    std::io::stdin()
        .read_to_string(&mut text)
        .map_err(|e| Fail(1, format!("cannot read stdin: {e}")))?;
    Ok(text)
}

async fn send_file(e: &mut Engine, a: &Args, deadline: Instant) -> Result<(), Fail> {
    let [query, file] = a.positional.as_slice() else {
        return fail(
            2,
            format!(
                "send-file takes a contact and a path\n{}",
                help::hint("send-file")
            ),
        );
    };
    let i = writable(e, query, deadline).await?;
    let (name, bytes) = data::read_document(&data::expand(file)).map_err(|why| Fail(1, why))?;
    // ADR-043: a larger one waits for the contact to ask; a one-shot command cannot.
    if bytes.len() > termchat_core::proto::MAX_FILE_BYTES as usize {
        return fail(
            1,
            "send-file takes documents of up to 1 MiB; send larger ones from the app",
        );
    }
    e.send_file(i, &name, bytes).map_err(|why| Fail(5, why))?;
    let m = last_mark(e, i);
    delivered(e, i, m, deadline).await
}

/// What tells a message of ours apart: its id, or its document's. Not its
/// place in the chat, which shifts as older messages disappear.
type Mark = (Option<u64>, Option<u32>);

fn mark(m: &Msg) -> Mark {
    (m.id, m.file.as_ref().map(|f| f.id))
}

/// The mark of the message just sent to contact `i`.
fn last_mark(e: &Engine, i: usize) -> Mark {
    e.data.contacts[i]
        .messages
        .last()
        .map(mark)
        .unwrap_or_default()
}

/// The status of our message `m` to contact `i`; `None` once it is gone.
fn status_of(e: &Engine, i: usize, m: Mark) -> Option<Status> {
    let msgs = &e.data.contacts[i].messages;
    msgs.iter()
        .find(|x| x.mine && mark(x) == m)
        .map(|x| x.status.clone())
}

/// Waits until message `m` of contact `i` is on the relay.
async fn delivered(e: &mut Engine, i: usize, m: Mark, deadline: Instant) -> Result<(), Fail> {
    let status = |e: &Engine| status_of(e, i, m);
    pump(e, deadline, |e| {
        matches!(status(e), Some(Status::Sent | Status::Failed(_)) | None)
    })
    .await;
    match status(e) {
        Some(Status::Sent) => Ok(()),
        Some(Status::Failed(why)) => fail(5, why),
        _ => fail(
            4,
            "the relay did not take it in time; it goes with the next command",
        ),
    }
}

async fn recv(e: &mut Engine, a: &Args) -> Result<(), Fail> {
    if !a.positional.is_empty() {
        return fail(
            2,
            format!("recv takes no arguments\n{}", help::hint("recv")),
        );
    }
    let from = match &a.from {
        Some(q) => {
            let deadline = Instant::now() + Duration::from_secs(a.timeout.unwrap_or(60));
            Some(locate(e, q, deadline).await?)
        }
        None => None,
    };
    // What waits in the queues arrives within moments of connecting.
    let connect = Instant::now() + Duration::from_secs(a.timeout.unwrap_or(60));
    pump(e, connect, Engine::all_connected).await;
    let settle = Instant::now() + Duration::from_secs(3);
    pump(e, settle, |_| false).await;
    let until = a.wait.map(|s| Instant::now() + Duration::from_secs(s));
    let mut printed = 0;
    loop {
        for (i, m, what) in e.take_new(from) {
            show(e, a, i, &m, what)?;
            printed += 1;
        }
        let waiting = until.is_some_and(|u| printed == 0 && Instant::now() < u);
        if !a.follow && !waiting {
            return Ok(());
        }
        let next = Instant::now() + Duration::from_secs(1);
        pump(e, next, |_| false).await;
    }
}

fn show(e: &mut Engine, a: &Args, i: usize, m: &Msg, what: Fetched) -> Result<(), Fail> {
    let record = record(e, i, m, what, a.save_dir.is_some());
    let printed = print_record(a, record);
    if printed.is_err()
        && what == Fetched::Message
        && let Some(f) = &m.file
        && let Some(at) = e.file_row(i, f.id)
    {
        // Not on disk: the next recv offers it again.
        e.edit(i, |c| c.messages[at].unfetched = true);
    }
    // The bytes leave the engine only once they are on disk.
    if let Some((_, id)) = printed?
        && let Some(at) = e.file_row(i, id)
    {
        e.discard_file(i, at);
    }
    Ok(())
}

/// One received message as a `recv --json` line. Keys starting with `_`
/// are for `print_record` only; with `files`, a document's bytes come along.
/// They stay in the engine until `print_record` wrote them (audit
/// 2026-11-25, finding 5).
fn record(e: &Engine, i: usize, m: &Msg, what: Fetched, files: bool) -> serde_json::Value {
    let c = &e.data.contacts[i];
    let (name, fingerprint) = (e.name(c), termchat_core::fingerprint(&c.key));
    // Ids as strings: JSON readers lose digits past 2^53.
    let id = m.id.map(|id| id.to_string());
    let text = clean_text(&m.text);
    let mut line = serde_json::json!({
        "from": name, "fingerprint": fingerprint, "at": m.at, "id": id,
    });
    let more = match what {
        Fetched::Message => serde_json::json!({
            "kind": "message",
            "text": text,
            "reply_to": m.reply_to.map(|r| serde_json::json!({
                "id": r.id.to_string(), "mine": !r.theirs,
            })),
        }),
        Fetched::Edit => serde_json::json!({ "kind": "edit", "text": text }),
        Fetched::Delete => serde_json::json!({ "kind": "delete" }),
        Fetched::React => serde_json::json!({
            "kind": "react", "mine": m.mine,
            "reaction": m.their_reaction.map(|r| REACTION_NAMES[usize::from(r)]),
            "_text": text,
        }),
        // ADR-041: about one of ours; a document by its name, never its bytes.
        Fetched::Delivered | Fetched::Read => {
            let kind = if what == Fetched::Read {
                "read"
            } else {
                "delivered"
            };
            let file = m.file.as_ref().map(|f| clean(&f.name));
            return serde_json::json!({
                "from": name, "fingerprint": fingerprint, "at": m.at, "id": id,
                "kind": kind, "file": file, "_text": text,
            });
        }
    };
    if let (Some(line), Some(more)) = (line.as_object_mut(), more.as_object()) {
        line.extend(more.clone());
    }
    if let Some(f) = &m.file {
        let at = c
            .messages
            .iter()
            .position(|x| x.at == m.at && x.file.as_ref().is_some_and(|y| y.id == f.id));
        let bytes = at
            .filter(|_| files)
            .and_then(|at| e.file_bytes(i, at).map(|(_, b)| b));
        let data =
            bytes.map(|b| base64::Engine::encode(&base64::engine::general_purpose::STANDARD, b));
        line["_file"] =
            serde_json::json!({ "name": clean(&f.name), "size": f.size, "data": data, "id": f.id });
    }
    line
}

/// Prints a `record`, saving its document under `--save-dir`: the sender's
/// fingerprint and the document's id once it is on disk. A document that
/// cannot be saved fails the command and stays for another try.
fn print_record(a: &Args, mut v: serde_json::Value) -> Result<Option<(String, u32)>, Fail> {
    let mut saved = None;
    let mut failed = None;
    let s = |v: &serde_json::Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
    if let Some(f) = v.as_object_mut().and_then(|o| o.remove("_file")) {
        let name = s(&f, "name");
        let id = f["id"].as_u64().and_then(|n| u32::try_from(n).ok());
        let bytes = f["data"].as_str().and_then(|d| {
            base64::Engine::decode(&base64::engine::general_purpose::STANDARD, d).ok()
        });
        v["text"] = match (&a.save_dir, bytes) {
            (Some(dir), Some(bytes)) => {
                match data::save_new(dir, &termchat_engine::engine::safe_name(&name), &bytes) {
                    Ok(path) => {
                        saved = id.map(|id| (s(&v, "fingerprint"), id));
                        format!("file saved: {}", path.display())
                    }
                    Err(why) => {
                        failed = Some(format!("file {name} not saved: {why}"));
                        format!("file {name} not saved: {why}")
                    }
                }
            }
            (Some(_), None) => {
                failed = Some(format!("file {name} not saved"));
                format!("file {name} not saved")
            }
            (None, _) => format!(
                "file {name} ({} bytes) arrived; --save-dir saves it",
                f["size"].as_u64().unwrap_or(0)
            ),
        }
        .into();
    }
    let text = s(&v, "text");
    let quoted = v.as_object_mut().and_then(|o| o.remove("_text"));
    let name = s(&v, "from");
    let mut out = std::io::stdout().lock();
    let written = match (a.json, s(&v, "kind").as_str()) {
        (true, _) => writeln!(out, "{v}"),
        (false, "edit") => writeln!(out, "{name} edited: {}", text.replace('\n', "\n  ")),
        (false, "delete") => writeln!(out, "{name} deleted a message"),
        (false, kind @ ("delivered" | "read")) => {
            let quoted = quoted.as_ref().and_then(|q| q.as_str()).unwrap_or_default();
            let what = if kind == "read" { "read" } else { "got" };
            writeln!(out, "{name} {what}: {}", first_line(quoted))
        }
        (false, "react") => match v["reaction"].as_str() {
            Some(r) => {
                let quoted = quoted.as_ref().and_then(|q| q.as_str()).unwrap_or_default();
                writeln!(out, "{name} reacted {r} to: {}", first_line(quoted))
            }
            None => writeln!(out, "{name} took back a reaction"),
        },
        (false, _) => writeln!(out, "{name}: {}", text.replace('\n', "\n  ")),
    };
    written.map_err(|e| Fail(1, format!("cannot write: {e}")))?;
    match failed {
        Some(why) => Err(Fail(1, why)),
        None => Ok(saved),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiry_takes_seconds_to_days() {
        let ok = |t: &str| parse_expires(t).ok();
        assert_eq!(ok("30s"), Some(30));
        assert_eq!(ok("5m"), Some(300));
        assert_eq!(ok("1h"), Some(3600));
        assert_eq!(ok("7d"), Some(604_800));
        assert_eq!(ok("600"), Some(600));
        for bad in [
            "9s",
            "8d",
            "",
            "m",
            "5x",
            "-5m",
            "+5m",
            "1.5h",
            "99999999999999999999d",
        ] {
            assert!(parse_expires(bad).is_err(), "{bad}");
        }
    }

    /// Audit 2026-12-14 #2: a deadline past the clock's range is refused.
    #[test]
    fn huge_waits_are_refused_not_panicked() {
        let args = |flag: &str, n: &str| ["recv", flag, n].map(String::from).to_vec();
        let max = u64::MAX.to_string();
        for flag in ["--timeout", "--wait"] {
            assert!(
                matches!(parse(&args(flag, &max)), Err(Fail(2, _))),
                "{flag}"
            );
            assert!(parse(&args(flag, "60")).is_ok(), "{flag}");
        }
    }
}
