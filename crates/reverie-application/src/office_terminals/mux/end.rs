//! End the exact registration and publish only an eligible original result.
use super::{Claimant, MAX_ENDED, Mux, Record, Registry, truthy};
use reverie_contracts::{
    js_json::Value,
    terminal_lane_v1::{
        Effect, EndScope, Ended, Mutation, Outcome, Read, Refusal, Reply, SessionId,
    },
};
use reverie_core::terminal_reconcile::local_name_fragment;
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
        let effect = match stop_effect(&original.record, scope) {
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
        let status = match effect {
            None => Ended::Unverified,
            Some(effect) => {
                // Only the compatibility detach command has a boolean reply.
                let detach = matches!(effect, Effect::Kill { .. });
                match timeout(END_DEADLINE, self.0.host.end_selected(effect, &current)).await {
                    Ok(Outcome::Ended(status)) => status,
                    Ok(Outcome::Done(true)) if detach => Ended::Ended,
                    _ => Ended::Unconfirmed,
                }
            }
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

fn stop_effect(record: &Record, scope: EndScope) -> Result<Option<Effect>, Ended> {
    let name = record
        .text("muxName")
        .filter(|name| local_name_fragment(name).is_some());
    let remote = truthy(record.get("remote"));
    match scope {
        EndScope::Session if remote => Ok(name.map(|name| Effect::Kill { name })),
        EndScope::Session => Ok(name.map(|name| Effect::End { name, only: None })),
        EndScope::Pane => {
            if remote || truthy(record.get("docker")) || truthy(record.get("discovered")) {
                return Err(Ended::Unverified);
            }
            let name = name.ok_or(Ended::Unverified)?;
            let Some(Value::Number(pid)) = record.get("pid") else {
                return Err(Ended::Unverified);
            };
            if !(2.0..=f64::from(i32::MAX)).contains(pid) || pid.fract() != 0.0 {
                return Err(Ended::Unverified);
            }
            Ok(Some(Effect::End {
                name,
                only: Some(*pid as i32),
            }))
        }
    }
}

pub(super) fn publish(
    registry: &mut Registry,
    mutation: &Mutation,
    claimant: Claimant,
) -> Result<Reply, Refusal> {
    let (registration, record) = registry.sessions.remove_ended(mutation, claimant)?;
    if let Some(name) = record.text("muxName") {
        registry.exits.clear(&name);
    }
    if registry.ended.len() == MAX_ENDED {
        registry.ended.pop_front();
    }
    registry.ended.push_back(registration);
    Ok(Reply::MuxDone)
}
