//! Original outer pane witness for a worker provider dispatch.

use crate::terminal_pane::checked_pid;

#[derive(Clone, Copy)]
pub(super) enum PaneCheck {
    NotRequired,
    Required,
    Reading(i32),
    Confirmed(i32),
    Refused,
}

impl PaneCheck {
    pub(super) fn new(required: bool) -> Self {
        if required {
            Self::Required
        } else {
            Self::NotRequired
        }
    }

    pub(super) fn allows_handoff(self) -> bool {
        matches!(self, Self::NotRequired | Self::Required)
    }

    pub(super) fn needs_observation(self) -> bool {
        matches!(self, Self::Required)
    }

    pub(super) fn confirmed(self) -> bool {
        matches!(self, Self::Confirmed(_))
    }

    pub(super) fn begin(&mut self, original: f64, returned: Option<f64>) -> bool {
        if !matches!(self, Self::Required) {
            return false;
        }
        *self = match checked_pid(original) {
            Some(pid) if returned.is_none_or(|value| value == original) => Self::Reading(pid),
            _ => Self::Refused,
        };
        matches!(self, Self::Reading(_))
    }

    pub(super) fn observe(&mut self, live_pid: Option<f64>, current: bool) -> bool {
        let Self::Reading(original) = *self else {
            return false;
        };
        *self = if current && live_pid == Some(f64::from(original)) {
            Self::Confirmed(original)
        } else {
            Self::Refused
        };
        matches!(self, Self::Confirmed(_))
    }

    pub(super) fn confirms(self, pid: Option<f64>) -> bool {
        match self {
            Self::NotRequired => true,
            Self::Confirmed(original) => pid == Some(f64::from(original)),
            _ => false,
        }
    }
}
