//! Spoken text. Terminal control belongs only to the input loop.
use super::*;
use data::{Once, Status};

pub(super) fn clean(text: &str) -> String {
    engine::clean_text(text)
        .replace(['\n', '\u{2028}', '\u{2029}'], " ")
        .replace(|c: char| ('\u{2500}'..='\u{259f}').contains(&c), " ")
}

pub(super) fn local(at: u64) -> (String, String) {
    let minute = at / 60 * 60;
    let offset = engine::event_time::utc_offset_at(minute);
    let ts = minute.saturating_add_signed(i64::from(offset.unwrap_or_default()) * 60);
    let (mut date, time) = calendar(ts);
    if offset.is_none() {
        date.push_str(" (local time unavailable, using UTC)");
    }
    (date, time)
}

fn calendar(ts: u64) -> (String, String) {
    let weekdays = [
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
    ];
    let months = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let stamp = engine::utc_minute(ts);
    let mut parts = stamp.split(['-', ' ']);
    let year = parts.next().unwrap_or_default();
    let month = parts
        .next()
        .and_then(|s| s.parse::<usize>().ok())
        .and_then(|n| n.checked_sub(1))
        .and_then(|n| months.get(n))
        .unwrap_or(&"");
    let day = parts.next().unwrap_or_default().trim_start_matches('0');
    let weekday = weekdays[((ts / 86400) % 7) as usize];
    (
        format!("{weekday}, {day} {month} {year}"),
        parts.next().unwrap_or_default().into(),
    )
}

pub(super) fn status(msg: &Msg) -> Option<&'static str> {
    if !msg.mine || msg.status == Status::System {
        return None;
    }
    Some(match &msg.status {
        _ if msg.read => "read",
        _ if msg.delivered => "delivered",
        Status::Queued => "queued",
        Status::Sending(_) => "sending",
        Status::Sent => "accepted by relay",
        Status::Failed(_) => "failed",
        _ => return None,
    })
}

pub(super) fn delivery(n: usize, msg: &Msg) -> Option<String> {
    let state = status(msg)?;
    let reason = match &msg.status {
        Status::Failed(why) if state == "failed" => format!(": {why}"),
        _ => String::new(),
    };
    Some(format!("Message {n} {state}{reason}"))
}

pub(super) fn contact(m: &Main, c: &Contact, n: usize) -> String {
    let name = m.engine.name(c).replace('·', ", fingerprint starts ");
    if m.engine.is_request(&c.key) {
        return format!("Contact request {n} from {name}, /accept {n}");
    }
    let warning = if c.blocked {
        ", blocked"
    } else if c.left {
        ", left"
    } else if c.ai {
        ", AI, no end-to-end encryption"
    } else if !c.notes && !c.verified {
        ", not verified"
    } else {
        ""
    };
    format!("Chat {n}, {name}{warning}, {} unread", c.unread)
}

pub(super) fn message(m: &Main, row: usize, n: usize, time: &str, reply: Option<usize>) -> String {
    let msg = &m.messages()[row];
    let group = m.current_group();
    if msg.status == Status::System {
        let label = group.map_or_else(|| "System".into(), |g| format!("Group {}", g.name()));
        return format!("{label} at {time}: {}", msg.text);
    }
    let who = if msg.mine {
        "you".into()
    } else if let Some(c) = m.current() {
        m.engine.name(c).replace('·', ", fingerprint starts ")
    } else {
        msg.author
            .and_then(|k| group?.display_name_of(&k))
            .unwrap_or_else(|| "someone".into())
    };
    let from = format!("{n} from {who} at {time}");
    if let Some(secret) = &msg.once {
        return if msg.mine {
            format!("Secret {n} sent at {time}")
        } else if matches!(secret, Once::Held(_)) {
            format!("Secret {from}, open once with /open {n}")
        } else {
            format!("Secret {n} opened")
        };
    }
    if msg.deleted {
        return format!("Message {n} no longer available");
    }
    if let Some(f) = &msg.file {
        let kind = if f.offered() {
            "File offer"
        } else if f.picture {
            "Image file"
        } else {
            "File"
        };
        let size = if f.size < 1024 {
            format!("{} bytes", f.size)
        } else {
            format!("{} KiB", f.size.div_ceil(1024))
        };
        let save = if msg.mine {
            ""
        } else {
            ", save it in termchat"
        };
        return format!("{kind} {from}: {}, {size}{save}", f.name);
    }
    if let Some(g) = m.group_index() {
        if msg.poll.is_some()
            && let Some(p) = m.engine.group_poll(g, row)
        {
            let options = p
                .options
                .iter()
                .map(|o| format!("{} {} votes", o.text, o.voters.len()))
                .collect::<Vec<_>>()
                .join(", ");
            let state = if p.closed { "closed, " } else { "" };
            return format!("Poll {from}, {state}{options}: {}", msg.text);
        }
        if msg.event.is_some()
            && let Some(e) = m.engine.group_event(g, row)
        {
            let (day, start) = local(e.starts_at);
            let state = if e.cancelled { "cancelled, " } else { "" };
            return format!("Event {from}, {state}starts {day} at {start}: {}", msg.text);
        }
    }
    let kind = if msg.edited {
        "Edited message"
    } else {
        "Message"
    };
    let reply = reply.map_or_else(String::new, |r| format!(" in reply to {r}"));
    format!("{kind} {n} from {who}{reply} at {time}: {}", msg.text)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dates_and_untrusted_text() {
        assert_eq!(
            calendar(1797238860),
            ("Monday, 14 December 2026".into(), "09:01".into())
        );
        assert_eq!(
            calendar(0),
            ("Thursday, 1 January 1970".into(), "00:00".into())
        );
        assert_eq!(clean("a\nb\u{2028}c│─┌\x1b[31m\r"), "a b c   [31m");
    }
}
