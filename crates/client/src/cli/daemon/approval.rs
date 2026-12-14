//! ADR-032: the reply authorizes one pending question on this socket.
//! ADR-051: or, for `ask-secret`, carries a value the daemon hands over once.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use termchat_core::proto::{Ed25519Key, MAX_TEXT_BYTES};
use termchat_engine::{Engine, data::Status, engine::NOTES_KEY};
use tokio::sync::mpsc;
use zeroize::Zeroizing;

use super::{Fail, Mark, last_mark, ok, status_of};

const UNAVAILABLE: &str = "the termchat daemon stopped or returned an invalid approval result";

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Approved,
    Declined,
    Invalid,
    UnknownContact,
    TimedOut,
    Ineligible,
    NoDevice,
    Busy,
    SendFailed,
    Unavailable,
}

impl Outcome {
    fn send(self, reply: &mpsc::UnboundedSender<String>) {
        let _ = reply.send(ok(json!({ "approval": self })));
    }

    fn result(self) -> Result<(), Fail> {
        let (code, why) = match self {
            Self::Approved => return Ok(()),
            Self::NoDevice => (5, "no device of yours takes notes to answer"),
            Self::Declined => (1, "approval declined"),
            Self::Invalid => (2, "invalid approval request"),
            Self::UnknownContact => (3, "contact not found or ambiguous"),
            Self::TimedOut => (4, "no valid approval reply in time"),
            Self::Ineligible => (
                5,
                "ask needs the main device and an accepted, verified contact",
            ),
            Self::Busy => (5, "an approval request is already pending for this contact"),
            Self::SendFailed => (5, "approval question could not be sent"),
            Self::Unavailable => (6, UNAVAILABLE),
        };
        Err(Fail(code, why.into()))
    }
}

/// ADR-051: the value of an approved `ask-secret`, or why there is none.
pub(super) fn secret_result(line: &str) -> Result<Zeroizing<String>, Fail> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Response {
        ok: bool,
        approval: Outcome,
        secret: Option<String>,
    }
    let gone = || Fail(6, UNAVAILABLE.into());
    let r = serde_json::from_str::<Response>(line).ok().filter(|r| r.ok);
    let Some(r) = r else {
        return Err(gone());
    };
    match (r.approval, r.secret.map(Zeroizing::new)) {
        (Outcome::Approved, Some(v)) if !v.is_empty() => Ok(v),
        (Outcome::Approved, _) => Err(gone()),
        (other, None) => other.result().map(|()| Zeroizing::new(String::new())),
        (_, Some(_)) => Err(gone()),
    }
}

/// What a reply said.
pub(super) enum Answer {
    Yes,
    No,
    /// ADR-051: `secret CODE VALUE`, the value.
    Secret(Zeroizing<String>),
}

pub(super) fn result(line: &str) -> Result<(), Fail> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Response {
        ok: bool,
        approval: Outcome,
    }
    serde_json::from_str::<Response>(line)
        .ok()
        .filter(|r| r.ok)
        .map_or(Outcome::Unavailable, |r| r.approval)
        .result()
}

/// ADR-051 amendment 1: a secret question that ended, kept a day in memory
/// to tell a late answer to it why its value was not used.
pub(super) struct Ended {
    key: Ed25519Key,
    code: String,
    /// What to tell them; `None` once told.
    notice: Option<String>,
    at: Instant,
}

const A_DAY: Duration = Duration::from_secs(86_400);
const UNKNOWN_CODE: &str = "secret not used: no question with this code is open; \
    the asking side may have restarted. The value was not kept.";

impl Ended {
    fn of(p: &Approval, outcome: Outcome) -> Option<Self> {
        let notice = match outcome {
            Outcome::Approved => "secret not used: this question was already answered.".into(),
            Outcome::Declined => "secret not used: this question was already declined.".into(),
            Outcome::TimedOut => format!(
                "secret not used: the question timed out at {}.",
                termchat_engine::engine::utc_minute(termchat_engine::engine::now())
            ),
            _ => return None,
        };
        let more = match outcome {
            Outcome::TimedOut => " The value was not kept. Ask whoever asked to run it again.",
            _ => " The value was not kept.",
        };
        p.secret.then(|| Self {
            key: p.key,
            code: p.code.clone(),
            notice: Some(notice + more),
            at: Instant::now(),
        })
    }
}

