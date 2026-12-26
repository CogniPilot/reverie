//! When the Office may still type at a first-run screen, and when it must stop for good.
//!
//! The property kept is that the Office never types into a live conversation: the scan is
//! armed only by a launch, stays open a window from it that only a newly answered screen
//! extends (once per row, never past a cap), gives each screen its own key budget, and ends
//! at the first sight of the composer.
use super::{
    ProviderScreen, ScreenKey, ScreenReadOptions, StartupScanView, read_provider_screen,
    shows_composer,
};
use std::collections::{HashMap, HashSet};

/// How long after the pane starts a first-run screen is still plausible.
pub const FIRST_RUN_WINDOW_MS: u64 = 90_000;
/// How much longer the scan stays open when it starts answering a new screen.
pub const FIRST_RUN_EXTENSION_MS: u64 = 60_000;
/// The scan never outlives this, from the launch.
pub const FIRST_RUN_MAX_MS: u64 = 5 * 60_000;
/// Minimum gap between two keys, and between two reads.
pub const FIRST_RUN_RETRY_MS: u64 = 1_500;
/// Keys at one screen before giving up.
pub const FIRST_RUN_MAX_ATTEMPTS: u32 = 6;
/// How much of an append-only buffer a direct-PTY session reads.
pub const FIRST_RUN_SCAN_BYTES: usize = 4_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FirstRunScanLimits {
    pub window_ms: u64,
    pub extension_ms: u64,
    pub max_ms: u64,
    pub retry_ms: u64,
    pub max_attempts: u32,
}

pub const FIRST_RUN_LIMITS: FirstRunScanLimits = FirstRunScanLimits {
    window_ms: FIRST_RUN_WINDOW_MS,
    extension_ms: FIRST_RUN_EXTENSION_MS,
    max_ms: FIRST_RUN_MAX_MS,
    retry_ms: FIRST_RUN_RETRY_MS,
    max_attempts: FIRST_RUN_MAX_ATTEMPTS,
};

/// Why a scan stopped. Only a new launch arms it again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FirstRunScanEnd {
    Composer,
    Window,
    Attempts,
}

