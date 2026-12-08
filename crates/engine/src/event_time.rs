//! Local event-time conversion without a calendar dependency (ADR-066).

use std::collections::HashMap;
use std::process::Command;
use std::sync::{Mutex, OnceLock};

fn cache() -> &'static Mutex<HashMap<u64, Option<i32>>> {
    static CACHE: OnceLock<Mutex<HashMap<u64, Option<i32>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The local offset east of UTC in minutes at `ts`, or `None` when the
/// platform command cannot say. The command runs without a shell.
pub fn utc_offset_at(ts: u64) -> Option<i32> {
    if let Some(hit) = cache().lock().ok()?.get(&ts) {
        return *hit;
    }
    let out = platform_offset(ts);
    if let Ok(mut cache) = cache().lock() {
        if cache.len() > 512 {
            cache.clear();
        }
        cache.insert(ts, out);
    }
    out
}

#[cfg(target_os = "macos")]
fn platform_offset(ts: u64) -> Option<i32> {
    parse_offset_command(
        Command::new("date")
            .arg("-r")
            .arg(ts.to_string())
            .arg("+%z")
            .output()
            .ok()?,
    )
}

#[cfg(all(unix, not(target_os = "macos")))]
fn platform_offset(ts: u64) -> Option<i32> {
    parse_offset_command(
        Command::new("date")
            .arg("-d")
            .arg(format!("@{ts}"))
            .arg("+%z")
            .output()
            .ok()?,
    )
}

#[cfg(windows)]
fn platform_offset(ts: u64) -> Option<i32> {
    let script = format!(
        "$o=[TimeZoneInfo]::Local.GetUtcOffset([DateTimeOffset]::FromUnixTimeSeconds({ts})); '{{0}}{{1:00}}' -f $(if($o.Sign() -lt 0){{'-'}}else{{'+'}}),[math]::Abs($o.Hours)*100+[math]::Abs($o.Minutes)"
    );
    parse_offset_command(
        Command::new("powershell")
            .arg("-NoProfile")
            .arg("-Command")
            .arg(script)
            .output()
            .ok()?,
    )
}

#[cfg(not(any(unix, windows)))]
fn platform_offset(_ts: u64) -> Option<i32> {
    None
}

fn parse_offset_command(out: std::process::Output) -> Option<i32> {
    if !out.status.success() {
        return None;
    }
    parse_offset(std::str::from_utf8(&out.stdout).ok()?.trim())
}

fn parse_offset(text: &str) -> Option<i32> {
    let text = text
        .strip_prefix('\"')
        .unwrap_or(text)
        .strip_suffix('\"')
        .unwrap_or(text);
    let (sign, digits) = match text.as_bytes().first()? {
        b'+' => (1, &text[1..]),
        b'-' => (-1, &text[1..]),
        _ => return None,
    };
    let digits = digits.replace(':', "");
    if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let hours = digits[..2].parse::<i32>().ok()?;
    let minutes = digits[2..].parse::<i32>().ok()?;
    (hours < 24 && minutes < 60).then_some(sign * (hours * 60 + minutes))
}

fn days_from_civil(y: i64, m: u32, d: u32) -> Option<i64> {
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (i64::from(m) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let (month, day) = civil_from_days(days)?;
    (month == m && day == d).then_some(days)
}

fn civil_from_days(z: i64) -> Option<(u32, u32)> {
    let z = z.checked_add(719_468)?;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let _y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = u32::try_from(doy - (153 * mp + 2) / 5 + 1).ok()?;
    let m = u32::try_from(mp + if mp < 10 { 3 } else { -9 }).ok()?;
    Some((m, d))
}

fn civil_parts(ts: u64) -> (i64, u32, u32, u32, u32) {
    let days = (ts / 86_400) as i64;
    let secs = ts % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (mp + if mp < 10 { 3 } else { -9 }) as u32;
    if m <= 2 {
        y += 1;
    }
    (y, m, d, (secs / 3600) as u32, ((secs / 60) % 60) as u32)
}

/// `ts` shown as `YYYY-MM-DD HH:MM` in the device's local time when known;
/// otherwise in UTC, marked so nobody mistakes it for local time.
pub fn show_event_time(ts: u64) -> String {
    let offset = utc_offset_at(ts);
    let shown = ts as i64 + i64::from(offset.unwrap_or(0)) * 60;
    let (y, m, d, hh, mm) = civil_parts(shown.max(0) as u64);
    let suffix = if offset.is_some() { "" } else { " UTC" };
    format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}{suffix}")
}

/// Parses `YYYY-MM-DD HH:MM` as local time and returns Unix UTC seconds.
/// The offset is evaluated at the entered moment, with one refinement pass
/// for daylight-saving boundaries. Without platform offset information the
/// input is read as UTC, matching the displayed fallback.
pub fn parse_event_time(text: &str) -> Result<u64, String> {
    let bad = || "use YYYY-MM-DD HH:MM".to_string();
    let (date, time) = text.trim().split_once(' ').ok_or_else(bad)?;
    let mut dp = date.split('-');
    let y = dp
        .next()
        .ok_or_else(bad)?
        .parse::<i64>()
        .map_err(|_| bad())?;
    let mo = dp
        .next()
        .ok_or_else(bad)?
        .parse::<u32>()
        .map_err(|_| bad())?;
    let da = dp
        .next()
        .ok_or_else(bad)?
        .parse::<u32>()
        .map_err(|_| bad())?;
    if dp.next().is_some() {
        return Err(bad());
    }
    let mut tp = time.split(':');
    let hh = tp
        .next()
        .ok_or_else(bad)?
        .parse::<u32>()
        .map_err(|_| bad())?;
    let mm = tp
        .next()
        .ok_or_else(bad)?
        .parse::<u32>()
        .map_err(|_| bad())?;
    if tp.next().is_some() || hh > 23 || mm > 59 {
        return Err(bad());
    }
    let days = days_from_civil(y, mo, da).ok_or_else(bad)?;
    let naive = (days * 86_400 + i64::from(hh) * 3600 + i64::from(mm) * 60).max(0) as u64;
    let first = utc_offset_at(naive).unwrap_or(0);
    let guess = naive as i64 - i64::from(first) * 60;
    let second = utc_offset_at(guess.max(0) as u64).unwrap_or(first);
    let ts = naive as i64 - i64::from(second) * 60;
    if ts < 0 {
        return Err(bad());
    }
    Ok(ts as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_arithmetic_round_trips() {
        for (y, m, d) in [(1970, 1, 1), (2026, 12, 8), (2024, 2, 29), (2000, 2, 29)] {
            let days = days_from_civil(y, m, d).unwrap();
            assert_eq!(civil_from_days(days), Some((m, d)));
        }
        assert_eq!(days_from_civil(2023, 2, 29), None);
    }

    #[test]
    fn offset_text_is_strict() {
        assert_eq!(parse_offset("+0230"), Some(150));
        assert_eq!(parse_offset("-0500"), Some(-300));
        assert_eq!(parse_offset("+02:30"), Some(150));
        assert_eq!(parse_offset("UTC"), None);
        assert_eq!(parse_offset("+2460"), None);
    }
}
