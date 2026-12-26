//! Decide when the Office may change or resume a goal observed in a pane.

pub mod billing;
pub mod prompt;
mod screen;
#[cfg(test)]
mod tests;

pub use screen::{focused_indicator, focused_indicator_for, indicator, lost_to_sign_in};

const MINUTE: f64 = 60_000.0;
const OWNERSHIP_MARGIN: f64 = 2.0 * MINUTE;
const IDLE_STALL: f64 = 10.0 * MINUTE;
const BACKGROUND_STALL: f64 = 150.0 * MINUTE;
const RESUME_BACKOFF: [f64; 4] = [30.0 * MINUTE, 60.0 * MINUTE, 120.0 * MINUTE, 360.0 * MINUTE];
const FORGET_RESUMES: f64 = 12.0 * 60.0 * MINUTE;
pub const GOAL_INPUT_WINDOW: std::time::Duration = std::time::Duration::from_secs(20);
pub const OFFICE_GOAL_SPACING: std::time::Duration = std::time::Duration::from_secs(120);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Indicator {
    Absent,
    Active { max_age_ms: Option<f64> },
}

impl Indicator {
    /// A goal can start at any point while the Office is submitting its recorded input.
    /// The caller must also prove ownership of that input on the current pane.
    pub fn covers_start(self, now: u64, started_at: u64) -> bool {
        let Self::Active {
            max_age_ms: Some(age),
        } = self
        else {
            return false;
        };
        const SCREEN_LAG_MS: f64 = 2_000.0;
        started_at > 0
            && age.is_finite()
            && age > 0.0
            && now.checked_sub(started_at).is_some_and(|elapsed| {
                elapsed as f64 <= age + GOAL_INPUT_WINDOW.as_millis() as f64 + SCREEN_LAG_MS
            })
    }
}

#[derive(Clone, Copy)]
pub struct Desired<'a> {
    pub text: &'a [u16],
    pub items: &'a [&'a [u16]],
    pub total: usize,
    pub key: &'a [u16],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown<'a> {
    pub text: &'a [u16],
    pub items: &'a [&'a [u16]],
    pub at: f64,
    pub key: Option<&'a [u16]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Typed,
    Set,
    Ended,
    Superseded,
    Cleared,
}

impl State {
    pub fn from_code(text: &str) -> Option<Self> {
        match text {
            "typed" => Some(Self::Typed),
            "set" => Some(Self::Set),
            "ended" => Some(Self::Ended),
            "superseded" => Some(Self::Superseded),
            "cleared" => Some(Self::Cleared),
            _ => None,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Typed => "typed",
            Self::Set => "set",
            Self::Ended => "ended",
            Self::Superseded => "superseded",
            Self::Cleared => "cleared",
        }
    }
}

#[derive(Clone, Copy)]
pub struct Record<'a> {
    pub goal: Shown<'a>,
    pub state: State,
    /// The goal observed before a replacement was typed.
    pub previous: Option<Shown<'a>>,
}

impl<'a> Record<'a> {
    fn live(self) -> bool {
        matches!(self.state, State::Typed | State::Set)
    }

    fn same_assignments(self, desired: Desired<'_>) -> bool {
        if let Some(key) = self.goal.key {
            return key == desired.key;
        }
        // Older records only named items. A partial list cannot establish equality.
        desired.total == desired.items.len()
            && sorted_ids(self.goal.items) == sorted_ids(desired.items)
    }

    fn update(self, state: State) -> Update<'a> {
        Update {
            goal: self.goal,
            state,
        }
    }
}

fn sorted_ids(items: &[&[u16]]) -> Vec<u16> {
    let mut ids = items.to_vec();
    ids.sort_unstable();
    ids.join(&u16::from(b','))
}

pub struct Observation<'a> {
    pub desired: Option<Desired<'a>>,
    pub record: Option<Record<'a>>,
    pub indicator: Indicator,
    pub now: f64,
    pub new_conversation_at: f64,
    /// The latest lower bound on when the visible goal was set, across observations.
    pub seen_set_at: Option<f64>,
    /// The caller confirmed sign-in was repaired and another attempt is allowed.
    pub lost_to_sign_in: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Update<'a> {
    pub goal: Shown<'a>,
    pub state: State,
}

