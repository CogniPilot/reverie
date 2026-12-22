//! Resolve the IANA keys stored in Reverie's existing configuration.
use jiff::{
    SignedDuration, Timestamp,
    tz::{Offset, TimeZone},
};
use std::path::Path;

fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && !key.starts_with('/')
        && !key.contains('\0')
        && key.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

/// Read an exact zone key from TZDIR, the system directories, or the bundled database.
pub fn load_zone(key: &str) -> Option<TimeZone> {
    if !valid_key(key) {
        return None;
    }
    let override_dir = std::env::var_os("TZDIR").filter(|path| !path.is_empty());
    for directory in override_dir.iter().map(Path::new).chain(
        [
            "/usr/share/zoneinfo",
            "/usr/lib/zoneinfo",
            "/usr/share/lib/zoneinfo",
            "/etc/zoneinfo",
        ]
        .into_iter()
        .map(Path::new),
    ) {
        let file = directory.join(key);
        if file.is_file() {
            return std::fs::read(&file)
                .ok()
                .and_then(|bytes| TimeZone::tzif(key, &bytes).ok());
        }
    }
    let zone = jiff::tz::db().get(key).ok()?;
    (zone.iana_name() == Some(key)).then_some(zone)
}

/// Apply the Board's two-offset rule to a wall time encoded as if it were UTC.
pub fn board_wall_time(wall: Timestamp, zone: &TimeZone) -> Result<Timestamp, jiff::Error> {
    let offset = |at| SignedDuration::from_secs(i64::from(zone.to_offset(at).seconds()));
    let first = wall.checked_sub(offset(wall))?;
    wall.checked_sub(offset(first))
}

/// Board imports previously accepted Intl's case-insensitive time zone keys.
pub fn load_board_zone(key: &str) -> Option<TimeZone> {
    if !valid_key(key) {
        return None;
    }
    load_zone(key).or_else(|| jiff::tz::db().get(key).ok())
}

/// Zones accepted by Intl, including signed UTC offsets.
pub fn load_intl_zone(key: &str) -> Option<TimeZone> {
    load_board_zone(key)
        .filter(|zone| !zone.is_unknown())
        .or_else(|| fixed_offset_zone(key))
}

pub fn system_zone() -> TimeZone {
    TimeZone::system()
}

pub struct Calendar {
    pub day: String,
    pub week: String,
}

/// Local ISO calendar date and week, with UTC as the fallback for unknown zones.
pub fn chat_calendar(millis: i64, key: &str) -> Result<Calendar, jiff::Error> {
    let zone = load_intl_zone(key).unwrap_or(TimeZone::UTC);
    let date = Timestamp::from_millisecond(millis)?.to_zoned(zone).date();
    let week = date.iso_week_date();
    Ok(Calendar {
        day: date.to_string(),
        week: format!("{:04}-W{:02}", week.year(), week.week()),
    })
}

/// A moment as the console shows it to people and agents (`Intl.DateTimeFormat('en-US')` with a short
/// month, seconds and a short zone name), in the owner's zone or UTC.
pub fn display_time(millis: i64, key: &str) -> Option<String> {
    let zone = load_intl_zone(key).unwrap_or(TimeZone::UTC);
    let moment = Timestamp::from_millisecond(millis).ok()?;
    let local = moment.to_zoned(zone.clone());
    let info = zone.to_offset_info(moment);
    let clock = local.strftime("%b %-d, %Y, %-I:%M:%S %p").to_string();
    Some(format!(
        "{clock} {}",
        short_zone_name(info.abbreviation(), info.offset())
    ))
}

