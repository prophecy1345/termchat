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
    // `+0200` or `+02:00`, nothing else (audit 2026-12-12, finding 10).
    let digits = match (digits.len(), digits.as_bytes().get(2)) {
        (4, _) => digits.to_string(),
        (5, Some(b':')) => format!("{}{}", &digits[..2], &digits[3..]),
        _ => return None,
    };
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
    let (_, month, day) = civil_from_days(days);
    (month == m && day == d).then_some(days)
}

/// Year, month and day of day `z` since 1970-01-01; callers keep `z` small.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (mp + if mp < 10 { 3 } else { -9 }) as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

fn civil_parts(ts: u64) -> (i64, u32, u32, u32, u32) {
    let (y, m, d) = civil_from_days((ts / 86_400) as i64);
    let secs = ts % 86_400;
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

/// Parses `YYYY-MM-DD HH:MM` as local time, or with `UTC` or an offset such
/// as `+02:00` after it, and returns Unix UTC seconds. A local time the clocks
/// skip is refused, and one they pass twice needs the offset (audit
/// 2026-12-08, finding 2). Without platform offset information the input is
/// read as UTC, matching the displayed fallback.
pub fn parse_event_time(text: &str) -> Result<u64, String> {
    parse_with(text, utc_offset_at)
}

fn parse_with(text: &str, offset_at: impl Fn(u64) -> Option<i32>) -> Result<u64, String> {
    let bad = || "use YYYY-MM-DD HH:MM".to_string();
    let mut parts = text.split_whitespace();
    let (date, time) = (parts.next().ok_or_else(bad)?, parts.next().ok_or_else(bad)?);
    let given = match parts.next() {
        None => None,
        Some("UTC") => Some(0),
        Some(o) => Some(parse_offset(o).ok_or_else(|| "write the offset as +02:00".to_string())?),
    };
    if parts.next().is_some() {
        return Err(bad());
    }
    let number = |p: Option<&str>| p.and_then(|p| p.parse::<u32>().ok()).ok_or_else(bad);
    let mut dp = date.split('-');
    // Four digits keep the day count far from overflow (finding 10).
    let y = i64::from(number(dp.next())?);
    if !(1..=9999).contains(&y) {
        return Err(bad());
    }
    let (mo, da) = (number(dp.next())?, number(dp.next())?);
    let mut tp = time.split(':');
    let (hh, mm) = (number(tp.next())?, number(tp.next())?);
    if dp.next().is_some() || tp.next().is_some() || hh > 23 || mm > 59 {
        return Err(bad());
    }
    let days = days_from_civil(y, mo, da).ok_or_else(bad)?;
    let naive = days * 86_400 + i64::from(hh) * 3600 + i64::from(mm) * 60;
    let at = |offset: i32| naive - i64::from(offset) * 60;
    let ts = match given {
        Some(offset) => at(offset),
        None => {
            // The offsets a day either side: a local time is valid under
            // each that holds at the moment it gives.
            let near = |d: i64| offset_at((naive + d).max(0) as u64).unwrap_or(0);
            let mut valid: Vec<i64> = [near(-86_400), near(86_400)]
                .into_iter()
                .map(at)
                .filter(|ts| {
                    offset_at((*ts).max(0) as u64).unwrap_or(0) == (naive - ts) as i32 / 60
                })
                .collect();
            valid.dedup();
            match valid[..] {
                [ts] => ts,
                [] => return Err("that time does not exist here: the clocks skip it".into()),
                _ => {
                    return Err(
                        "that time happens twice here: add the offset, as in 02:30 +02:00".into(),
                    );
                }
            }
        }
    };
    u64::try_from(ts).map_err(|_| bad())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_arithmetic_round_trips() {
        for (y, m, d) in [(1970, 1, 1), (2026, 12, 8), (2024, 2, 29), (2000, 2, 29)] {
            let days = days_from_civil(y, m, d).unwrap();
            assert_eq!(civil_from_days(days), (y, m, d));
        }
        assert_eq!(days_from_civil(2023, 2, 29), None);
    }

    /// Audit 2026-12-08, finding 2: Europe/Belgrade, spring 2027-03-28 at
    /// 01:00 UTC (+60 to +120) and autumn 2027-10-31 at 01:00 UTC (+120 to +60).
    #[test]
    fn clock_changes_are_refused_or_asked() {
        let spring = 1_806_195_600; // 2027-03-28 01:00 UTC
        let autumn = 1_824_944_400; // 2027-10-31 01:00 UTC
        let belgrade = |ts: u64| {
            Some(if (spring..autumn).contains(&ts) {
                120
            } else {
                60
            })
        };
        let parse = |t| parse_with(t, belgrade);
        assert!(
            parse("2027-03-28 02:30")
                .unwrap_err()
                .contains("does not exist")
        );
        assert_eq!(parse("2027-03-28 03:30"), Ok(spring + 30 * 60));
        assert_eq!(parse("2027-03-28 01:30"), Ok(spring - 30 * 60));
        assert!(parse("2027-10-31 02:30").unwrap_err().contains("twice"));
        assert_eq!(parse("2027-10-31 02:30 +02:00"), Ok(autumn - 30 * 60));
        assert_eq!(parse("2027-10-31 02:30 +0100"), Ok(autumn + 30 * 60));
        assert_eq!(parse("2027-10-31 03:30"), Ok(autumn + 90 * 60));
        assert_eq!(parse("2027-07-01 12:00 UTC"), Ok(1_814_443_200));
        assert!(parse("2027-02-30 12:00").is_err());
        assert!(parse("2027-07-01 12:00 soon").is_err());
        // No platform offsets: read as UTC.
        assert_eq!(parse_with("2027-07-01 12:00", |_| None), Ok(1_814_443_200));
    }

    #[test]
    fn offset_text_is_strict() {
        assert_eq!(parse_offset("+0230"), Some(150));
        assert_eq!(parse_offset("-0500"), Some(-300));
        assert_eq!(parse_offset("+02:30"), Some(150));
        assert_eq!(parse_offset("UTC"), None);
        assert_eq!(parse_offset("+2460"), None);
    }
    #[test]
    fn a_malformed_offset_is_refused() {
        assert!(parse_event_time("2027-03-28 15:00 +01::30").is_err());
    }
    #[test]
    fn a_huge_year_is_refused() {
        assert!(parse_event_time("999999999999 01:00 UTC").is_err());
        assert!(parse_event_time("999999999999-01-01 01:00 UTC").is_err());
    }
}
