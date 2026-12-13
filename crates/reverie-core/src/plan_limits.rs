//! Determine which account-wide limits justify moving work between plans.
use crate::plan_pace::UsageWindow;
use std::collections::{HashMap, hash_map::Entry};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Window {
    Weekly,
    FiveHour,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerminalLimit {
    pub window: Option<Window>,
    pub reset_at: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Exhaustion {
    Reading {
        window: Window,
        reset_at: Option<f64>,
    },
    Screen(TerminalLimit),
}

pub struct ProviderReading<'a> {
    pub account_id: &'a str,
    pub weekly: UsageWindow,
    pub five_hour: UsageWindow,
}

pub struct ScreenReading<'a> {
    pub account_id: &'a str,
    pub limit: TerminalLimit,
    pub observed_at: f64,
}

pub struct Policy {
    pub near_reset_ms: f64,
    pub screen_limit_ms: f64,
    pub room_weekly: f64,
    pub room_five_hour: f64,
}

#[derive(Debug, PartialEq)]
pub struct AccountLimit<'a> {
    pub account_id: &'a str,
    pub exhaustion: Exhaustion,
}

#[derive(Debug, PartialEq)]
pub struct Assessment<'a> {
    pub limits: Vec<AccountLimit<'a>>,
    pub expired_screens: Vec<usize>,
}

pub fn assess<'a>(
    readings: &[ProviderReading<'a>],
    screens: &[ScreenReading<'a>],
    now: f64,
    policy: &Policy,
) -> Assessment<'a> {
    let mut limits = Vec::<AccountLimit<'a>>::new();
    let mut covered = HashMap::<_, usize>::new();
    let mut providers = HashMap::new();
    for reading in readings {
        providers.entry(reading.account_id).or_insert(reading);
        if let Some(exhaustion) = from_provider(reading, now, policy) {
            match covered.entry(reading.account_id) {
                Entry::Occupied(entry) => limits[*entry.get()].exhaustion = exhaustion,
                Entry::Vacant(entry) => {
                    entry.insert(limits.len());
                    limits.push(AccountLimit {
                        account_id: reading.account_id,
                        exhaustion,
                    });
                }
            }
        }
    }
    let mut expired_screens = Vec::new();
    for (index, screen) in screens.iter().enumerate() {
        if now - screen.observed_at > policy.screen_limit_ms {
            expired_screens.push(index);
            continue;
        }
        if let Entry::Vacant(entry) = covered.entry(screen.account_id)
            && screen.limit.reset_at - now > policy.near_reset_ms
            && !providers
                .get(screen.account_id)
                .is_some_and(|row| has_room(row, policy))
        {
            entry.insert(limits.len());
            limits.push(AccountLimit {
                account_id: screen.account_id,
                exhaustion: Exhaustion::Screen(screen.limit),
            });
        }
    }
    Assessment {
        limits,
        expired_screens,
    }
}

fn from_provider(reading: &ProviderReading<'_>, now: f64, policy: &Policy) -> Option<Exhaustion> {
    let eligible = |window: UsageWindow| {
        window.used_percent.is_some_and(|used| used >= 100.0)
            && window
                .reset_at
                .is_none_or(|reset| reset - now > policy.near_reset_ms)
    };
    let (window, reset_at) = match (eligible(reading.weekly), eligible(reading.five_hour)) {
        (false, false) => return None,
        (false, true) => (Window::FiveHour, reading.five_hour.reset_at),
        (true, true)
            if reading.five_hour.reset_at.unwrap_or(f64::INFINITY)
                > reading.weekly.reset_at.unwrap_or(f64::INFINITY) =>
        {
            (Window::FiveHour, reading.five_hour.reset_at)
        }
        _ => (Window::Weekly, reading.weekly.reset_at),
    };
    Some(Exhaustion::Reading { window, reset_at })
}

fn has_room(reading: &ProviderReading<'_>, policy: &Policy) -> bool {
    reading
        .weekly
        .used_percent
        .is_some_and(|used| used < policy.room_weekly)
        && reading
            .five_hour
            .used_percent
            .is_some_and(|used| used < policy.room_five_hour)
}
