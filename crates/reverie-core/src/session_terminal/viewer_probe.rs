//! Bound the observation of one repaired worker viewer to its lifecycle operation.

use super::{PaneOperation, PanePlacement, SessionTerminal, context::valid_time};
use crate::{
    chat_message::{trim, whitespace},
    terminal_pane::checked_pid,
};

const VIEWER_OBSERVATION_MS: f64 = 10_000.;
pub const VIEWER_POLL_MS: u32 = 250;

pub enum ViewerProbeMode {
    Inspect { started_at: f64 },
    Repair { composer: Vec<u16> },
}

pub struct ViewerProbe {
    operation: PaneOperation,
    epoch: u32,
    pid: f64,
    deadline: f64,
    mode: ViewerProbeMode,
    stage: Stage,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ViewerProbeOutcome {
    Inspection,
    Ready,
    Working,
}

enum Stage {
    Observe { not_before: f64 },
    Confirm(ViewerProbeOutcome),
    Finished,
}

#[derive(Debug, Eq, PartialEq)]
pub enum ViewerProbeStep {
    Refused,
    Retry,
    Revalidate,
}

impl SessionTerminal {
    pub(super) fn begin_viewer_probe(
        &self,
        operation: &PaneOperation,
        pid: f64,
        mode: ViewerProbeMode,
        now: f64,
    ) -> Option<ViewerProbe> {
        let since = match &mode {
            ViewerProbeMode::Inspect { started_at } => *started_at,
            ViewerProbeMode::Repair { .. } => now,
        };
        if self.placement != PanePlacement::Worker
            || !self.input_held()
            || !self.lifecycle_current(operation)
            || !valid_time(since)
            || !valid_time(now)
            || now < since
            || now - since >= VIEWER_OBSERVATION_MS
            || checked_pid(pid).is_none()
        {
            return None;
        }
        Some(ViewerProbe {
            operation: operation.clone(),
            epoch: self.epoch?,
            pid,
            deadline: since + VIEWER_OBSERVATION_MS,
            mode,
            stage: Stage::Observe { not_before: now },
        })
    }

    pub fn viewer_probe_can_read(
        &self,
        probe: &ViewerProbe,
        observed_pid: Option<f64>,
        now: f64,
    ) -> bool {
        matches!(probe.stage, Stage::Observe { not_before } if now >= not_before)
            && self.viewer_probe_current(probe, now)
            && observed_pid.is_none_or(|pid| pid == probe.pid)
    }

    fn viewer_probe_current(&self, probe: &ViewerProbe, now: f64) -> bool {
        self.epoch == Some(probe.epoch)
            && self.lifecycle_current(&probe.operation)
            && self.input_held()
            && valid_time(now)
            && now < probe.deadline
    }

    pub fn observe_viewer_probe(
        &self,
        probe: &mut ViewerProbe,
        observed_pid: f64,
        screen: &[u16],
        working: bool,
        now: f64,
    ) -> ViewerProbeStep {
        if !self.viewer_probe_can_read(probe, Some(observed_pid), now) {
            return ViewerProbeStep::Refused;
        }
        let result = match &probe.mode {
            ViewerProbeMode::Inspect { .. } if viewer_refused(screen) => {
                probe.stage = Stage::Finished;
                return ViewerProbeStep::Refused;
            }
            ViewerProbeMode::Inspect { .. } => Some(ViewerProbeOutcome::Inspection),
            ViewerProbeMode::Repair { .. } if working => Some(ViewerProbeOutcome::Working),
            ViewerProbeMode::Repair { composer } if composer_ready(screen, composer) => {
                Some(ViewerProbeOutcome::Ready)
            }
            ViewerProbeMode::Repair { .. } => None,
        };
        if let Some(outcome) = result {
            probe.stage = Stage::Confirm(outcome);
            return ViewerProbeStep::Revalidate;
        }
        let next = now + f64::from(VIEWER_POLL_MS);
        probe.stage = Stage::Observe { not_before: next };
        ViewerProbeStep::Retry
    }

