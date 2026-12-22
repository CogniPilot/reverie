//! Publish the proposed goal before sending terminal input and confirm only owned work.
use super::{AssignmentGoals, GOALS, INVALID, Location, PendingGoal, apply, encode, read, record};
use crate::{
    board,
    error::{Result, StoreFault, need},
    private_fs::Directory,
};
use reverie_contracts::js_json::{Object, Value};
use reverie_core::assignment_goal::{
    Desired, Indicator, OFFICE_GOAL_SPACING, Observation, Plan, Shown, State, Update,
};
use std::time::Duration;

const EMPLOYEE_INTERVAL_MS: f64 = 300_000.0;
const WAIT: Duration = Duration::from_millis(250);

pub struct GoalAttempt {
    previous: Option<Value>,
    typed: TypedGoal,
}

pub struct TypedGoal {
    employee: Vec<u16>,
    value: Value,
    command: String,
    at: u64,
    started_at: u64,
    predecessor: Option<(u64, String)>,
    previous_started_at: Option<u64>,
}

impl TypedGoal {
    fn new(employee: Vec<u16>, value: Value) -> Option<Self> {
        let view = record::View::get(&value)?;
        let record = view.record();
        if record.state != State::Typed {
            return None;
        }
        let (at, command) = view.start_command()?;
        let predecessor = match record.previous {
            Some(_) => Some(view.previous_command()?),
            None => None,
        };
        let started_at = record.goal.at as u64;
        let previous_started_at = record.previous.map(|previous| previous.at as u64);
        Some(Self {
            employee,
            value,
            command,
            at,
            started_at,
            predecessor,
            previous_started_at,
        })
    }

    pub fn command(&self) -> &str {
        &self.command
    }

    pub fn at(&self) -> u64 {
        self.at
    }

    pub fn started_at(&self) -> u64 {
        self.started_at
    }

    pub fn previous_started_at(&self) -> Option<u64> {
        self.previous_started_at
    }

    pub fn predecessor(&self) -> Option<(u64, &str)> {
        self.predecessor
            .as_ref()
            .map(|(at, line)| (*at, line.as_str()))
    }

    /// A settled replacement can still be showing the Office's older goal.
    /// Its exact latest terminal receipt must be proved before clearing it.
    pub fn pending_clear(&self) -> Option<PendingGoal> {
        self.predecessor.as_ref()?;
        Some(PendingGoal {
            employee: self.employee.clone(),
            original: self.value.clone(),
        })
    }
}

impl GoalAttempt {
    pub fn typed(&self) -> &TypedGoal {
        &self.typed
    }
}

impl AssignmentGoals {
    pub fn pace_available(&self, now: u64) -> Result<bool> {
        let Location::Installed { root, .. } = &self.location else {
            return Err(INVALID);
        };
        let snapshot = GOALS.read_from(Directory::open_owner_writable(root)?)?;
        Ok(!recent_office_goal(&read(&snapshot)?, now as f64))
    }

    pub fn typed_goal(&self, employee: Vec<u16>) -> Result<Option<TypedGoal>> {
        Ok(self
            .get_value(&employee)?
            .and_then(|value| TypedGoal::new(employee, value)))
    }

    /// Derive a new or replacement goal from the committed Board and employee record.
    pub fn propose_goal(
        &self,
        employee: Vec<u16>,
        now: u64,
        indicator: Indicator,
    ) -> Result<Option<GoalAttempt>> {
        let Location::Installed { root, .. } = &self.location else {
            return Err(INVALID);
        };
        let previous = self.get_value(&employee)?;
        let view = previous.as_ref().and_then(record::View::get);
        let prior = view.as_ref().map(record::View::record);
        let now_ms = now as f64;
        if prior.is_some_and(|row| {
            row.state == State::Typed || now_ms - row.goal.at < EMPLOYEE_INTERVAL_MS
        }) {
            return Ok(None);
        }
        let board = board::read_issues(root)?;
        let Some(prompt) = board.goal_prompt(&employee) else {
            return Ok(None);
        };
        let plan = Observation {
            desired: Some(Desired {
                text: &prompt.text,
                items: &prompt.items,
                total: prompt.total,
                key: &prompt.key,
            }),
            record: prior,
            indicator,
            now: now_ms,
            new_conversation_at: 0.0,
            seen_set_at: None,
            lost_to_sign_in: false,
        }
        .plan();
        let Plan::Set {
            shown,
            after_sign_in: false,
        } = plan
        else {
            return Ok(None);
        };
        if let Some(previous) = shown
            && !indicator.covers_start(now, previous.at as u64)
        {
            return Ok(None);
        }
        let value = record::proposed(
            Shown {
                text: &prompt.text,
                items: &prompt.items,
                at: now_ms,
                key: Some(&prompt.key),
            },
            shown
                .zip(view.as_ref())
                .map(|(goal, view)| (goal, view.input_at())),
        );
        record::check(&value)?;
        Ok(TypedGoal::new(employee, value).map(|typed| GoalAttempt { previous, typed }))
    }