impl FirstRunScanEnd {
    pub fn code(self) -> &'static str {
        match self {
            Self::Composer => "composer",
            Self::Window => "window",
            Self::Attempts => "attempts",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FirstRunScanStep {
    /// Nothing to type; `screen` is set while a reported screen shows.
    Nothing(Option<&'static ProviderScreen>),
    /// Send exactly this key, then read again. Already charged to the screen's budget.
    Press {
        key: ScreenKey,
        screen: &'static ProviderScreen,
        attempt: u32,
    },
    /// The scan is over; `screen` is the one it gave up on.
    Ended {
        reason: FirstRunScanEnd,
        screen: Option<&'static ProviderScreen>,
    },
}

#[derive(Clone, Debug)]
pub struct FirstRunScan {
    limits: FirstRunScanLimits,
    armed_at: u64,
    deadline: u64,
    last_read_at: Option<u64>,
    open: bool,
    ended: Option<FirstRunScanEnd>,
    attempts: HashMap<&'static str, u32>,
    extended: HashSet<&'static str>,
    launched: bool,
    attached_only: bool,
    shaped: HashSet<String>,
}

impl Default for FirstRunScan {
    fn default() -> Self {
        Self::new(FIRST_RUN_LIMITS)
    }
}

impl FirstRunScan {
    pub fn new(limits: FirstRunScanLimits) -> Self {
        Self {
            limits,
            armed_at: 0,
            deadline: 0,
            last_read_at: None,
            open: false,
            ended: None,
            attempts: HashMap::new(),
            extended: HashSet::new(),
            launched: false,
            attached_only: false,
            shaped: HashSet::new(),
        }
    }

    /// Re-read outside the throttle even if the preceding read was rounded to a millisecond.
    pub fn retry_delay_ms(&self) -> u64 {
        self.limits.retry_ms.saturating_add(100)
    }

    /// A pane was launched or respawned: a full window and fresh budgets.
    pub fn arm(&mut self, now: u64) {
        *self = Self {
            armed_at: now,
            deadline: now + self.limits.window_ms,
            open: true,
            launched: true,
            ..Self::new(self.limits)
        };
    }

    /// The pane turned out to be one that was already running.
    pub fn attached(&mut self) {
        self.launched = false;
        self.attached_only = true;
    }

    /// Carry the previous Office process's launch evidence onto a pane this one only
    /// attached to. Refused for a pane launched here, and for one seen at its composer.
    pub fn carried(&mut self) -> bool {
        if !self.attached_only || self.ended == Some(FirstRunScanEnd::Composer) {
            return false;
        }
        self.launched = true;
        true
    }

    /// A read outside the scan saw the composer: the launch reached it, for good.
    pub fn composer_seen(&mut self) {
        self.finish(FirstRunScanEnd::Composer);
    }

    /// True the first time one screen's shape is offered for the log in this launch.
    pub fn claim_shape(&mut self, screen_id: &str) -> bool {
        self.shaped.insert(screen_id.to_owned())
    }

    /// Stop without a verdict.
    pub fn disarm(&mut self) {
        self.open = false;
    }

    fn finish(&mut self, reason: FirstRunScanEnd) {
        self.open = false;
        self.ended = Some(reason);
    }

    /// Whether a read is due now; a true answer claims it. Closes a passed window.
    pub fn due(&mut self, now: u64) -> bool {
        if !self.open {
            return false;
        }
        if now > self.deadline {
            self.finish(FirstRunScanEnd::Window);
            return false;
        }
        if self
            .last_read_at
            .is_some_and(|last| now.saturating_sub(last) < self.limits.retry_ms)
        {
            return false;
        }
        self.last_read_at = Some(now);
        true
    }

    /// Decide about one frame, after [`Self::due`] said yes.
    pub fn read(
        &mut self,
        now: u64,
        text: &str,
        options: &ScreenReadOptions<'_>,
    ) -> FirstRunScanStep {
        if !self.open {
            return FirstRunScanStep::Nothing(None);
        }
        // The capture can be in flight when the launch window closes.
        if now > self.deadline {
            self.finish(FirstRunScanEnd::Window);
            return FirstRunScanStep::Ended {
                reason: FirstRunScanEnd::Window,
                screen: None,
            };
        }
        let Some(reading) = read_provider_screen(text, options) else {
            if !shows_composer(text, options.composer_mark) {
                return FirstRunScanStep::Nothing(None);
            }
            self.finish(FirstRunScanEnd::Composer);
            return FirstRunScanStep::Ended {
                reason: FirstRunScanEnd::Composer,
                screen: None,
            };
        };
        let screen = reading.screen;
        let Some(key) = reading.key else {
            return FirstRunScanStep::Nothing(Some(screen));
        };
        let attempt = self.attempts.get(screen.id).copied().unwrap_or(0) + 1;
        if attempt > self.limits.max_attempts {
            self.finish(FirstRunScanEnd::Attempts);
            return FirstRunScanStep::Ended {
                reason: FirstRunScanEnd::Attempts,
                screen: Some(screen),
            };
        }
        self.attempts.insert(screen.id, attempt);
        if self.extended.insert(screen.id) {
            let extended = self.deadline.max(now + self.limits.extension_ms);
            self.deadline = (self.armed_at + self.limits.max_ms).min(extended);
        }
        FirstRunScanStep::Press {
            key,
            screen,
            attempt,
        }
    }

    /// The key never reached the pane: it was not an attempt.
    pub fn refund(&mut self, screen_id: &str) {
        if let Some(attempts) = self
            .attempts
            .get_mut(screen_id)
            .filter(|attempts| **attempts > 0)
        {
            *attempts -= 1;
        }
    }
}

impl StartupScanView for FirstRunScan {
    fn active(&self) -> bool {
        self.open
    }

    fn end_reason(&self) -> Option<FirstRunScanEnd> {
        self.ended
    }

    fn short_of_composer(&self) -> bool {
        self.launched && self.ended != Some(FirstRunScanEnd::Composer)
    }

    fn answering(&self, screen_id: &str, now: u64) -> bool {
        self.open
            && now <= self.deadline
            && self.attempts.get(screen_id).copied().unwrap_or(0) < self.limits.max_attempts
    }
}
