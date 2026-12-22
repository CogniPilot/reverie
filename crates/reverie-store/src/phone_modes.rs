//! Installed phone leases and owner preferences, keyed by permanent employee.
mod file;

use crate::error::{Result, StoreError, StoreFault};
use reverie_core::chat_delivery::AlertMode;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub const MAX_LEASE_MS: u32 = 8 * 60 * 60 * 1000;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Ring,
    Vibrate,
    Silent,
}

impl Mode {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "ring" => Some(Self::Ring),
            "vibrate" => Some(Self::Vibrate),
            "silent" => Some(Self::Silent),
            _ => None,
        }
    }
}

impl From<Mode> for AlertMode {
    fn from(value: Mode) -> Self {
        match value {
            Mode::Ring => Self::Ring,
            Mode::Vibrate => Self::Vibrate,
            Mode::Silent => Self::Silent,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
struct Lease {
    mode: Mode,
    until: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    since: Option<f64>,
}

impl Lease {
    fn start(self) -> f64 {
        self.since.unwrap_or(self.until - f64::from(MAX_LEASE_MS))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
struct Preference {
    mode: Mode,
    at: f64,
}

#[derive(Clone, Debug, Default)]
struct Snapshot {
    leases: BTreeMap<String, Lease>,
    preferences: BTreeMap<String, Preference>,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(tag = "source", rename_all = "lowercase")]
pub enum Status {
    Lease { mode: Mode, until: f64, then: Mode },
    Preference { mode: Mode },
    Default { mode: Mode },
}

impl Status {
    pub fn mode(self) -> Mode {
        match self {
            Self::Lease { mode, .. } | Self::Preference { mode } | Self::Default { mode } => mode,
        }
    }
}

impl Snapshot {
    fn bounded(mut self, now: f64) -> Self {
        for lease in self.leases.values_mut() {
            lease.until = lease.until.min(now + f64::from(MAX_LEASE_MS));
        }
        self
    }

    fn status(&self, id: &str, now: f64, fallback: Mode) -> Status {
        let preference = self.preferences.get(id);
        let baseline = preference.map_or(fallback, |item| item.mode);
        let lease = self.leases.get(id).filter(|lease| {
            lease.until > now && preference.is_none_or(|previous| lease.start() > previous.at)
        });
        match (lease, preference) {
            (Some(lease), _) => Status::Lease {
                mode: lease.mode,
                until: lease.until,
                then: baseline,
            },
            (None, Some(_)) => Status::Preference { mode: baseline },
            (None, None) => Status::Default { mode: baseline },
        }
    }
}

#[derive(Clone, Copy)]
enum Choice {
    Timed { mode: Mode, duration_ms: f64 },
    Lasting(Mode),
}

#[derive(Default)]
pub struct PhoneModes {
    root: Option<PathBuf>,
    snapshot: Snapshot,
    held: bool,
}

impl PhoneModes {
    pub fn new(root: Option<PathBuf>) -> Self {
        Self {
            root,
            ..Self::default()
        }
    }

    pub fn held(&self) -> bool {
        self.held
    }

    pub fn reload(&mut self, now: f64) -> Result<()> {
        if let Some(root) = &self.root {
            self.held = true;
            self.snapshot = file::load(root)?.bounded(now);
            self.held = false;
        }
        Ok(())
    }

    pub fn status(&self, id: &str, now: f64, fallback: Mode) -> Status {
        self.snapshot.status(id, now, fallback)
    }

    pub fn set(&mut self, id: &str, mode: Mode, duration_ms: f64, now: f64) -> Result<()> {
        if !valid_duration(duration_ms) {
            return Err(invalid());
        }
        self.change(id, now, Choice::Timed { mode, duration_ms })
    }

    pub fn prefer(&mut self, id: &str, mode: Mode, now: f64) -> Result<()> {
        self.change(id, now, Choice::Lasting(mode))
    }

    fn change(&mut self, id: &str, now: f64, choice: Choice) -> Result<()> {
        if self.held || !now.is_finite() || id.is_empty() {
            return Err(invalid());
        }
        if let Some(root) = &self.root {
            self.snapshot = file::change(root, id, now, choice, || true)?.bounded(now);
        } else {
            self.snapshot.change(id, now, choice);
        }
        Ok(())
    }
}

impl Snapshot {
    fn change(&mut self, id: &str, now: f64, choice: Choice) {
        let previous = self
            .preferences
            .get(id)
            .map_or(f64::NEG_INFINITY, |item| item.at);
        match choice {
            Choice::Timed { mode, duration_ms } => {
                self.leases.insert(
                    id.to_owned(),
                    Lease {
                        mode,
                        until: now + duration_ms,
                        since: Some(now.max(previous + 1.)),
                    },
                );
            }
            Choice::Lasting(mode) => {
                let start = self
                    .leases
                    .get(id)
                    .copied()
                    .map_or(f64::NEG_INFINITY, Lease::start);
                self.preferences.insert(
                    id.to_owned(),
                    Preference {
                        mode,
                        at: now.max(previous.max(start) + 1.),
                    },
                );
            }
        }
    }
}

pub fn effective(root: &Path, employee: &str, now: i64) -> Result<AlertMode> {
    Ok(read_status(root, employee, now as f64)?.mode().into())
}

pub fn read_status(root: &Path, employee: &str, now: f64) -> Result<Status> {
    Ok(file::load(root)?
        .bounded(now)
        .status(employee, now, Mode::Vibrate))
}

/// The single-owner office's own phone status, keyed as the console keys it.
pub const OWNER_KEY: &str = "@owner:@single";

/// The owner's phone status: ringing unless the owner chose otherwise.
pub fn owner_status(root: &Path, now: f64) -> Result<Status> {
    Ok(file::load(root)?
        .bounded(now)
        .status(OWNER_KEY, now, Mode::Ring))
}

/// The owner's own choice lasts the longest lease, as in the console.
pub fn set_owner_lease(
    root: &Path,
    mode: Mode,
    now: f64,
    current: impl FnOnce() -> bool,
) -> Result<Status> {
    if !now.is_finite() {
        return Err(invalid());
    }
    let choice = Choice::Timed {
        mode,
        duration_ms: f64::from(MAX_LEASE_MS),
    };
    let data = file::change(root, OWNER_KEY, now, choice, current)?;
    Ok(data.status(OWNER_KEY, now, Mode::Ring))
}

/// The owner's choice for an employee lasts until it is changed.
pub fn set_employee_preference(
    root: &Path,
    employee: &str,
    mode: Mode,
    now: f64,
    current: impl FnOnce() -> bool,
) -> Result<Status> {
    if employee.is_empty() || !now.is_finite() {
        return Err(invalid());
    }
    let data = file::change(root, employee, now, Choice::Lasting(mode), current)?;
    Ok(data.status(employee, now, Mode::Vibrate))
}

pub fn valid_duration(duration_ms: f64) -> bool {
    duration_ms.is_finite() && duration_ms > 0. && duration_ms <= f64::from(MAX_LEASE_MS)
}

/// Commit an authorized worker's choice, checking its binding before publication.
pub fn set_employee_lease(
    root: &Path,
    employee: &str,
    mode: Mode,
    duration_ms: f64,
    now: f64,
    current: impl FnOnce() -> bool,
) -> Result<Status> {
    if !valid_duration(duration_ms) || employee.is_empty() || !now.is_finite() {
        return Err(invalid());
    }
    let data = file::change(
        root,
        employee,
        now,
        Choice::Timed { mode, duration_ms },
        current,
    )?;
    Ok(data.status(employee, now, Mode::Vibrate))
}

fn invalid() -> StoreError {
    StoreError::Refused(StoreFault::Changed)
}
