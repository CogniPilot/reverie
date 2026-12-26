//! Terminal observations and the clean-exit policy shared by Office adapters.
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Liveness {
    Live(i32),
    Dead,
    Missing,
    Ambiguous,
    Unreadable,
}

/// Convert an integer process observation without JavaScript number coercion.
pub fn checked_pid(pid: f64) -> Option<i32> {
    ((1. ..=f64::from(i32::MAX)).contains(&pid) && pid.fract() == 0.).then_some(pid as i32)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneExit {
    pub status: Option<f64>,
    pub signal: Option<f64>,
    pub at: f64,
}

impl PaneExit {
    pub fn is_clean(self) -> bool {
        is_clean_exit(self.status, self.signal.is_some())
    }
}

pub fn is_clean_exit(status: Option<f64>, signaled: bool) -> bool {
    status == Some(0.0) && !signaled
}

/// A local pane attests to an agent exit only when its provenance is known.
pub fn can_observe_exit(has_mux_pane: bool, discovered: bool, remote: bool, docker: bool) -> bool {
    has_mux_pane && !discovered && !remote && !docker
}

#[derive(Clone, Debug)]
pub struct PaneRow {
    pub session_name: String,
    pub pid: Option<i32>,
    pub dead: Option<bool>,
    pub exit_status: Option<f64>,
    pub exit_signal: Option<f64>,
}

#[derive(Clone, Copy, Debug)]
pub struct ObservedExit {
    pub exit: PaneExit,
    pub reads: u32,
    pid: i32,
}

/// A read invalidated by a pane replacement still occupies its slot until it
/// finishes. A completion from a destroyed watcher cannot consume a new slot.
struct Read {
    id: u32,
    current: bool,
}

#[derive(Default)]
pub struct PaneExits {
    observed: HashMap<String, ObservedExit>,
    sequence: u32,
    read: Option<Read>,
}

impl PaneExits {
    pub fn get(&self, name: &str) -> Option<ObservedExit> {
        self.observed.get(name).copied()
    }

    pub fn begin_read(&mut self) -> Option<u32> {
        if self.read.is_some() {
            return None;
        }
        self.sequence = self.sequence.checked_add(1)?;
        self.read = Some(Read {
            id: self.sequence,
            current: true,
        });
        Some(self.sequence)
    }

    pub fn finish_read(&mut self, id: u32, rows: &[PaneRow], at: f64) -> bool {
        if self.read.as_ref().is_none_or(|read| read.id != id) {
            return false;
        }
        if self.read.take().is_some_and(|read| read.current) {
            self.observe(rows, at);
            return true;
        }
        false
    }

    /// Give back the slot of read `id` when it ends without finishing, as a cancelled read
    /// does. A read that finished, or another read, is left alone.
    pub fn abandon_read(&mut self, id: u32) {
        if self.read.as_ref().is_some_and(|read| read.id == id) {
            self.read = None;
        }
    }

    pub fn clear(&mut self, name: &str) {
        self.observed.remove(name);
        self.invalidate_read();
    }

    pub fn invalidate_read(&mut self) {
        if let Some(read) = &mut self.read {
            read.current = false;
        }
    }

    pub fn reset(&mut self) {
        self.observed.clear();
        self.read = None;
    }

    /// An empty or failed read has no authority to change existing observations.
    pub fn observe(&mut self, rows: &[PaneRow], at: f64) {
        if !rows.iter().any(|row| row.pid.is_some()) {
            return;
        }
        self.invalidate_read();
        let mut counts = HashMap::<&str, usize>::new();
        for row in rows {
            *counts.entry(&row.session_name).or_default() += 1;
        }
        let previous = std::mem::take(&mut self.observed);
        for row in rows {
            if row.dead == Some(true)
                && counts[row.session_name.as_str()] == 1
                && let Some(pid) = row.pid
            {
                let exit = observe_exit(pid, row, previous.get(&row.session_name), at);
                self.observed.insert(row.session_name.clone(), exit);
            }
        }
    }
}

fn observe_exit(pid: i32, row: &PaneRow, previous: Option<&ObservedExit>, at: f64) -> ObservedExit {
    if let Some(previous) = previous.filter(|seen| {
        seen.pid == pid
            && seen.exit.status == row.exit_status
            && seen.exit.signal == row.exit_signal
    }) {
        return ObservedExit {
            reads: previous.reads.saturating_add(1),
            ..*previous
        };
    }
    ObservedExit {
        exit: PaneExit {
            status: row.exit_status,
            signal: row.exit_signal,
            at,
        },
        reads: 1,
        pid,
    }
}

const CLEAN_EXIT_CONFIRMING_READS: u32 = 2;
const CLEAN_EXIT_MIN_PANE_LIFETIME_MS: f64 = 10_000.0;

pub struct CleanExitCandidate {
    pub pane_exit: Option<PaneExit>,
    pub confirming_reads: u32,
    pub pane_lifecycle_in_flight: bool,
    pub closing: bool,
    pub pane_started_at: f64,
}

impl CleanExitCandidate {
    pub fn should_close(&self) -> bool {
        !self.closing
            && !self.pane_lifecycle_in_flight
            && self.confirming_reads >= CLEAN_EXIT_CONFIRMING_READS
            && self.pane_exit.is_some_and(|exit| {
                exit.is_clean()
                    && (self.pane_started_at <= 0.0
                        || exit.at - self.pane_started_at >= CLEAN_EXIT_MIN_PANE_LIFETIME_MS)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dead_pane() -> PaneRow {
        PaneRow {
            session_name: "reverie-fixture".into(),
            pid: Some(42),
            dead: Some(true),
            exit_status: Some(0.0),
            exit_signal: None,
        }
    }

    #[test]
    fn stale_completion_cannot_resurrect_a_replaced_pane() {
        let mut panes = PaneExits::default();
        let row = dead_pane();
        let id = panes.begin_read().unwrap();
        panes.clear(&row.session_name);
        assert!(panes.begin_read().is_none());
        assert!(!panes.finish_read(id, std::slice::from_ref(&row), 100.0));
        assert!(panes.get(&row.session_name).is_none());
        assert!(panes.begin_read().is_some());
    }

    #[test]
    fn an_abandoned_read_frees_only_its_own_slot() {
        let mut panes = PaneExits::default();
        let row = dead_pane();
        let first = panes.begin_read().unwrap();
        panes.abandon_read(first);
        let second = panes.begin_read().expect("the slot came back");
        // The first read's late abandonment does not free the second's slot.
        panes.abandon_read(first);
        assert!(panes.begin_read().is_none());
        assert!(panes.finish_read(second, std::slice::from_ref(&row), 100.0));
        // Abandoning a finished read changes nothing.
        panes.abandon_read(second);
        assert_eq!(panes.get(&row.session_name).unwrap().reads, 1);
        assert!(panes.begin_read().is_some());
    }

    #[test]
    fn completion_after_reset_cannot_release_a_new_read() {
        let mut panes = PaneExits::default();
        let row = dead_pane();
        let old = panes.begin_read().unwrap();
        panes.reset();
        let current = panes.begin_read().unwrap();
        assert!(!panes.finish_read(old, std::slice::from_ref(&row), 100.0));
        assert!(panes.get(&row.session_name).is_none());
        assert!(panes.begin_read().is_none());
        assert!(panes.finish_read(current, std::slice::from_ref(&row), 200.0));
        assert_eq!(panes.get(&row.session_name).unwrap().reads, 1);
    }

    #[test]
    fn reconciliation_supersedes_a_pending_older_poll() {
        let mut panes = PaneExits::default();
        let old_pane = dead_pane();
        let current = PaneRow {
            pid: Some(43),
            dead: Some(false),
            ..old_pane.clone()
        };
        let ticket = panes.begin_read().unwrap();
        panes.observe(std::slice::from_ref(&current), 200.0);
        panes.finish_read(ticket, &[old_pane], 100.0);
        assert!(panes.get(&current.session_name).is_none());
    }

    #[test]
    fn empty_snapshot_does_not_confirm_or_retract_an_exit() {
        let mut panes = PaneExits::default();
        let single = [dead_pane()];
        panes.observe(&single, 100.0);
        panes.observe(&[], 200.0);
        assert_eq!(panes.get(&single[0].session_name).unwrap().reads, 1);
        panes.observe(&single, 300.0);
        let seen = panes.get(&single[0].session_name).unwrap();
        assert_eq!(seen.reads, 2);
        assert_eq!(seen.exit.at, 100.0);
        let split = [
            single[0].clone(),
            PaneRow {
                pid: Some(43),
                ..single[0].clone()
            },
        ];
        panes.observe(&split, 400.0);
        assert!(panes.get(&single[0].session_name).is_none());
    }

    #[test]
    fn unreadable_second_pane_keeps_a_split_session_unknown() {
        let mut panes = PaneExits::default();
        let row = dead_pane();
        let unreadable = PaneRow {
            pid: None,
            ..row.clone()
        };
        panes.observe(&[row.clone(), unreadable], 100.0);
        assert!(panes.get(&row.session_name).is_none());
    }
}