/// ADR-051 amendment 1: the code of a `secret CODE VALUE` from a contact
/// that no pending question took.
pub(super) fn stray_secret(key: Ed25519Key, text: &str) -> Option<(Ed25519Key, String)> {
    let (code, _) = termchat_engine::data::secret_answer(text)?;
    (key != NOTES_KEY).then(|| (key, code.to_ascii_lowercase()))
}

/// Tells the contact of a stray answer why its value was not used: once per
/// code, only a verified contact.
pub(super) fn tell_unused(
    e: &mut Engine,
    ended: &mut Vec<Ended>,
    stray: Option<(Ed25519Key, String)>,
) {
    ended.retain(|x| x.at.elapsed() < A_DAY);
    let Some((key, code)) = stray else { return };
    let Ok(i) = e.verified_contact(&key) else {
        return;
    };
    let notice = match ended.iter_mut().find(|x| x.key == key && x.code == code) {
        Some(x) => x.notice.take(),
        None => {
            ended.push(Ended {
                key,
                code,
                notice: None,
                at: Instant::now(),
            });
            Some(UNKNOWN_CODE.into())
        }
    };
    if let Some(notice) = notice {
        let _ = e.send(i, &notice);
    }
}

pub(super) struct Approval {
    key: Ed25519Key,
    code: String,
    /// ADR-051: answered with a value, not yes.
    secret: bool,
    until: Instant,
    sent: Option<Mark>,
    reply: mpsc::UnboundedSender<String>,
}

pub(super) fn register(
    e: &mut Engine,
    request: &Value,
    reply: mpsc::UnboundedSender<String>,
    pending: &mut Vec<Approval>,
    ended: &mut Vec<Ended>,
) {
    if reply.is_closed() {
        return;
    }
    progress(e, pending, ended, None);
    let mut begin = || -> Result<Approval, Outcome> {
        let field = |key| {
            request[key]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or(Outcome::Invalid)
        };
        let question = field("text")?;
        let secret = request["cmd"] == "ask-secret";
        let timeout = request["timeout"]
            .as_u64()
            .filter(|&n| n > 0)
            .ok_or(Outcome::Invalid)?;
        // ADR-049: in Notes, any device of ours answers.
        let (i, key) = if request["notes"] == true && secret {
            // ADR-051: a note reaches every device of ours and stays there.
            return Err(Outcome::Invalid);
        } else if request["notes"] == true {
            let i = e.notes_reach_a_device().ok_or(Outcome::NoDevice)?;
            (i, NOTES_KEY)
        } else {
            let i = e.find(field("to")?).map_err(|_| Outcome::UnknownContact)?;
            let key = e.data.contacts[i].key;
            e.verified_contact(&key).map_err(|_| Outcome::Ineligible)?;
            (i, key)
        };
        if pending.iter().any(|p| p.key == key) {
            return Err(Outcome::Busy);
        }
        let code = format!(
            "{:016x}",
            getrandom::u64().map_err(|_| Outcome::Unavailable)?
        );
        let text = match secret {
            true => termchat_engine::data::secret_question(question, &code),
            false => termchat_engine::data::approval_question(question, &code),
        };
        if text.len() > MAX_TEXT_BYTES {
            return Err(Outcome::Invalid);
        }
        let until = Instant::now()
            .checked_add(Duration::from_secs(timeout))
            .ok_or(Outcome::Invalid)?;
        // ADR-051: the question goes when the wait is over, on both sides.
        let sent = match secret {
            true => e.send_expiring(i, &text, u32::try_from(timeout).unwrap_or(u32::MAX)),
            false => e.send(i, &text),
        };
        sent.map_err(|_| Outcome::Unavailable)?;
        Ok(Approval {
            key,
            code,
            secret,
            until,
            sent: Some(last_mark(e, i)),
            reply: reply.clone(),
        })
    };
    match begin() {
        Ok(approval) => pending.push(approval),
        Err(outcome) => outcome.send(&reply),
    }
}

