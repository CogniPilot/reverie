use super::*;

fn observation(phase: Phase) -> Observation {
    Observation {
        phase,
        in_flight: false,
        resource_intent: false,
        adopting_existing: false,
        docker: None,
    }
}

fn docker() -> DockerObservation {
    DockerObservation {
        company_published: false,
        handoff_submitted: None,
        retirement_pending: false,
        can_abandon: true,
    }
}

#[test]
fn completion_remains_provisional_until_the_relevant_flight_ends() {
    let mut facts = observation(Phase::Completed);
    facts.in_flight = true;
    assert_eq!(facts.project().phase, None);
    facts.adopting_existing = true;
    assert_eq!(facts.project().phase, Some("checking"));
    facts.adopting_existing = false;
    facts.resource_intent = true;
    let resource = facts.project();
    assert_eq!(resource.phase, Some("checking"));
    assert_eq!(resource.resource_phase, Some("verifying"));
    facts.docker = Some(docker());
    let docker = facts.project();
    assert_eq!(docker.phase, Some("checking"));
    assert_eq!(docker.resource_phase, None);
    facts.in_flight = false;
    assert_eq!(facts.project().phase, None);
}

#[test]
fn an_active_adoption_keeps_a_non_resource_move_checking() {
    let mut facts = observation(Phase::RecoveryRequired);
    facts.docker = Some(docker());
    facts.in_flight = true;
    let active = facts.project();
    assert_eq!(active.phase, Some("checking"));
    assert!(active.docker.unwrap().allowed_actions.is_empty());
    facts.resource_intent = true;
    assert_eq!(facts.project().phase, None);
}

#[test]
fn offers_only_actions_supported_by_current_phase_and_capability() {
    let mut facts = observation(Phase::RecoveryRequired);
    facts.docker = Some(docker());
    assert_eq!(
        facts.project().docker.unwrap().allowed_actions,
        ["continue-original", "abandon"]
    );
    facts.resource_intent = true;
    assert_eq!(
        facts.project().docker.unwrap().allowed_actions,
        ["continue-original"]
    );
    facts.resource_intent = false;
    facts.docker.as_mut().unwrap().can_abandon = false;
    assert_eq!(
        facts.project().docker.unwrap().allowed_actions,
        ["continue-original"]
    );
    facts.phase = Phase::Completed;
    assert!(facts.project().docker.unwrap().allowed_actions.is_empty());
    facts.docker.as_mut().unwrap().retirement_pending = true;
    assert_eq!(
        facts.project().docker.unwrap().allowed_actions,
        ["continue-original"]
    );
    facts.in_flight = true;
    assert!(facts.project().docker.unwrap().allowed_actions.is_empty());
    facts.phase = Phase::Failed;
    facts.in_flight = false;
    assert!(facts.project().docker.unwrap().allowed_actions.is_empty());
}

#[test]
fn handoff_status_starts_at_company_publication() {
    let mut facts = observation(Phase::Checking);
    facts.docker = Some(docker());
    assert_eq!(facts.project().docker.unwrap().handoff_state, None);
    facts.docker.as_mut().unwrap().company_published = true;
    assert_eq!(facts.project().docker.unwrap().handoff_state, Some("owed"));
    facts.docker.as_mut().unwrap().handoff_submitted = Some(false);
    assert_eq!(
        facts.project().docker.unwrap().handoff_state,
        Some("unconfirmed")
    );
    facts.docker.as_mut().unwrap().handoff_submitted = Some(true);
    assert_eq!(
        facts.project().docker.unwrap().handoff_state,
        Some("delivered")
    );
}

#[test]
fn routine_input_waits_for_the_published_active_handoff() {
    for phase in [
        Phase::Waiting,
        Phase::Creating,
        Phase::Stopping,
        Phase::Starting,
        Phase::Checking,
        Phase::RecoveryRequired,
    ] {
        let mut facts = observation(phase);
        facts.docker = Some(docker());
        assert!(!facts.project().docker.unwrap().automatic_input_held);
        facts.docker.as_mut().unwrap().company_published = true;
        assert!(facts.project().docker.unwrap().automatic_input_held);
        facts.docker.as_mut().unwrap().handoff_submitted = Some(false);
        assert!(facts.project().docker.unwrap().automatic_input_held);
        facts.docker.as_mut().unwrap().handoff_submitted = Some(true);
        assert!(!facts.project().docker.unwrap().automatic_input_held);
    }
}

#[test]
fn closed_moves_leave_compensating_handoffs_to_their_own_service() {
    for phase in [Phase::Completed, Phase::Failed] {
        let mut facts = observation(phase);
        facts.docker = Some(docker());
        facts.docker.as_mut().unwrap().company_published = true;
        assert!(!facts.project().docker.unwrap().automatic_input_held);
        facts.in_flight = true;
        assert_eq!(
            facts.project().docker.unwrap().automatic_input_held,
            phase == Phase::Completed
        );
    }
}
