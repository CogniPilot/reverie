//! End the exact registration and publish only an eligible original result.
use super::{Claimant, DOCKER_PANE, InnerEnd, MAX_ENDED, Mux, Record, Registry, truthy};
use reverie_contracts::{
    boxed_provider::Namespace,
    js_json::Value,
    terminal_lane_v1::{EndScope, Ended, Mutation, Outcome, Read, Refusal, Reply, SessionId},
};
use reverie_core::terminal_reconcile::local_name_fragment;
use reverie_host::{
    docker_pane::{Engine, Placement},
    tmux_observation::RegisteredEnd,
};
use tokio::time::{Duration, timeout};

const END_DEADLINE: Duration = Duration::from_secs(11);

impl Mux {
    /// The front's session deletion uses the same native claim as a console request.
    pub async fn end(&self, id: &SessionId) -> bool {
        let Some(Ok(Reply::MuxBegun { mutation })) = self.read_for(
            Claimant::Front,
            Read::MuxBegin {
                session_id: id.clone(),
            },
        ) else {
            return false;
        };
        let claim = EndClaim {
            owner: self,
            mutation,
        };
        let result = self.end_claimed(&claim.mutation, EndScope::Session).await;
        matches!(result, Ok(Outcome::Ended(Ended::Ended)))
            && self.read_for(
                Claimant::Front,
                Read::MuxEndPublish {
                    mutation: claim.mutation.clone(),
                },
            ) == Some(Ok(Reply::MuxDone))
    }

    pub(super) async fn end_claimed(
        &self,
        mutation: &Mutation,
        scope: EndScope,
    ) -> Result<Outcome, Refusal> {
        let original = self.registry().sessions.mutation_target(mutation)?;
        let (name, selection) = match stop_effect(&original.record, scope) {
            Ok(effect) => effect,
            Err(status) => return Ok(Outcome::Ended(status)),
        };
        self.registry()
            .sessions
            .begin_end(mutation, &original.registration)?;
        let current = || {
            self.registry()
                .sessions
                .ending(mutation, &original.registration)
        };
        let end = self.0.host.end_selected(&name, selection, &current);
        let status = match timeout(END_DEADLINE, end).await {
            Ok(Outcome::Ended(status)) => status,
            Ok(Outcome::Done(true)) if matches!(selection, RegisteredEnd::Viewer(_)) => {
                Ended::Ended
            }
            _ => Ended::Unconfirmed,
        };
        // Both deletion paths must retain the registration on a lost reply.
        // The owner already reports a confirmed absent session as ended.
        if status == Ended::Ended {
            self.registry()
                .sessions
                .observe_end(mutation, &original.registration)?;
        }
        Ok(Outcome::Ended(status))
    }
}

struct EndClaim<'a> {
    owner: &'a Mux,
    mutation: Mutation,
}

impl Drop for EndClaim<'_> {
    fn drop(&mut self) {
        self.owner.read_for(
            Claimant::Front,
            Read::MuxRelease {
                mutation: self.mutation.clone(),
            },
        );
    }
}

fn stop_effect(record: &Record, scope: EndScope) -> Result<(String, RegisteredEnd), Ended> {
    let name = record
        .text("muxName")
        .filter(|name| local_name_fragment(name).is_some())
        .ok_or(Ended::Unverified)?;
    let Some(Value::Number(pid)) = record.get("pid") else {
        return Err(Ended::Unverified);
    };
    if !(2.0..=f64::from(i32::MAX)).contains(pid) || pid.fract() != 0.0 {
        return Err(Ended::Unverified);
    }
    let pid = *pid as i32;
    let remote = truthy(record.get("remote"));
    let selection = match scope {
        EndScope::Session if remote => RegisteredEnd::Viewer(pid),
        EndScope::Session => RegisteredEnd::Session(pid),
        EndScope::Pane
            if remote || truthy(record.get("docker")) || truthy(record.get("discovered")) =>
        {
            return Err(Ended::Unverified);
        }
        EndScope::Pane => RegisteredEnd::Pane(pid),
    };
    Ok((name, selection))
}

pub(super) fn publish(
    registry: &mut Registry,
    mutation: &Mutation,
    claimant: Claimant,
) -> Result<Option<InnerEnd>, Refusal> {
    let (registration, record) = registry.sessions.remove_ended(mutation, claimant)?;
    if let Some(name) = record.text("muxName") {
        registry.exits.clear(&name);
    }
    if registry.ended.len() == MAX_ENDED {
        registry.ended.pop_front();
    }
    registry.ended.push_back(registration);
    Ok(inner(&record))
}

/// The registered launch, never a console notification, selects the original
/// Engine and the exact in-container pane. Skip unmarked legacy viewers.
pub(super) fn inner(record: &Record) -> Option<InnerEnd> {
    if truthy(record.get("remote")) || truthy(record.get("discovered")) {
        return None;
    }
    let key = record.text(DOCKER_PANE)?;
    let docker = object(record.get("docker")?)?;
    let engine = match docker.text("engine")?.as_str() {
        "docker" => Engine::Docker,
        "podman" => Engine::Podman,
        _ => return None,
    };
    let context = optional_text(&docker, "context")?;
    let daemon = optional_text(&docker, "daemonHost")?;
    let continuation = docker.get("continuation");
    let placement = Placement {
        container: &docker.text("containerName")?,
        engine,
        context: context.as_deref(),
        daemon_host: daemon.as_deref(),
        employee: match continuation {
            Some(value) => Some(namespace(value)?),
            None => None,
        },
    };
    placement.registered_end(&record.text("sessionId")?, &key)
}

fn object(value: &Value) -> Option<Record> {
    match value {
        Value::Object(fields) => Some(Record::from_object(fields.clone())),
        _ => None,
    }
}

fn optional_text(record: &Record, key: &str) -> Option<Option<String>> {
    match record.get(key) {
        None => Some(None),
        Some(_) => Some(Some(record.text(key)?)),
    }
}

fn namespace(value: &Value) -> Option<Namespace> {
    let placement = object(value)?;
    let Some(plan) = placement.get("planReplacement") else {
        return Some(Namespace::Shared);
    };
    Namespace::parse(optional_text(&object(plan)?, "runtimeNamespace")?.as_deref()).ok()
}