    pub fn record_attempt(
        &self,
        attempt: &GoalAttempt,
        current: impl FnOnce() -> bool,
    ) -> Result<bool> {
        let Location::Installed { root, .. } = &self.location else {
            return Err(INVALID);
        };
        GOALS.transact(
            Directory::open_owner_writable(root)?,
            WAIT,
            |dir, lock, issued| {
                let snapshot = GOALS.load(dir)?;
                let mut records = read(&snapshot)?;
                if records.get_units(&attempt.typed.employee) != attempt.previous.as_ref()
                    || recent_office_goal(&records, attempt.typed.at as f64)
                {
                    return Ok(false);
                }
                apply(
                    &mut records,
                    attempt.typed.employee.clone(),
                    Some(attempt.typed.value.clone()),
                )?;
                GOALS.publish_checked(dir, lock, &snapshot, &encode(records), issued, || {
                    need(
                        board_current(root, &attempt.typed)? && current(),
                        StoreFault::Changed,
                    )
                })?;
                Ok(true)
            },
        )
    }

    pub fn attempt_current(&self, attempt: &GoalAttempt) -> Result<bool> {
        self.typed_current(&attempt.typed)
    }

    pub fn typed_current(&self, typed: &TypedGoal) -> Result<bool> {
        let Location::Installed { root, .. } = &self.location else {
            return Err(INVALID);
        };
        Ok(
            self.get_value(&typed.employee)?.as_ref() == Some(&typed.value)
                && board_current(root, typed)?,
        )
    }

    /// Restore the original record only after the caller knows typing did not happen.
    pub fn forget_unissued(&self, attempt: &GoalAttempt) -> Result<bool> {
        self.replace_typed(&attempt.typed, attempt.previous.clone(), || true)
    }

    /// The caller must prove a settled input receipt on this pane and a visible goal.
    pub fn confirm_goal(&self, typed: &TypedGoal, current: impl FnOnce() -> bool) -> Result<bool> {
        let view = record::View::get(&typed.value).ok_or(INVALID)?;
        let next = record::updated(
            Update {
                goal: view.record().goal,
                state: State::Set,
            },
            view.input_at(),
        );
        self.replace_typed(typed, Some(next), current)
    }

    /// Keep the original receipt sequence when Enter occurs in a later visit.
    pub fn retime_goal(
        &self,
        typed: &TypedGoal,
        now: u64,
        current: impl FnOnce() -> bool,
    ) -> Result<Option<TypedGoal>> {
        let Location::Installed { root, .. } = &self.location else {
            return Err(INVALID);
        };
        need(now >= typed.started_at, StoreFault::Changed)?;
        let next = record::retime(&typed.value, typed.at, now)?;
        let updated = TypedGoal::new(typed.employee.clone(), next.clone()).ok_or(INVALID)?;
        let changed = self.replace_typed(typed, Some(next), || {
            board_current(root, typed).unwrap_or(false) && current()
        })?;
        Ok(changed.then_some(updated))
    }

    fn replace_typed(
        &self,
        typed: &TypedGoal,
        next: Option<Value>,
        current: impl FnOnce() -> bool,
    ) -> Result<bool> {
        let Location::Installed { root, .. } = &self.location else {
            return Err(INVALID);
        };
        GOALS.transact(
            Directory::open_owner_writable(root)?,
            WAIT,
            |dir, lock, issued| {
                let snapshot = GOALS.load(dir)?;
                let mut records = read(&snapshot)?;
                if records.get_units(&typed.employee) != Some(&typed.value) {
                    return Ok(false);
                }
                apply(&mut records, typed.employee.clone(), next)?;
                GOALS.publish_checked(dir, lock, &snapshot, &encode(records), issued, || {
                    need(current(), StoreFault::Changed)
                })?;
                Ok(true)
            },
        )
    }
}

fn recent_office_goal(records: &Object, now: f64) -> bool {
    records.entries().iter().any(|(_, value)| {
        record::View::get(value).is_some_and(|view| {
            now - view.record().goal.at < OFFICE_GOAL_SPACING.as_millis() as f64
        })
    })
}

fn board_current(root: &std::path::Path, typed: &TypedGoal) -> Result<bool> {
    let view = record::View::get(&typed.value).ok_or(INVALID)?;
    board_matches(root, &typed.employee, view.record().goal)
}

pub(super) fn board_matches(
    root: &std::path::Path,
    employee: &[u16],
    desired: Shown<'_>,
) -> Result<bool> {
    Ok(board::read_issues(root)?
        .goal_prompt(employee)
        .is_some_and(|prompt| {
            prompt.text == desired.text
                && prompt.items == desired.items
                && Some(prompt.key.as_slice()) == desired.key
        }))
}
