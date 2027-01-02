use napi::Error;
use napi_derive::napi;
use reverie_core::plan_move::view::{DockerObservation, Observation};

#[napi(object)]
pub struct OfficePlanMoveDockerViewFacts {
    pub company_published: bool,
    pub handoff_submitted: Option<bool>,
    pub retirement_pending: bool,
    pub can_abandon: bool,
}

#[napi(object)]
pub struct OfficePlanMoveViewFacts {
    pub phase: String,
    pub in_flight: bool,
    pub resource_intent: bool,
    pub adopting_existing: bool,
    pub docker: Option<OfficePlanMoveDockerViewFacts>,
}

#[napi(object, object_from_js = false)]
pub struct OfficePlanMoveView {
    pub phase: Option<&'static str>,
    pub resource_phase: Option<&'static str>,
    pub backend: Option<&'static str>,
    pub handoff_state: Option<&'static str>,
    pub allowed_actions: Option<Vec<&'static str>>,
    pub automatic_input_held: bool,
}

#[napi]
pub fn office_plan_move_view(facts: OfficePlanMoveViewFacts) -> napi::Result<OfficePlanMoveView> {
    let projection = Observation {
        phase: facts.phase.parse().map_err(Error::from_reason)?,
        in_flight: facts.in_flight,
        resource_intent: facts.resource_intent,
        adopting_existing: facts.adopting_existing,
        docker: facts.docker.map(|docker| DockerObservation {
            company_published: docker.company_published,
            handoff_submitted: docker.handoff_submitted,
            retirement_pending: docker.retirement_pending,
            can_abandon: docker.can_abandon,
        }),
    }
    .project();
    let (backend, handoff_state, allowed_actions, automatic_input_held) = match projection.docker {
        Some(docker) => (
            Some("docker"),
            docker.handoff_state,
            Some(docker.allowed_actions.to_vec()),
            docker.automatic_input_held,
        ),
        None => (None, None, None, false),
    };
    Ok(OfficePlanMoveView {
        phase: projection.phase,
        resource_phase: projection.resource_phase,
        backend,
        handoff_state,
        allowed_actions,
        automatic_input_held,
    })
}