/// The short zone name the en-US locale shows: the usual abbreviation for US zones and UTC, otherwise the
/// offset from GMT in hours and, when needed, minutes.
fn short_zone_name(abbreviation: &str, offset: Offset) -> String {
    const NAMED: [&str; 13] = [
        "UTC", "EST", "EDT", "CST", "CDT", "MST", "MDT", "PST", "PDT", "AKST", "AKDT", "HST", "HDT",
    ];
    if NAMED.contains(&abbreviation) {
        return abbreviation.to_owned();
    }
    let seconds = offset.seconds();
    if seconds == 0 {
        return "GMT".to_owned();
    }
    let sign = if seconds < 0 { '-' } else { '+' };
    let minutes = seconds.unsigned_abs() / 60;
    match minutes % 60 {
        0 => format!("GMT{sign}{}", minutes / 60),
        rest => format!("GMT{sign}{}:{rest:02}", minutes / 60),
    }
}

fn fixed_offset_zone(key: &str) -> Option<TimeZone> {
    let mut chars = key.chars();
    let sign = match chars.next()? {
        '+' => 1,
        '-' | '−' => -1,
        _ => return None,
    };
    let parts = chars.as_str().as_bytes();
    let (hours, minutes) = match parts {
        [hours @ .., b':', first, second] if hours.len() == 2 => {
            (pair(hours)?, pair(&[*first, *second])?)
        }
        [first, second, third, fourth] => (pair(&[*first, *second])?, pair(&[*third, *fourth])?),
        [_, _] => (pair(parts)?, 0),
        _ => return None,
    };
    if hours >= 24 || minutes >= 60 {
        return None;
    }
    Some(
        Offset::from_seconds(sign * (hours * 3600 + minutes * 60))
            .ok()?
            .to_time_zone(),
    )
}

fn pair(digits: &[u8]) -> Option<i32> {
    if digits.iter().all(u8::is_ascii_digit) {
        std::str::from_utf8(digits).ok()?.parse().ok()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn display_time_matches_the_browser_short_form() {
        let at = 1_766_059_637_000;
        for (zone, shown) in [
            ("UTC", "Dec 18, 2025, 12:07:17 PM UTC"),
            ("America/New_York", "Dec 18, 2025, 7:07:17 AM EST"),
            ("Asia/Kolkata", "Dec 18, 2025, 5:37:17 PM GMT+5:30"),
            ("Europe/Berlin", "Dec 18, 2025, 1:07:17 PM GMT+1"),
            (
                "America/Indiana/Indianapolis",
                "Dec 18, 2025, 7:07:17 AM EST",
            ),
            ("not/a zone", "Dec 18, 2025, 12:07:17 PM UTC"),
            ("Europe/London", "Dec 18, 2025, 12:07:17 PM GMT"),
            ("America/Phoenix", "Dec 18, 2025, 5:07:17 AM MST"),
            ("Pacific/Honolulu", "Dec 18, 2025, 2:07:17 AM HST"),
            ("America/Anchorage", "Dec 18, 2025, 3:07:17 AM AKST"),
            ("Asia/Kathmandu", "Dec 18, 2025, 5:52:17 PM GMT+5:45"),
            ("America/St_Johns", "Dec 18, 2025, 8:37:17 AM GMT-3:30"),
        ] {
            assert_eq!(
                super::display_time(at, zone).as_deref(),
                Some(shown),
                "{zone}"
            );
        }
    }

    use super::*;

    #[test]
    fn archive_week_follows_the_company_calendar() {
        let monday: Timestamp = "2026-01-05T01:30:00Z".parse().unwrap();
        let at = monday.as_millisecond();
        assert_eq!(chat_calendar(at, "UTC").unwrap().week, "2026-W02");
        let company = chat_calendar(at, "America/Indiana/Indianapolis").unwrap();
        assert_eq!(company.day, "2026-01-04");
        assert_eq!(company.week, "2026-W01");
        for key in ["-03:30", "-0330", "−03"] {
            assert_eq!(chat_calendar(at, key).unwrap().week, "2026-W01");
        }
        assert_eq!(chat_calendar(at, "-24:00").unwrap().week, "2026-W02");
        assert_eq!(chat_calendar(at, "invalid/zone").unwrap().week, "2026-W02");
    }
}
