//! Correlate a captured requester with exact move evidence. Live actor authorization,
//! journal ownership and engine observations remain required independently.
mod attendance;

use super::valid_id;
use crate::{
    docker_worker_credential::{MAX_SAFE_GENERATION, WorkerOwner, hex32, uuid},
    docker_worker_selection::{Binding, digest},
};
use serde::Deserialize;
use serde_json::value::RawValue;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Subject {
    employee_id: String,
    owner: Option<WorkerOwner>,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct Choice {
    move_id: String,
    to_account: String,
    force_busy: bool,
    return_to_office: Option<bool>,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Purpose {
    Choice,
    Original,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Scope {
    requester: attendance::Actor,
    employee_id: String,
    owner: Option<WorkerOwner>,
    session_id: String,
    session_generation: u64,
    container_id: String,
    purpose: Purpose,
    choice: Option<Choice>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Capture {
    scope: Scope,
    source_binding: Box<RawValue>,
    source_recipe: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reservation {
    session_id: String,
    #[serde(flatten)]
    choice: Choice,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Journal<'a> {
    id: &'a str,
    subject: Subject,
    old_session: &'a str,
    new_session: Option<&'a str>,
    to_account: &'a str,
    choice: Choice,
    #[serde(borrow)]
    source_binding: &'a RawValue,
    source_owner: Option<WorkerOwner>,
    target_session: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CurrentBinding<'a> {
    session_id: &'a str,
    session_generation: u64,
    #[serde(borrow)]
    binding: Option<&'a RawValue>,
    recipe: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Target<'a> {
    session_id: &'a str,
    session_generation: u64,
    operation_id: &'a str,
    credential_id: &'a str,
    template_digest: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Destination<'a> {
    container_id: &'a str,
    image_id: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Publication<'a> {
    paid: bool,
    published: bool,
    #[serde(borrow)]
    target: Target<'a>,
    #[serde(borrow)]
    destination: &'a RawValue,
    #[serde(borrow)]
    policy: &'a RawValue,
}

pub struct RequesterEvidence {
    capture: Capture,
    binding_digest: String,
}

impl RequesterEvidence {
    pub fn capture(wire: &str) -> Option<Self> {
        let capture: Capture = serde_json::from_str(wire).ok()?;
        let scope = &capture.scope;
        let source: Binding = serde_json::from_str(capture.source_binding.get()).ok()?;
        let coherent = valid_id(&scope.employee_id)
            && uuid(&scope.session_id)
            && (1..=MAX_SAFE_GENERATION).contains(&scope.session_generation)
            && hex32(&scope.container_id).is_some()
            && hex32(&capture.source_recipe).is_some()
            && source.session_id == scope.session_id
            && source.session_generation == scope.session_generation
            && source.container_id == scope.container_id
            && scope.choice.as_ref().is_none_or(Choice::valid);
        if !coherent {
            return None;
        }
        let binding_digest = digest(capture.source_binding.get()).ok()?;
        Some(Self {
            capture,
            binding_digest,
        })
    }

    pub fn matches_subject(&self, wire: &str) -> bool {
        serde_json::from_str::<Subject>(wire)
            .is_ok_and(|subject| self.capture.scope.matches_subject(&subject))
    }

    pub fn matches_reservation(&self, wire: &str) -> bool {
        let scope = &self.capture.scope;
        scope.purpose == Purpose::Choice
            && serde_json::from_str::<Reservation>(wire).is_ok_and(|input| {
                input.session_id == scope.session_id && scope.choice.as_ref() == Some(&input.choice)
            })
    }

    pub fn matches_journal(&self, wire: &str) -> bool {
        let Ok(journal) = serde_json::from_str::<Journal<'_>>(wire) else {
            return false;
        };
        let scope = &self.capture.scope;
        scope.matches_subject(&journal.subject)
            && journal.source_owner == scope.owner
            && journal.old_session == scope.session_id
            && journal.id == journal.choice.move_id
            && journal.to_account == journal.choice.to_account
            && journal.new_session == Some(journal.target_session)
            && scope
                .choice
                .as_ref()
                .is_none_or(|choice| *choice == journal.choice)
            && digest(journal.source_binding.get())
                .is_ok_and(|digest| digest == self.binding_digest)
    }

    pub fn matches_source_binding(&self, wire: &str) -> bool {
        let Ok(current) = serde_json::from_str::<CurrentBinding<'_>>(wire) else {
            return false;
        };
        current.session_id == self.capture.scope.session_id
            && current.session_generation == self.capture.scope.session_generation
            && current
                .binding
                .is_some_and(|binding| binding.get() == self.capture.source_binding.get())
            && current.recipe == self.capture.source_recipe
    }

    pub fn matches_published_binding(&self, current_wire: &str, publication_wire: &str) -> bool {
        let Ok(current) = serde_json::from_str::<CurrentBinding<'_>>(current_wire) else {
            return false;
        };
        let Ok(publication) = serde_json::from_str::<Publication<'_>>(publication_wire) else {
            return false;
        };
        publication.matches(current, &self.capture.scope)
    }
}

impl Scope {
    fn matches_subject(&self, subject: &Subject) -> bool {
        self.employee_id == subject.employee_id && self.owner == subject.owner
    }
}

impl Choice {
    fn valid(&self) -> bool {
        valid_id(&self.move_id)
            && valid_id(&self.to_account)
            && self.return_to_office != Some(false)
    }
}

impl Publication<'_> {
    fn matches(&self, current: CurrentBinding<'_>, scope: &Scope) -> bool {
        let target = &self.target;
        if !self.paid
            || !self.published
            || target.session_id == scope.session_id
            || Some(target.session_generation) != scope.session_generation.checked_add(1)
            || current.session_id != target.session_id
            || current.session_generation != target.session_generation
            || current.recipe != target.template_digest
        {
            return false;
        }
        let Some(binding) = current
            .binding
            .and_then(|wire| serde_json::from_str::<Binding>(wire.get()).ok())
        else {
            return false;
        };
        let Ok(destination) = serde_json::from_str::<Destination<'_>>(self.destination.get())
        else {
            return false;
        };
        binding.session_id == target.session_id
            && binding.session_generation == target.session_generation
            && binding.operation_id == target.operation_id
            && binding.credential_id == target.credential_id
            && binding.container_id == destination.container_id
            && binding.image_id == destination.image_id
            && digest(self.destination.get()).is_ok_and(|digest| digest == binding.original_digest)
            && digest(self.policy.get()).is_ok_and(|digest| digest == binding.policy_digest)
    }
}

#[cfg(test)]
mod tests;
