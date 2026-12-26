//! Coalesce context resets and pace standing rules reminders per employee.
use crate::session_terminal::context::{ContextReset, ResetCause};
use std::collections::HashMap;

const MIN_INTERVAL_MS: f64 = 30.0 * 60_000.0;

#[derive(Clone, Copy)]
pub struct PendingReminder {
    pub cause: ResetCause,
    pub at: f64,
    pub revision: u64,
}

#[derive(Default)]
pub struct RulesReminders {
    employees: HashMap<String, Employee>,
}

#[derive(Default)]
struct Employee {
    session: String,
    seen: u64,
    revision: u64,
    pending: Option<PendingReminder>,
    conversation_at: f64,
    sent_at: Option<f64>,
}

impl RulesReminders {
    pub fn observe(&mut self, employee: &str, session: &str, reset: ContextReset) {
        let state = self.employees.entry(employee.to_owned()).or_default();
        if state.session != session {
            state.session = session.to_owned();
            state.seen = 0;
        }
        let previous = if state.seen <= reset.count {
            state.seen
        } else {
            0
        };
        state.seen = reset.count;
        if reset.count <= previous {
            return;
        }
        if let Some(cause) = reset.cause {
            state.revision = state.revision.saturating_add(1);
            state.pending = Some(PendingReminder {
                cause,
                at: reset.at,
                revision: state.revision,
            });
            state.conversation_at = state.conversation_at.max(reset.conversation_at);
        }
    }

    pub fn pending(&self, employee: &str) -> bool {
        self.employees
            .get(employee)
            .is_some_and(|row| row.pending.is_some())
    }

    pub fn conversation_at(&self, employee: &str) -> f64 {
        self.employees
            .get(employee)
            .map_or(0.0, |row| row.conversation_at)
    }

    pub fn due(&mut self, employee: &str, eligible: bool, now: f64) -> Option<PendingReminder> {
        let row = self.employees.get_mut(employee)?;
        if !eligible {
            row.pending = None;
            return None;
        }
        if !now.is_finite() || row.sent_at.is_some_and(|at| now - at < MIN_INTERVAL_MS) {
            return None;
        }
        row.pending
    }

    /// Applied also when a write may have reached the agent and cannot be repeated.
    pub fn sent(&mut self, employee: &str, revision: u64, at: f64) -> bool {
        let Some(row) = self.employees.get_mut(employee) else {
            return false;
        };
        if !at.is_finite()
            || row
                .pending
                .is_none_or(|pending| pending.revision != revision)
        {
            return false;
        }
        row.pending = None;
        row.sent_at = Some(at);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resets_coalesce_and_pacing_follows_the_employee_across_sessions() {
        let mut reminders = RulesReminders::default();
        let reset = ContextReset {
            count: 1,
            at: 1.0,
            cause: Some(ResetCause::SessionStart),
            conversation_at: 1.0,
        };
        reminders.observe("employee", "first", reset);
        let first = reminders.due("employee", true, 5.0).unwrap();
        assert!(reminders.sent("employee", first.revision, 5.0));
        reminders.observe("employee", "first", reset);
        assert!(!reminders.pending("employee"));

        reminders.observe(
            "employee",
            "second",
            ContextReset {
                at: 6.0,
                conversation_at: 6.0,
                ..reset
            },
        );
        assert!(
            reminders
                .due("employee", true, MIN_INTERVAL_MS + 4.0)
                .is_none()
        );
        let second = reminders
            .due("employee", true, MIN_INTERVAL_MS + 5.0)
            .unwrap();
        reminders.observe(
            "employee",
            "second",
            ContextReset {
                count: 2,
                cause: Some(ResetCause::Compaction),
                at: 9.0,
                conversation_at: 6.0,
            },
        );
        assert!(!reminders.sent("employee", second.revision, MIN_INTERVAL_MS + 5.0));
        assert_eq!(
            reminders
                .due("employee", true, MIN_INTERVAL_MS + 5.0)
                .unwrap()
                .at,
            9.0
        );
        assert_eq!(reminders.conversation_at("employee"), 6.0);
        assert!(
            reminders
                .due("employee", false, MIN_INTERVAL_MS + 5.0)
                .is_none()
        );
        assert!(!reminders.pending("employee"));
    }
}