    pub fn finish_viewer_probe(
        &mut self,
        probe: &mut ViewerProbe,
        observed_pid: Option<f64>,
        now: f64,
    ) -> Option<ViewerProbeOutcome> {
        if !self.viewer_probe_current(probe, now) {
            return None;
        }
        let Stage::Confirm(result) = std::mem::replace(&mut probe.stage, Stage::Finished) else {
            return None;
        };
        if observed_pid != Some(probe.pid) {
            return None;
        }
        if result == ViewerProbeOutcome::Inspection {
            self.request_inspection();
        }
        Some(result)
    }
}

fn composer_ready(screen: &[u16], composer: &[u16]) -> bool {
    if composer.is_empty() {
        !trim(screen).is_empty()
    } else {
        screen
            .windows(composer.len())
            .any(|window| window == composer)
    }
}

fn viewer_refused(screen: &[u16]) -> bool {
    let line_starts = screen
        .iter()
        .enumerate()
        .filter(|(_, unit)| matches!(**unit, 0x0A | 0x0D | 0x2028 | 0x2029))
        .map(|(index, _)| index + 1);
    std::iter::once(0).chain(line_starts).any(|start| {
        [
            b"Reverie worker:".as_slice(),
            b"Reverie worker unavailable:",
        ]
        .iter()
        .filter_map(|prefix| after_ascii_prefix(&screen[start..], prefix))
        .any(|suffix| suffix.iter().any(|&unit| !whitespace(unit)))
    })
}

fn after_ascii_prefix<'a>(text: &'a [u16], prefix: &[u8]) -> Option<&'a [u16]> {
    let (seen, rest) = text.split_at_checked(prefix.len())?;
    seen.iter()
        .zip(prefix)
        .all(|(&unit, &byte)| unit == u16::from(byte))
        .then_some(rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker() -> (SessionTerminal, PaneOperation) {
        let mut terminal = SessionTerminal::new(PanePlacement::Worker, false, false, true);
        let operation = terminal.begin_lifecycle().unwrap();
        (terminal, operation)
    }

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn ordinary_repair_paces_empty_observations_and_confirms_only_the_original_pid() {
        let (mut terminal, operation) = worker();
        let mode = ViewerProbeMode::Repair {
            composer: units("›"),
        };
        let mut probe = terminal
            .begin_viewer_probe(&operation, 42., mode, 100.)
            .unwrap();
        assert_eq!(
            terminal.observe_viewer_probe(&mut probe, 42., &units("Starting"), false, 100.),
            ViewerProbeStep::Retry
        );
        assert!(!terminal.viewer_probe_can_read(&probe, Some(42.), 349.));
        assert!(!terminal.viewer_probe_can_read(&probe, Some(43.), 350.));
        assert_eq!(
            terminal.observe_viewer_probe(&mut probe, 42., &[], true, 350.),
            ViewerProbeStep::Revalidate
        );
        assert_eq!(
            terminal.finish_viewer_probe(&mut probe, Some(43.), 351.),
            None
        );
        assert_eq!(
            terminal.finish_viewer_probe(&mut probe, Some(42.), 352.),
            None
        );
        assert!(terminal.input_held());
    }

    #[test]
    fn observation_and_confirmation_both_obey_the_original_deadline() {
        let (mut terminal, operation) = worker();
        let diagnostic = ViewerProbeMode::Inspect { started_at: 100. };
        assert!(
            terminal
                .begin_viewer_probe(&operation, 42., diagnostic, 10_100.)
                .is_none()
        );
        let diagnostic = ViewerProbeMode::Inspect { started_at: 100. };
        let mut probe = terminal
            .begin_viewer_probe(&operation, 42., diagnostic, 10_098.)
            .unwrap();
        assert_eq!(
            terminal.observe_viewer_probe(&mut probe, 42., &[], false, 10_099.),
            ViewerProbeStep::Revalidate
        );
        assert_eq!(
            terminal.finish_viewer_probe(&mut probe, Some(42.), 10_100.),
            None
        );
        assert!(!terminal.inspection_requested());

        let ordinary = ViewerProbeMode::Repair {
            composer: units("›"),
        };
        let mut late = terminal
            .begin_viewer_probe(&operation, 42., ordinary, 100.)
            .unwrap();
        assert_eq!(
            terminal.observe_viewer_probe(&mut late, 42., &units("›"), false, 10_100.),
            ViewerProbeStep::Refused
        );
    }

    #[test]
    fn diagnostic_keeps_the_input_hold_even_with_a_composer_or_working_text() {
        let (mut terminal, operation) = worker();
        let mode = ViewerProbeMode::Inspect { started_at: 50. };
        let mut probe = terminal
            .begin_viewer_probe(&operation, 42., mode, 100.)
            .unwrap();
        assert_eq!(
            terminal.observe_viewer_probe(&mut probe, 42., &units("›"), true, 101.),
            ViewerProbeStep::Revalidate
        );
        assert_eq!(
            terminal.finish_viewer_probe(&mut probe, Some(42.), 102.),
            Some(ViewerProbeOutcome::Inspection)
        );
        assert_eq!(
            terminal.finish_viewer_probe(&mut probe, Some(42.), 103.),
            None
        );
        assert!(terminal.inspection_requested() && terminal.input_held());
        assert!(viewer_refused(&units(
            "output\u{2028}Reverie worker unavailable:\u{a0}\nLOCK"
        )));
        assert!(!viewer_refused(&units("output Reverie worker: unrelated")));
        assert!(!viewer_refused(&units("Reverie worker:\n\t")));
    }

    #[test]
    fn a_probe_cannot_confirm_after_replacement_or_through_a_foreign_lifecycle() {
        let (mut terminal, operation) = worker();
        let (mut foreign, foreign_operation) = worker();
        let mode = || ViewerProbeMode::Repair {
            composer: units("›"),
        };
        assert!(
            terminal
                .begin_viewer_probe(&foreign_operation, 42., mode(), 100.)
                .is_none()
        );
        let mut probe = terminal
            .begin_viewer_probe(&operation, 42., mode(), 100.)
            .unwrap();
        assert_eq!(
            terminal.observe_viewer_probe(&mut probe, 42., &units("›"), false, 101.),
            ViewerProbeStep::Revalidate
        );
        assert_eq!(
            foreign.finish_viewer_probe(&mut probe, Some(42.), 102.),
            None
        );
        assert!(terminal.begin_lifecycle().is_some());
        assert_eq!(
            terminal.finish_viewer_probe(&mut probe, Some(42.), 103.),
            None
        );
        assert!(
            terminal
                .begin_viewer_probe(&operation, 42., mode(), 104.)
                .is_none()
        );
        assert!(terminal.input_held());
    }
}
