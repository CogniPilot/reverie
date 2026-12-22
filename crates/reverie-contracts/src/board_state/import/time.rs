use super::{BoardError, Result, malformed};
use jiff::{Timestamp, civil::Date, tz::TimeZone};
use reverie_time_zone::{board_wall_time, load_board_zone};

const HOUR_MS: f64 = 3_600_000.0;
const DAY_MS: i64 = 86_400_000;

pub(super) struct Calendar<'a> {
    id: &'a str,
    zone: Option<TimeZone>,
}

impl<'a> Calendar<'a> {
    pub(super) fn new(id: &'a str) -> Self {
        Self {
            id,
            zone: load_board_zone(id),
        }
    }

    pub(super) fn stamp(&self, stamp: &[u16]) -> Result<i64> {
        let stamp = String::from_utf16_lossy(stamp);
        let bad = || {
            malformed(format!(
                "Not a YYYY-MM-DD or YYYY-MM-DDTHH:MM time: {stamp}"
            ))
        };
        let wall = match stamp.as_bytes() {
            [a, b, c, d, b'-', e, f, b'-', g, h]
                if [a, b, c, d, e, f, g, h]
                    .iter()
                    .all(|digit| digit.is_ascii_digit()) =>
            {
                0.0
            }
            [a, b, c, d, b'-', e, f, b'-', g, h, b'T', i, j, b':', k, l]
                if [a, b, c, d, e, f, g, h, i, j, k, l]
                    .iter()
                    .all(|digit| digit.is_ascii_digit()) =>
            {
                stamp[11..13].parse::<f64>().map_err(|_| bad())?
                    + stamp[14..16].parse::<f64>().map_err(|_| bad())? / 60.0
            }
            _ => return Err(bad()),
        };
        self.wall(&stamp[..10], wall)
    }

    pub(super) fn wall(&self, date: &str, hours: f64) -> Result<i64> {
        let bad_date = || malformed(format!("Not a date: {date}"));
        let mut date_parts = date.split('-');
        let year = date_part(&mut date_parts).ok_or_else(bad_date)?;
        let month = date_part(&mut date_parts).ok_or_else(bad_date)?;
        let day = date_part(&mut date_parts).ok_or_else(bad_date)?;
        let wall = utc_wall(year, month, day, hours).ok_or_else(bad_date)?;
        let zone = self
            .zone
            .as_ref()
            .ok_or_else(|| malformed(format!("Invalid time zone specified: {}", self.id)))?;
        board_wall_time(wall, zone)
            .map(|stamp| stamp.as_millisecond())
            .map_err(|_| {
                BoardError::new(
                    400,
                    "Import failed: Wall time is outside the supported range",
                )
            })
    }
}

fn date_part<'a>(parts: &mut impl Iterator<Item = &'a str>) -> Option<i64> {
    parts.next()?.trim().parse().ok().filter(|part| *part != 0)
}

fn utc_wall(year: i64, month: i64, day: i64, hours: f64) -> Option<Timestamp> {
    // Match Date.UTC's month rollover and two-digit year interpretation.
    let year = if (1..=99).contains(&year) {
        year + 1900
    } else {
        year
    };
    let months = year.checked_mul(12)?.checked_add(month.checked_sub(1)?)?;
    let first = Date::new(
        months.div_euclid(12).try_into().ok()?,
        (months.rem_euclid(12) + 1).try_into().ok()?,
        1,
    )
    .ok()?
    .at(0, 0, 0, 0)
    .to_zoned(TimeZone::UTC)
    .ok()?
    .timestamp();
    let ms = hours * HOUR_MS;
    if !ms.is_finite() || ms.abs() > 9_007_199_254_740_991.0 {
        return None;
    }
    let base = ms.floor();
    let rounded = base as i64 + i64::from(ms - base >= 0.5);
    let delta = day
        .checked_sub(1)?
        .checked_mul(DAY_MS)?
        .checked_add(rounded)?;
    Timestamp::from_millisecond(first.as_millisecond().checked_add(delta)?).ok()
}