pub(super) fn matching_reply(
    pending: &[Approval],
    key: Ed25519Key,
    text: &str,
) -> Option<(Ed25519Key, Answer)> {
    let p = pending
        .iter()
        .find(|p| p.key == key && !p.reply.is_closed() && Instant::now() < p.until)?;
    // ADR-051: the value is taken byte for byte; only the word and the code
    // forgive case.
    if p.secret
        && let Some((code, value)) = termchat_engine::data::secret_answer(text)
        && code.eq_ignore_ascii_case(&p.code)
    {
        return Some((key, Answer::Secret(Zeroizing::new(value.to_string()))));
    }
    // ADR-034: case and surrounding whitespace from keyboards do not count.
    let mut words = text.split_ascii_whitespace();
    let (Some(decision), Some(code), None) = (words.next(), words.next(), words.next()) else {
        return None;
    };
    if !code.eq_ignore_ascii_case(&p.code) {
        return None;
    }
    if decision.eq_ignore_ascii_case("yes") && !p.secret {
        Some((key, Answer::Yes))
    } else if decision.eq_ignore_ascii_case("no") {
        Some((key, Answer::No))
    } else {
        None
    }
}

pub(super) fn progress(
    e: &mut Engine,
    pending: &mut Vec<Approval>,
    ended: &mut Vec<Ended>,
    mut answer: Option<(Ed25519Key, Answer)>,
) {
    pending.retain_mut(|p| {
        if p.reply.is_closed() {
            return false;
        }
        let i = match eligible(e, &p.key) {
            Err(outcome) => {
                outcome.send(&p.reply);
                return false;
            }
            Ok(i) => i,
        };
        let mine = answer.take_if(|(key, _)| *key == p.key).map(|(_, a)| a);
        let outcome = p.check(e, i, mine.as_ref());
        match outcome {
            // ADR-051 amendment 1: the engine never stored the value.
            Some(Outcome::Approved) if p.secret => {
                let Some(Answer::Secret(value)) = mine else {
                    return true;
                };
                // Audit 2026-12-14 #8: no `Value` copy of the secret; the
                // socket writer wipes the line it sent.
                // Never fails for a `&str`; empty, the client reads "unavailable".
                let quoted =
                    Zeroizing::new(serde_json::to_string(value.as_str()).unwrap_or_default());
                let approved = json!(Outcome::Approved);
                let line = format!(
                    r#"{{"approval":{approved},"ok":true,"secret":{}}}"#,
                    *quoted
                );
                let _ = p.reply.send(line);
            }
            Some(outcome) => outcome.send(&p.reply),
            None => {}
        }
        ended.extend(outcome.and_then(|o| Ended::of(p, o)));
        outcome.is_none()
    });
}

/// Where a pending question still may be answered from: Notes with a device
/// of ours, or the verified contact.
fn eligible(e: &Engine, key: &Ed25519Key) -> Result<usize, Outcome> {
    if *key == NOTES_KEY {
        return e.notes_reach_a_device().ok_or(Outcome::NoDevice);
    }
    e.verified_contact(key).map_err(|_| Outcome::Ineligible)
}

