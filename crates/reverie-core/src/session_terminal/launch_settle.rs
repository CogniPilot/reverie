//! One launch readiness observation, canceled when its pane lifecycle changes.

use super::{SessionTerminal, context::valid_time};
use std::sync::Arc;

const PROVIDER_SETTLE_MS: u32 = 3000;
const SHELL_SETTLE_MS: u32 = 500;
const SHELL_CLEAR_MS: u32 = 100;

enum Readiness {
    Provider { armed_at: f64, refresh: bool },
    Shell { clear: bool },
}

pub(super) struct ArmedLaunch {
    identity: Arc<()>,
    clear_pending: bool,
}

pub struct LaunchSettle {
    identity: Arc<()>,
    monotonic: f64,
    readiness: Readiness,
}

impl LaunchSettle {
    pub fn delay_ms(&self) -> u32 {
        match self.readiness {
            Readiness::Provider { .. } => PROVIDER_SETTLE_MS,
            Readiness::Shell { .. } => SHELL_SETTLE_MS,
        }
    }

    pub fn clear_delay_ms(&self) -> Option<u32> {
        matches!(self.readiness, Readiness::Shell { clear: true }).then_some(SHELL_CLEAR_MS)
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct LaunchSettleOutcome {
    pub announce_idle: bool,
    pub refresh: bool,
}

impl SessionTerminal {
    pub fn arm_launch_settle(
        &mut self,
        restored: bool,
        external: bool,
        detects_work: bool,
        now: f64,
        monotonic: f64,
    ) -> Option<LaunchSettle> {
        let applies = if restored { !detects_work } else { external };
        if !applies || !valid_time(now) {
            self.cancel_launch_settle();
            return None;
        }
        self.arm_ready(
            Readiness::Provider {
                armed_at: now,
                refresh: !restored,
            },
            monotonic,
        )
    }

    pub fn arm_shell_settle(&mut self, monotonic: f64, clear: bool) -> Option<LaunchSettle> {
        self.arm_ready(Readiness::Shell { clear }, monotonic)
    }

    fn arm_ready(&mut self, readiness: Readiness, monotonic: f64) -> Option<LaunchSettle> {
        self.cancel_launch_settle();
        if self.stopped() || self.closing() || !valid_time(monotonic) {
            return None;
        }
        let identity = Arc::new(());
        self.launch_settle = Some(ArmedLaunch {
            identity: Arc::clone(&identity),
            clear_pending: matches!(readiness, Readiness::Shell { clear: true }),
        });
        Some(LaunchSettle {
            identity,
            monotonic,
            readiness,
        })
    }

    pub fn cancel_launch_settle(&mut self) {
        self.launch_settle = None;
    }

    pub fn take_shell_clear(
        &mut self,
        attempt: &LaunchSettle,
        original: bool,
        monotonic: f64,
    ) -> Option<&'static str> {
        let delay = attempt.clear_delay_ms()?;
        if !valid_time(monotonic) || monotonic - attempt.monotonic < f64::from(delay) {
            return None;
        }
        let allowed = original && !self.stopped() && !self.closing() && !self.input_effect_held();
        let current = self.launch_settle.as_mut()?;
        if !Arc::ptr_eq(&current.identity, &attempt.identity) {
            return None;
        }
        (std::mem::take(&mut current.clear_pending) && allowed).then_some("clear\n")
    }

    pub fn finish_launch_settle(
        &mut self,
        attempt: &LaunchSettle,
        busy: bool,
        working: bool,
        detects_work: bool,
        monotonic: f64,
    ) -> Option<LaunchSettleOutcome> {
        let current = self.launch_settle.as_ref()?;
        if !Arc::ptr_eq(&current.identity, &attempt.identity)
            || !valid_time(monotonic)
            || monotonic - attempt.monotonic < f64::from(attempt.delay_ms())
        {
            return None;
        }
        self.cancel_launch_settle();
        Some(match attempt.readiness {
            Readiness::Provider { armed_at, refresh } => {
                // A submission can precede the detector's first working observation.
                let in_turn = working || self.last_submit_at() >= armed_at;
                LaunchSettleOutcome {
                    announce_idle: busy && !(in_turn && detects_work),
                    refresh,
                }
            }
            Readiness::Shell { .. } => LaunchSettleOutcome {
                announce_idle: true,
                refresh: false,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_terminal::PanePlacement;

    #[test]
    fn fresh_pane_waits_for_the_deadline_and_keeps_a_new_turn_busy() {
        let mut terminal = SessionTerminal::new(PanePlacement::Local, false, false, false);
        let attempt = terminal
            .arm_launch_settle(false, true, true, 4000., 0.)
            .unwrap();
        assert_eq!(
            terminal.finish_launch_settle(&attempt, true, false, true, 2999.),
            None
        );
        terminal.record_submission(6000., 2000.);
        assert_eq!(
            terminal.finish_launch_settle(&attempt, true, false, true, 3000.),
            Some(LaunchSettleOutcome {
                announce_idle: false,
                refresh: true
            }),
        );
        assert_eq!(
            terminal.finish_launch_settle(&attempt, true, false, true, 3000.),
            None
        );
    }

    #[test]
    fn restored_pane_settles_only_without_a_work_detector() {
        let mut terminal = SessionTerminal::new(PanePlacement::Local, false, false, false);
        assert!(
            terminal
                .arm_launch_settle(true, true, true, 4000., 0.)
                .is_none()
        );
        let attempt = terminal
            .arm_launch_settle(true, false, false, 4000., 0.)
            .unwrap();
        assert_eq!(
            terminal.finish_launch_settle(&attempt, true, true, false, 3000.),
            Some(LaunchSettleOutcome {
                announce_idle: true,
                refresh: false
            }),
        );
    }

    #[test]
    fn only_the_original_current_pane_can_settle() {
        let mut terminal = SessionTerminal::new(PanePlacement::Local, false, false, false);
        let mut other = SessionTerminal::new(PanePlacement::Local, false, false, false);
        let attempt = terminal
            .arm_launch_settle(false, true, true, 4000., 0.)
            .unwrap();
        let replacement = terminal
            .arm_launch_settle(false, true, true, 4000., 0.)
            .unwrap();
        assert!(
            other
                .finish_launch_settle(&replacement, true, false, true, 3000.)
                .is_none()
        );
        assert!(
            terminal
                .finish_launch_settle(&attempt, true, false, true, 3000.)
                .is_none()
        );
        assert!(terminal.begin_lifecycle().is_some());
        assert!(
            terminal
                .finish_launch_settle(&replacement, true, false, true, 3000.)
                .is_none()
        );
        let stopped = terminal
            .arm_launch_settle(false, true, true, 4000., 0.)
            .unwrap();
        terminal.mark_stopped();
        assert!(
            terminal
                .finish_launch_settle(&stopped, true, false, true, 3000.)
                .is_none()
        );
    }

    #[test]
    fn the_shell_settles_once_and_an_exit_retires_the_original_deadline() {
        let mut terminal = SessionTerminal::new(PanePlacement::Local, false, false, false);
        let exited = terminal.arm_shell_settle(10., false).unwrap();
        assert_eq!(exited.delay_ms(), 500);
        assert!(
            terminal
                .finish_launch_settle(&exited, false, false, false, 509.)
                .is_none()
        );
        terminal.record_interactive_exit(false, false, 0, 510.);
        assert!(
            terminal
                .finish_launch_settle(&exited, false, false, false, 510.)
                .is_none()
        );
        let current = terminal.arm_shell_settle(1000., false).unwrap();
        assert_eq!(
            terminal.finish_launch_settle(&current, false, false, false, 1500.),
            Some(LaunchSettleOutcome {
                announce_idle: true,
                refresh: false
            })
        );
        assert!(
            terminal
                .finish_launch_settle(&current, false, false, false, 1500.)
                .is_none()
        );
    }

    #[test]
    fn only_the_original_new_shell_can_take_one_ready_clear() {
        let mut terminal = SessionTerminal::new(PanePlacement::Local, false, false, false);
        let attached = terminal.arm_shell_settle(1., false).unwrap();
        assert_eq!(terminal.take_shell_clear(&attached, true, 101.), None);
        let stale = terminal.arm_shell_settle(200., true).unwrap();
        let current = terminal.arm_shell_settle(300., true).unwrap();
        assert_eq!(terminal.take_shell_clear(&stale, true, 400.), None);
        assert_eq!(terminal.take_shell_clear(&current, true, 399.), None);
        assert_eq!(
            terminal.take_shell_clear(&current, true, 400.),
            Some("clear\n")
        );
        assert_eq!(terminal.take_shell_clear(&current, true, 401.), None);
        let replaced = terminal.arm_shell_settle(500., true).unwrap();
        assert_eq!(terminal.take_shell_clear(&replaced, false, 600.), None);
        assert_eq!(terminal.take_shell_clear(&replaced, true, 601.), None);
        let stopping = terminal.arm_shell_settle(700., true).unwrap();
        terminal.mark_stopped();
        assert_eq!(terminal.take_shell_clear(&stopping, true, 800.), None);
    }
}