#[derive(Debug, PartialEq)]
pub enum Plan<'a> {
    Wait {
        why: &'static str,
        update: Option<Update<'a>>,
    },
    Leave {
        why: &'static str,
        update: Option<Update<'a>>,
    },
    Set {
        shown: Option<Shown<'a>>,
        after_sign_in: bool,
    },
    Clear,
}

impl<'a> Observation<'a> {
    pub fn plan(self) -> Plan<'a> {
        match self.indicator {
            Indicator::Absent => self.plan_absent(),
            Indicator::Active { max_age_ms } => self.plan_active(max_age_ms),
        }
    }

    fn plan_absent(self) -> Plan<'a> {
        let update = self
            .record
            .filter(|record| {
                record.state == State::Set
                    || (record.state == State::Typed && self.desired.is_none())
            })
            .map(|record| record.update(State::Ended));
        let Some(desired) = self.desired else {
            return Plan::Wait {
                why: "no open assignments",
                update,
            };
        };
        let ended = self.record.is_some_and(|record| {
            matches!(record.state, State::Set | State::Ended)
                && record.same_assignments(desired)
                && self.new_conversation_at <= record.goal.at
        });
        if ended && !self.lost_to_sign_in {
            return Plan::Wait {
                why: "the same goal ended by itself; it is set again once the assignments change",
                update,
            };
        }
        Plan::Set {
            shown: None,
            after_sign_in: ended,
        }
    }

    fn plan_active(self, max_age_ms: Option<f64>) -> Plan<'a> {
        let live = self.record.filter(|record| record.live());
        let Some(record) = live.filter(|record| self.owns(*record, max_age_ms)) else {
            return Plan::Leave {
                why: "a goal the office did not set is active",
                update: live.map(|record| record.update(State::Superseded)),
            };
        };
        let Some(desired) = self.desired else {
            return Plan::Clear;
        };
        let earlier = record.previous.filter(|earlier| {
            record.state == State::Typed && !self.proves_newer(earlier.at, max_age_ms)
        });
        let shown = earlier.unwrap_or(record.goal);
        if desired.text != shown.text {
            return Plan::Set {
                shown: Some(shown),
                after_sign_in: false,
            };
        }
        if let Some(goal) = earlier {
            return Plan::Wait {
                why: "the earlier goal is still on screen and current again",
                update: Some(Update {
                    goal,
                    state: State::Set,
                }),
            };
        }
        Plan::Wait {
            why: "the goal is current",
            update: (record.state == State::Typed).then(|| record.update(State::Set)),
        }
    }

    fn proves_newer(&self, typed_at: f64, max_age_ms: Option<f64>) -> bool {
        max_age_ms.is_some_and(|age| age < self.now - typed_at - OWNERSHIP_MARGIN)
    }

    fn owns(&self, record: Record<'_>, max_age_ms: Option<f64>) -> bool {
        let typed = record.goal.at;
        self.seen_set_at
            .is_none_or(|seen| seen <= typed + OWNERSHIP_MARGIN)
            && !self.proves_newer(typed, max_age_ms)
    }
}

#[derive(Clone, Copy)]
pub struct Resume {
    pub count: u32,
    pub last_at: f64,
}

pub struct Stall {
    pub idle_since: f64,
    pub background: bool,
    pub now: f64,
    pub resumed: Option<Resume>,
}

impl Stall {
    pub fn due_at(&self) -> Option<f64> {
        if self.idle_since <= 0.0 {
            return None;
        }
        let stalled = self.idle_since
            + if self.background {
                BACKGROUND_STALL
            } else {
                IDLE_STALL
            };
        let Some(sent) = recent_resume(self.now, self.resumed).filter(|sent| sent.count > 0) else {
            return Some(stalled);
        };
        let position = (sent.count as usize).min(RESUME_BACKOFF.len()) - 1;
        Some(stalled.max(sent.last_at + RESUME_BACKOFF[position]))
    }
}

impl Resume {
    pub fn sent(now: f64, published_at: f64, previous: Option<Self>) -> Self {
        let count =
            recent_resume(now, previous).map_or(1, |previous| previous.count.saturating_add(1));
        Self {
            count,
            last_at: published_at,
        }
    }
}

fn recent_resume(now: f64, resumed: Option<Resume>) -> Option<Resume> {
    resumed.filter(|sent| now - sent.last_at < FORGET_RESUMES)
}