impl Approval {
    fn check(&mut self, e: &Engine, i: usize, answer: Option<&Answer>) -> Option<Outcome> {
        if let Some(mark) = self.sent {
            match status_of(e, i, mark) {
                Some(Status::Failed(_)) => return Some(Outcome::SendFailed),
                Some(Status::Sent) | None => self.sent = None,
                _ => {}
            }
        }
        if Instant::now() >= self.until {
            return Some(Outcome::TimedOut);
        }
        Some(match answer? {
            Answer::No => Outcome::Declined,
            Answer::Yes | Answer::Secret(_) => Outcome::Approved,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a reply says, in words: `yes`, `no`, the value, or nothing.
    fn said(pending: &[Approval], key: Ed25519Key, text: &str) -> Option<String> {
        matching_reply(pending, key, text).map(|(k, a)| {
            assert_eq!(k, key);
            match a {
                Answer::Yes => "yes".into(),
                Answer::No => "no".into(),
                Answer::Secret(v) => format!("secret={}", *v),
            }
        })
    }

    #[test]
    fn matching_stops_at_the_deadline_or_disconnect() {
        let (reply, receiver) = mpsc::unbounded_channel();
        let key = [1; 32];
        let mut pending = [Approval {
            key,
            code: "0123456789abcdef".into(),
            secret: false,
            until: Instant::now() + Duration::from_secs(60),
            sent: None,
            reply,
        }];
        let yes = "yes 0123456789abcdef";
        assert_eq!(said(&pending, key, yes).as_deref(), Some("yes"));
        assert_eq!(
            said(&pending, key, "no 0123456789abcdef").as_deref(),
            Some("no")
        );
        for text in [
            "YES 0123456789abcdef",
            "Yes 0123456789ABCDEF ",
            "yes  0123456789abcdef",
            "yes\t0123456789abcdef",
            " yes 0123456789abcdef\r\n",
        ] {
            assert_eq!(
                said(&pending, key, text).as_deref(),
                Some("yes"),
                "{text:?}"
            );
        }
        assert_eq!(
            said(&pending, key, "NO 0123456789abcdef\n").as_deref(),
            Some("no")
        );
        for text in [
            "yes 0123456789abcdef now",
            "y 0123456789abcdef",
            "ok 0123456789abcdef",
            "yes 0123456789abcdee",
            "yes",
            "yes\u{a0}0123456789abcdef",
            "",
        ] {
            assert_eq!(said(&pending, key, text), None, "{text:?}");
        }
        // An approval takes no value.
        assert_eq!(said(&pending, key, "secret 0123456789abcdef pw"), None);
        drop(receiver);
        assert_eq!(said(&pending, key, yes), None);
        let (reply, _receiver) = mpsc::unbounded_channel();
        pending[0].reply = reply;
        pending[0].until = Instant::now();
        assert_eq!(said(&pending, key, yes), None);
    }

    /// ADR-051: a secret question takes `secret CODE VALUE` and `no CODE`,
    /// never `yes`; the value byte for byte.
    #[test]
    fn a_secret_is_taken_only_with_its_code() {
        let (reply, _receiver) = mpsc::unbounded_channel();
        let key = [2; 32];
        let pending = [Approval {
            key,
            code: "0123456789abcdef".into(),
            secret: true,
            until: Instant::now() + Duration::from_secs(60),
            sent: None,
            reply,
        }];
        let got = |t| said(&pending, key, t);
        assert_eq!(
            got("secret 0123456789abcdef p@ss w0rd ё").as_deref(),
            Some("secret=p@ss w0rd ё")
        );
        assert_eq!(
            got("Secret 0123456789ABCDEF  x ").as_deref(),
            Some("secret= x ")
        );
        assert_eq!(got("no 0123456789abcdef").as_deref(), Some("no"));
        for bad in [
            "yes 0123456789abcdef",
            "secret 0123456789abcdee pw",
            "secret 0123456789abcdef",
            "secret 0123456789abcdef a\nb",
            "pw",
        ] {
            assert_eq!(got(bad), None, "{bad:?}");
        }
        // Someone else, even with the code.
        assert_eq!(said(&pending, [3; 32], "secret 0123456789abcdef pw"), None);
    }

    #[test]
    fn a_secret_result_needs_a_value_and_carries_it_exactly() {
        let ok = r#"{"ok":true,"approval":"approved","secret":"a \"b\" ё"}"#;
        assert_eq!(
            secret_result(ok).map(|v| v.to_string()).ok().as_deref(),
            Some("a \"b\" ё")
        );
        assert!(matches!(
            secret_result(r#"{"ok":true,"approval":"declined"}"#),
            Err(Fail(1, _))
        ));
        assert!(matches!(
            secret_result(r#"{"ok":true,"approval":"timed_out"}"#),
            Err(Fail(4, _))
        ));
        for bad in [
            r#"{"ok":true,"approval":"approved"}"#,
            r#"{"ok":true,"approval":"approved","secret":""}"#,
            r#"{"ok":true,"approval":"declined","secret":"x"}"#,
            r#"{"ok":false,"approval":"approved","secret":"x"}"#,
            "invalid",
        ] {
            assert!(matches!(secret_result(bad), Err(Fail(6, _))), "{bad}");
        }
    }

    #[test]
    fn unexpected_socket_responses_cannot_approve_or_decline() {
        assert!(result(r#"{"ok":true,"approval":"approved"}"#).is_ok());
        assert!(matches!(
            result(r#"{"ok":true,"approval":"declined"}"#),
            Err(Fail(1, _))
        ));
        for unexpected in [
            r#"{"ok":true}"#,
            r#"{"ok":false,"code":1,"error":"old daemon error"}"#,
            r#"{"ok":false,"approval":"approved"}"#,
            r#"{"ok":true,"approval":"declined","approval":"approved"}"#,
            r#"{"ok":true,"approval":"approved","code":5}"#,
            "invalid",
        ] {
            assert!(
                matches!(result(unexpected), Err(Fail(6, _))),
                "{unexpected}"
            );
        }
    }
}
