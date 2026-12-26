//! Resolve native provider notices against the Office clock.
pub mod codex;
mod quota;
pub use quota::Usage;
pub mod claude;

use jiff::{Span, Timestamp, civil::Date, tz::TimeZone};
use reverie_core::{
    plan_fallback,
    plan_limits::TerminalLimit,
    provider_usage::{self, Reset, ResetDate, WallReset, detect_reset},
    terminal_composer::admission::LimitSurface,
};
use reverie_time_zone::{load_intl_zone, system_zone};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

const DAY_MS: i64 = 86_400_000;

pub struct ModelLimit {
    pub family: &'static str,
    pub surface: Option<LimitSurface>,
    pub reset_at: Option<i64>,
}

pub fn model_limit(screen: &[u16], now_ms: f64) -> Option<ModelLimit> {
    let text = String::from_utf16_lossy(screen);
    let found = provider_usage::model_notice(&text)?;
    Some(ModelLimit {
        family: found.family,
        surface: found.surface,
        reset_at: reset(&found.reset_text, now_ms).map(|read| read.at),
    })
}

pub fn account_limit(screen: &[u16], now_ms: f64) -> Option<TerminalLimit> {
    let rows = plan_fallback::bottom_rows(screen);
    let found = reset(&rows, now_ms).filter(|read| read.at as f64 > now_ms)?;
    if provider_usage::model_notice(&String::from_utf16_lossy(screen)).is_some() {
        return None;
    }
    provider_usage::account_limit(&rows, &found)
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ScreenUsage {
    Limit,
    ExtraUsage,
    Clear,
}

pub fn screen_usage(screen: &[u16], now_ms: f64) -> ScreenUsage {
    let observation = plan_fallback::observe(screen);
    if observation.limit_words || reset(&observation.rows, now_ms).is_some() {
        return ScreenUsage::Limit;
    }
    let text = String::from_utf16_lossy(screen);
    if provider_usage::limit_visible(&text) {
        ScreenUsage::Limit
    } else if observation.extra_usage {
        ScreenUsage::ExtraUsage
    } else {
        ScreenUsage::Clear
    }
}

pub fn reset(clean: &[u16], now_ms: f64) -> Option<Reset<'_>> {
    reset_in(clean, now_ms, system_zone)
}

fn reset_in(clean: &[u16], now_ms: f64, local_zone: impl Fn() -> TimeZone) -> Option<Reset<'_>> {
    if !now_ms.is_finite() || now_ms.abs() > 8_640_000_000_000_000.0 {
        return None;
    }
    let now = Timestamp::from_millisecond(now_ms as i64).ok()?;
    let local = OnceLock::new();
    detect_reset(clean, now.as_millisecond(), |wall| {
        let named = wall.zone.and_then(load_intl_zone);
        let explicit = named
            .as_ref()
            .map(|zone| zone.to_offset(now).to_time_zone());
        let zone = explicit
            .as_ref()
            .unwrap_or_else(|| local.get_or_init(&local_zone));
        resolve(wall, now, zone, explicit.is_some())
    })
}

fn resolve(reset: WallReset<'_>, now: Timestamp, zone: &TimeZone, fixed: bool) -> Option<i64> {
    let today = now.to_zoned(zone.clone()).date();
    let now_ms = now.as_millisecond();
    let stamp = |date: Date| {
        zone.to_timestamp(date.at(reset.hour, reset.minute, 0, 0))
            .ok()
            .map(|time| time.as_millisecond())
    };
    match reset.date {
        ResetDate::MonthDay { month, day } => {
            let date = |year| {
                let year = if fixed && (0..=99).contains(&year) {
                    year + 1900
                } else {
                    year
                };
                Date::new(year, month, 1)
                    .ok()?
                    .checked_add(Span::new().days(day - 1))
                    .ok()
            };
            let first = stamp(date(today.year())?)?;
            if first < now_ms - 2 * DAY_MS {
                stamp(date(today.year() + 1)?)
            } else {
                Some(first)
            }
        }
        ResetDate::Weekday { sunday_index } => {
            let delta = (sunday_index - today.weekday().to_sunday_zero_offset()).rem_euclid(7);
            let first = stamp(today.checked_add(Span::new().days(delta)).ok()?)?;
            Some(if first <= now_ms {
                first + 7 * DAY_MS
            } else {
                first
            })
        }
        ResetDate::Daily => {
            let first = stamp(today)?;
            Some(if first <= now_ms {
                first + DAY_MS
            } else {
                first
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn notice(text: &str, now: &str) -> Option<i64> {
        reset(
            &text.encode_utf16().collect::<Vec<_>>(),
            at(now).as_millisecond() as f64,
        )
        .map(|read| read.at)
    }

    #[test]
    fn freezes_explicit_zone_offset_at_observation_for_provider_parity() {
        let read = notice(
            "You've hit your weekly limit · resets Nov 3 at 7am (America/New_York)",
            "2026-10-31T16:00:00Z",
        );
        assert_eq!(read, Some(at("2026-11-03T11:00:00Z").as_millisecond()));
    }

    #[test]
    fn supports_offset_zones_and_date_rollover_without_moving_retained_stale_limits() {
        let read = notice(
            "Limit reached · resets Jan 2, 3pm (+05:30)",
            "2026-12-30T16:00:00Z",
        );
        assert_eq!(read, Some(at("2027-01-02T09:30:00Z").as_millisecond()));
        let stale = notice(
            "Limit reached · resets Feb 31, 2pm (UTC)",
            "2026-03-03T16:00:00Z",
        );
        assert_eq!(stale, Some(at("2026-03-03T14:00:00Z").as_millisecond()));
    }

    #[test]
    fn unknown_provider_zone_uses_the_office_local_clock() {
        let frame: Vec<_> = "Limit reached · resets 8pm (Etc/Unknown)"
            .encode_utf16()
            .collect();
        let now = at("2026-12-30T23:00:00Z").as_millisecond();
        let found = reset_in(&frame, now as f64, || {
            load_intl_zone("America/Indiana/Indianapolis").unwrap()
        })
        .unwrap();
        assert_eq!(found.at, at("2026-12-31T01:00:00Z").as_millisecond());
    }
}
