//! Sequence a move's existing effect ports. Every dispatch still requires
//! the installed actor's independent authority and current journal fence.
use super::Phase;
use serde::Deserialize;
use std::{str::FromStr, vec};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    New,
    Continue,
    Adopt,
    Reconcile,
}

impl Mode {
    pub(super) fn resume(phase: Phase, dispatch_issued: bool) -> Self {
        if phase == Phase::Completed {
            Self::Reconcile
        } else if dispatch_issued {
            Self::Adopt
        } else {
            Self::Continue
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Continue => "continue",
            Self::Adopt => "adopt",
            Self::Reconcile => "reconcile",
        }
    }
}

impl FromStr for Mode {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::deserialize(serde::de::value::StrDeserializer::<serde::de::value::Error>::new(value))
            .map_err(|_| "Unknown Docker plan move mode")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    InspectOriginal,
    ClaimUnissued,
    Fence,
    WaitForIdle,
    Prepare,
    StopWithGate,
    StopWithReceipt,
    Launch,
    Verify,
    PublishHandoff,
    Commit,
    ConfirmCompleted,
    RetireSource,
}

impl Action {
    pub fn code(self) -> &'static str {
        match self {
            Self::InspectOriginal => "inspect-original",
            Self::ClaimUnissued => "claim-unissued",
            Self::Fence => "fence",
            Self::WaitForIdle => "wait-for-idle",
            Self::Prepare => "prepare",
            Self::StopWithGate => "stop-with-gate",
            Self::StopWithReceipt => "stop-with-receipt",
            Self::Launch => "launch",
            Self::Verify => "verify",
            Self::PublishHandoff => "publish-handoff",
            Self::Commit => "commit",
            Self::ConfirmCompleted => "confirm-completed",
            Self::RetireSource => "retire-source",
        }
    }

    /// Phase the effect adapter must publish at this action's protected boundary.
    pub fn journal_phase(self) -> Option<Phase> {
        match self {
            Self::Prepare => Some(Phase::Creating),
            Self::StopWithGate | Self::StopWithReceipt => Some(Phase::Stopping),
            Self::Launch => Some(Phase::Starting),
            Self::Verify => Some(Phase::Checking),
            Self::Commit => Some(Phase::Completed),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
enum Step {
    Effect(Action),
    RequireUnissued,
    RequireIssued,
    Idle,
    Stop,
    Reconcile,
}

/// Observations describe the already validated journal for this iteration.
/// A successful read here cannot mint a ticket to perform native effects.
#[derive(Default)]
pub struct Cursor {
    pub force_busy: bool,
    pub source_stop: bool,
    pub paid_dispatch: bool,
    pub destination_ready: bool,
    pub company_published: bool,
    pub handoff_submitted: bool,
}

pub struct Flight {
    steps: vec::IntoIter<Step>,
}

pub enum EffectReply<T> {
    Observed(Cursor),
    Retired(Option<T>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum FlightFailure<E> {
    Journal(&'static str),
    Effect(E),
}

impl Flight {
    pub fn new(mode: Mode) -> Self {
        use Action as A;
        use Step::{Effect, Idle, Reconcile, RequireIssued, RequireUnissued, Stop};

        let mut steps = Vec::new();
        if mode == Mode::New {
            steps.push(RequireUnissued);
        } else {
            steps.extend([
                Effect(A::InspectOriginal),
                if mode == Mode::Continue {
                    Effect(A::ClaimUnissued)
                } else {
                    RequireIssued
                },
            ]);
        }
        if mode == Mode::Reconcile {
            steps.push(Reconcile);
        } else {
            steps.push(Effect(A::Fence));
            if matches!(mode, Mode::New | Mode::Continue) {
                steps.extend([Idle, Effect(A::Prepare), Stop, Effect(A::Launch)]);
            }
            steps.extend([
                Effect(A::Verify),
                Effect(A::PublishHandoff),
                Effect(A::Commit),
            ]);
        }
        steps.push(Effect(A::RetireSource));
        Self {
            steps: steps.into_iter(),
        }
    }

    pub async fn dispatch<T, E, F: Future<Output = Result<EffectReply<T>, E>>>(
        mut self,
        mut state: Cursor,
        mut effect: impl FnMut(Action) -> F,
    ) -> Result<Option<T>, FlightFailure<E>> {
        while let Some(action) = self.next(&state).map_err(FlightFailure::Journal)? {
            let reply = effect(action).await.map_err(FlightFailure::Effect)?;
            match reply {
                EffectReply::Observed(next) if action != Action::RetireSource => state = next,
                EffectReply::Retired(result) if action == Action::RetireSource => {
                    return Ok(result);
                }
                _ => {
                    return Err(FlightFailure::Journal(
                        "The installed plan move effect returned the wrong observation",
                    ));
                }
            }
        }
        Ok(None)
    }

    fn next(&mut self, state: &Cursor) -> Result<Option<Action>, &'static str> {
        for step in self.steps.by_ref() {
            match Self::action(step, state) {
                Ok(None) => (),
                result @ Ok(Some(_)) => return result,
                Err(error) => {
                    self.steps = Vec::new().into_iter();
                    return Err(error);
                }
            }
        }
        Ok(None)
    }

    fn action(step: Step, state: &Cursor) -> Result<Option<Action>, &'static str> {
        Ok(match step {
            Step::Effect(Action::ClaimUnissued | Action::Launch) if state.paid_dispatch => {
                return Err("Issued Docker provider dispatch cannot be resumed");
            }
            Step::Effect(action) => Some(action),
            Step::RequireUnissued if !state.paid_dispatch => None,
            Step::RequireUnissued => {
                return Err("Issued Docker provider dispatch cannot be resumed");
            }
            Step::RequireIssued if state.paid_dispatch => None,
            Step::RequireIssued => return Err("No issued provider exists to inspect"),
            Step::Idle if state.force_busy || state.source_stop => None,
            Step::Idle => Some(Action::WaitForIdle),
            Step::Stop if state.source_stop => Some(Action::StopWithReceipt),
            Step::Stop => Some(Action::StopWithGate),
            Step::Reconcile
                if state.destination_ready
                    && state.company_published
                    && state.handoff_submitted =>
            {
                Some(Action::ConfirmCompleted)
            }
            Step::Reconcile => return Err("Completed Docker history is inconsistent"),
        })
    }
}

/// A clean refusal closes only a move for which no material, start or effect
/// intent is recorded. An elapsed watchdog deadline always retains recovery.
fn may_close_without_effects(
    mode: Mode,
    phase: super::Phase,
    cancelled: bool,
    account_changed: bool,
    has_effects: bool,
) -> bool {
    !has_effects
        && ((cancelled && phase == super::Phase::Waiting)
            || (account_changed && matches!(mode, Mode::New | Mode::Continue)))
}

pub struct FailureObservation {
    pub phase: Phase,
    pub released: bool,
    pub completed_before: bool,
    pub owner_cancelled: bool,
    pub account_changed: bool,
    pub recorded_effects: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum FailureAction {
    Released,
    RetainCompletion,
    Settle(Phase),
}

impl FailureObservation {
    pub fn action(&self, mode: Mode) -> FailureAction {
        if self.released {
            FailureAction::Released
        } else if mode == Mode::Reconcile && self.completed_before {
            FailureAction::RetainCompletion
        } else if may_close_without_effects(
            mode,
            self.phase,
            self.owner_cancelled,
            self.account_changed,
            self.recorded_effects,
        ) {
            FailureAction::Settle(Phase::Failed)
        } else {
            FailureAction::Settle(Phase::RecoveryRequired)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Action as A;
    use std::{
        future::Future,
        pin::pin,
        task::{Context, Poll, Waker},
    };

    fn actions(mode: Mode, cursor: &Cursor) -> Vec<A> {
        let mut flight = Flight::new(mode);
        std::iter::from_fn(|| flight.next(cursor).unwrap()).collect()
    }

    fn immediate<T>(future: impl Future<Output = T>) -> T {
        match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(value) => value,
            Poll::Pending => panic!("fixture effects are ready"),
        }
    }

    #[test]
    fn driver_uses_fresh_observations_and_never_runs_an_effect_after_failure() {
        let mut seen = Vec::new();
        let result: Result<Option<()>, FlightFailure<&str>> =
            immediate(Flight::new(Mode::New).dispatch(
                Cursor {
                    force_busy: true,
                    ..Cursor::default()
                },
                |action| {
                    seen.push((action, action.journal_phase()));
                    if action == A::Launch {
                        return std::future::ready(Err("provider outcome unknown"));
                    }
                    std::future::ready(Ok(EffectReply::Observed(Cursor {
                        force_busy: true,
                        source_stop: action == A::StopWithGate,
                        ..Cursor::default()
                    })))
                },
            ));
        assert_eq!(
            result,
            Err(FlightFailure::Effect("provider outcome unknown"))
        );
        assert_eq!(
            seen,
            [
                (A::Fence, None),
                (A::Prepare, Some(Phase::Creating)),
                (A::StopWithGate, Some(Phase::Stopping)),
                (A::Launch, Some(Phase::Starting)),
            ]
        );
    }

    #[test]
    fn driver_refuses_a_fresh_launch_with_existing_dispatch_and_keeps_terminal_cleanup_read_only() {
        let initial = Cursor {
            paid_dispatch: true,
            ..Cursor::default()
        };
        let result: Result<Option<()>, FlightFailure<()>> =
            immediate(Flight::new(Mode::New).dispatch(initial, async |_| {
                panic!("an issued cursor cannot enter a fresh flight")
            }));
        assert_eq!(
            result,
            Err(FlightFailure::Journal(
                "Issued Docker provider dispatch cannot be resumed"
            ))
        );

        let mut steps = Vec::new();
        let recovered: Result<Option<&str>, FlightFailure<()>> = immediate(
            Flight::new(Mode::Reconcile).dispatch(Cursor::default(), |action| {
                steps.push(action);
                if action == A::RetireSource {
                    return std::future::ready(Ok(EffectReply::Retired(Some("retired"))));
                }
                std::future::ready(Ok(EffectReply::Observed(Cursor {
                    paid_dispatch: true,
                    destination_ready: true,
                    company_published: true,
                    handoff_submitted: true,
                    ..Cursor::default()
                })))
            }),
        );
        assert_eq!(recovered, Ok(Some("retired")));
        assert_eq!(
            steps,
            [A::InspectOriginal, A::ConfirmCompleted, A::RetireSource]
        );
    }

    #[test]
    fn fresh_flight_checks_idle_and_source_before_the_paid_launch() {
        assert_eq!(
            actions(Mode::New, &Cursor::default()),
            [
                A::Fence,
                A::WaitForIdle,
                A::Prepare,
                A::StopWithGate,
                A::Launch,
                A::Verify,
                A::PublishHandoff,
                A::Commit,
                A::RetireSource,
            ]
        );
        let mut flight = Flight::new(Mode::Continue);
        let mut cursor = Cursor {
            force_busy: true,
            ..Cursor::default()
        };
        for next in [A::InspectOriginal, A::ClaimUnissued, A::Fence, A::Prepare] {
            assert_eq!(flight.next(&cursor), Ok(Some(next)));
        }
        cursor.source_stop = true;
        assert_eq!(flight.next(&cursor), Ok(Some(A::StopWithReceipt)));
    }

    #[test]
    fn issued_destinations_cannot_repeat_the_source_or_provider_launch() {
        let cursor = Cursor {
            paid_dispatch: true,
            ..Cursor::default()
        };
        assert_eq!(
            actions(Mode::Adopt, &cursor),
            [
                A::InspectOriginal,
                A::Fence,
                A::Verify,
                A::PublishHandoff,
                A::Commit,
                A::RetireSource,
            ]
        );
        let mut flight = Flight::new(Mode::Adopt);
        let missing = Cursor::default();
        assert_eq!(flight.next(&missing), Ok(Some(A::InspectOriginal)));
        assert_eq!(
            flight.next(&missing),
            Err("No issued provider exists to inspect")
        );
        assert_eq!(flight.next(&cursor), Ok(None));
        let mut flight = Flight::new(Mode::Continue);
        assert_eq!(flight.next(&cursor), Ok(Some(A::InspectOriginal)));
        assert_eq!(
            flight.next(&cursor),
            Err("Issued Docker provider dispatch cannot be resumed")
        );
        assert_eq!(flight.next(&cursor), Ok(None));
    }

    #[test]
    fn completed_history_only_checks_the_original_destination_and_retires_the_source() {
        let mut cursor = Cursor {
            paid_dispatch: true,
            destination_ready: true,
            company_published: true,
            ..Cursor::default()
        };
        let mut flight = Flight::new(Mode::Reconcile);
        assert_eq!(flight.next(&cursor), Ok(Some(A::InspectOriginal)));
        assert_eq!(
            flight.next(&cursor),
            Err("Completed Docker history is inconsistent")
        );
        cursor.handoff_submitted = true;
        assert_eq!(
            actions(Mode::Reconcile, &cursor),
            [A::InspectOriginal, A::ConfirmCompleted, A::RetireSource]
        );
    }

    #[test]
    fn cancellation_or_a_replaced_account_never_close_recorded_effects() {
        use super::super::Phase::{Creating, Waiting};

        assert!(may_close_without_effects(
            Mode::New,
            Waiting,
            true,
            false,
            false
        ));
        assert!(may_close_without_effects(
            Mode::Continue,
            Creating,
            false,
            true,
            false
        ));
        assert!(!may_close_without_effects(
            Mode::Adopt,
            Creating,
            false,
            true,
            false
        ));
        assert!(!may_close_without_effects(
            Mode::New,
            Creating,
            true,
            false,
            false
        ));
        assert!(!may_close_without_effects(
            Mode::New,
            Waiting,
            true,
            false,
            true
        ));
        assert!(!may_close_without_effects(
            Mode::Continue,
            Creating,
            false,
            true,
            true
        ));
    }

    #[test]
    fn failure_preserves_a_retired_flight_and_a_previously_completed_move() {
        let mut facts = FailureObservation {
            phase: Phase::Checking,
            released: true,
            completed_before: true,
            owner_cancelled: true,
            account_changed: true,
            recorded_effects: true,
        };
        assert_eq!(facts.action(Mode::Reconcile), FailureAction::Released);
        facts.released = false;
        assert_eq!(
            facts.action(Mode::Reconcile),
            FailureAction::RetainCompletion
        );
        assert_eq!(
            facts.action(Mode::Continue),
            FailureAction::Settle(Phase::RecoveryRequired)
        );
        facts.recorded_effects = false;
        assert_eq!(
            facts.action(Mode::Continue),
            FailureAction::Settle(Phase::Failed)
        );
    }
}
