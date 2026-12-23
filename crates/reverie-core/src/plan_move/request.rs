//! Reconcile an approved request with its owner-scoped move observation.
use super::Phase;

#[derive(PartialEq, Eq)]
pub struct MoveIdentity<'a> {
    pub id: &'a str,
    pub employee: &'a str,
    pub source_session: &'a str,
    pub target_session: Option<&'a str>,
    pub source_account: &'a str,
    pub target_account: &'a str,
}

pub enum RequestPhase {
    Executing,
    Held,
}

pub struct MoveObservation<'a> {
    pub identity: MoveIdentity<'a>,
    pub phase: Phase,
    pub adopted_existing: bool,
    /// The owner-scoped view of the original Docker journal records delivery.
    pub original_handoff_submitted: bool,
    pub source_cleanup_verified: bool,
    pub progress_changed: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Reconciliation {
    Keep,
    MissingExecution,
    Follow { phase: Option<Phase>, persist: bool },
}

pub fn reconcile(
    phase: RequestPhase,
    request: &MoveIdentity<'_>,
    observed: Option<MoveObservation<'_>>,
) -> Reconciliation {
    let Some(observed) = observed else {
        return match phase {
            RequestPhase::Held => Reconciliation::Keep,
            RequestPhase::Executing => Reconciliation::MissingExecution,
        };
    };
    match phase {
        RequestPhase::Held
            if observed.phase == Phase::Completed
                && (observed.adopted_existing
                    || observed.original_handoff_submitted && request.target_session.is_some())
                && observed.source_cleanup_verified
                && &observed.identity == request =>
        {
            Reconciliation::Follow {
                phase: Some(Phase::Completed),
                persist: true,
            }
        }
        RequestPhase::Executing if observed.identity.id == request.id => {
            let terminal = matches!(
                observed.phase,
                Phase::Completed | Phase::Failed | Phase::RecoveryRequired
            );
            Reconciliation::Follow {
                phase: terminal.then_some(observed.phase),
                persist: terminal || observed.progress_changed,
            }
        }
        _ => Reconciliation::Keep,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity() -> MoveIdentity<'static> {
        MoveIdentity {
            id: "move",
            employee: "employee",
            source_session: "source",
            target_session: Some("target"),
            source_account: "old-plan",
            target_account: "new-plan",
        }
    }

    fn observed(phase: Phase) -> MoveObservation<'static> {
        MoveObservation {
            identity: identity(),
            phase,
            adopted_existing: false,
            original_handoff_submitted: false,
            source_cleanup_verified: false,
            progress_changed: false,
        }
    }

    #[test]
    fn held_request_releases_only_after_verified_adoption_of_the_same_move() {
        let request = identity();
        let mut observed = observed(Phase::Completed);
        observed.adopted_existing = true;
        assert_eq!(
            reconcile(RequestPhase::Held, &request, None),
            Reconciliation::Keep
        );
        assert_eq!(
            reconcile(RequestPhase::Held, &request, Some(observed)),
            Reconciliation::Keep
        );
        let mut complete = MoveObservation {
            identity: identity(),
            adopted_existing: true,
            source_cleanup_verified: true,
            ..self::observed(Phase::Completed)
        };
        complete.identity.target_session = Some("other-target");
        assert_eq!(
            reconcile(RequestPhase::Held, &request, Some(complete)),
            Reconciliation::Keep
        );
        assert_eq!(
            reconcile(
                RequestPhase::Held,
                &request,
                Some(MoveObservation {
                    adopted_existing: true,
                    source_cleanup_verified: true,
                    ..self::observed(Phase::Completed)
                })
            ),
            Reconciliation::Follow {
                phase: Some(Phase::Completed),
                persist: true
            }
        );
    }

    #[test]
    fn a_held_request_requires_a_recorded_target_for_original_handoff_completion() {
        let mut request = identity();
        request.target_session = None;
        let mut completion = observed(Phase::Completed);
        completion.identity.target_session = None;
        completion.original_handoff_submitted = true;
        completion.source_cleanup_verified = true;
        assert_eq!(
            reconcile(RequestPhase::Held, &request, Some(completion)),
            Reconciliation::Keep
        );
    }

    #[test]
    fn an_executing_request_persists_a_terminal_phase_even_when_the_observation_is_unchanged() {
        let request = identity();
        for phase in [Phase::Completed, Phase::Failed, Phase::RecoveryRequired] {
            assert_eq!(
                reconcile(RequestPhase::Executing, &request, Some(observed(phase))),
                Reconciliation::Follow {
                    phase: Some(phase),
                    persist: true
                }
            );
        }
        assert_eq!(
            reconcile(
                RequestPhase::Executing,
                &request,
                Some(observed(Phase::Waiting))
            ),
            Reconciliation::Follow {
                phase: None,
                persist: false
            }
        );
        assert_eq!(
            reconcile(RequestPhase::Executing, &request, None),
            Reconciliation::MissingExecution
        );
    }
}
