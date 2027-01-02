//! Public status only. Journaled phases remain provisional during an active flight.
use super::Phase;

pub struct Observation {
    pub phase: Phase,
    pub in_flight: bool,
    pub resource_intent: bool,
    pub adopting_existing: bool,
    pub docker: Option<DockerObservation>,
}

pub struct DockerObservation {
    pub company_published: bool,
    pub handoff_submitted: Option<bool>,
    pub retirement_pending: bool,
    pub can_abandon: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct View {
    pub phase: Option<&'static str>,
    pub resource_phase: Option<&'static str>,
    pub docker: Option<DockerView>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct DockerView {
    pub handoff_state: Option<&'static str>,
    pub allowed_actions: &'static [&'static str],
    /// Denial only: routine automation must wait for the active move's handoff.
    pub automatic_input_held: bool,
}

impl Observation {
    pub fn project(&self) -> View {
        let checking = self.in_flight
            && match self.phase {
                Phase::Completed => {
                    self.docker.is_some() || self.resource_intent || self.adopting_existing
                }
                Phase::RecoveryRequired => !self.resource_intent,
                _ => false,
            };
        let verifying = checking
            && self.phase == Phase::Completed
            && self.resource_intent
            && self.docker.is_none();
        View {
            phase: checking.then_some("checking"),
            resource_phase: verifying.then_some("verifying"),
            docker: self.docker.as_ref().map(|docker| self.docker_view(docker)),
        }
    }

    fn docker_view(&self, docker: &DockerObservation) -> DockerView {
        let held = self.phase == Phase::RecoveryRequired;
        let ready = held || self.phase == Phase::Completed && docker.retirement_pending;
        let allowed_actions = if self.in_flight || !ready {
            &[][..]
        } else if held && !self.resource_intent && docker.can_abandon {
            &["continue-original", "abandon"][..]
        } else {
            &["continue-original"][..]
        };
        let handoff_state = docker
            .company_published
            .then_some(match docker.handoff_submitted {
                Some(true) => "delivered",
                Some(false) => "unconfirmed",
                None => "owed",
            });
        DockerView {
            handoff_state,
            allowed_actions,
            automatic_input_held: docker.company_published
                && self.phase != Phase::Failed
                && (self.phase != Phase::Completed || self.in_flight)
                && docker.handoff_submitted != Some(true),
        }
    }
}

#[cfg(test)]
mod tests;
