//! Captures stay with the original environment; wire handles never reconstruct them.
use reverie_contracts::terminal_lane_v1::{
    Refusal,
    session_graph::{
        EnvironmentEntry, EnvironmentId, EnvironmentRead, EnvironmentReply as Reply,
        EnvironmentRequest as Request, SessionHandle,
    },
};
use reverie_core::session_environment::{
    EnvEntry, EnvironmentLaunchCheck, EnvironmentRemovals, SessionEnvironment,
};
use std::collections::HashMap;

enum Capture {
    Launch(EnvironmentLaunchCheck),
    Removals(EnvironmentRemovals),
}

#[derive(Default)]
pub(super) struct Views {
    next: u64,
    captures: HashMap<EnvironmentId, (SessionHandle, Capture)>,
}

impl Views {
    pub(super) fn dispatch(
        &mut self,
        owner: SessionHandle,
        environment: &mut SessionEnvironment,
        request: Request,
    ) -> Result<(Reply, Option<EnvironmentId>), Refusal> {
        let reply = match request {
            Request::Read { query } => self.read(owner, environment, query),
            Request::Update { remove, assign } => {
                environment.update(remove, entries(assign));
                Reply::Done
            }
            Request::SelectAccount { assign } => {
                environment.select_account(entries(assign));
                Reply::Done
            }
            Request::MergeLaunch {
                assign,
                subscription,
            } => Reply::Keys {
                value: Some(environment.merge_launch(entries(assign), subscription)),
            },
            Request::CaptureLaunch { recipe } => {
                return self.capture(owner, Capture::Launch(environment.capture_launch(recipe)));
            }
            Request::CaptureRemovals => {
                return self.capture(owner, Capture::Removals(environment.capture_removals()));
            }
            Request::AcknowledgeRemovals { token } => {
                if let Some(Capture::Removals(original)) = self.original(owner, token) {
                    environment.acknowledge_removals(original);
                }
                Reply::Done
            }
            Request::Release { token } => {
                self.release(owner, token);
                Reply::Done
            }
        };
        Ok((reply, None))
    }

    fn read(
        &self,
        owner: SessionHandle,
        environment: &SessionEnvironment,
        query: EnvironmentRead,
    ) -> Reply {
        match query {
            EnvironmentRead::Entries => Reply::Entries {
                value: environment.entries().map(wire_entries),
            },
            EnvironmentRead::Get { key } => Reply::Value {
                value: environment.get(&key).map(<[u16]>::to_vec),
            },
            EnvironmentRead::Persisted { subscription } => Reply::Entries {
                value: nonempty(wire_entries(environment.persisted(subscription))),
            },
            EnvironmentRead::PendingRemovals => Reply::Keys {
                value: nonempty(environment.removals().map(<[u16]>::to_vec).collect()),
            },
            EnvironmentRead::LaunchCurrent { token, recipe } => Reply::Current {
                value: match self.original(owner, token) {
                    Some(Capture::Launch(original)) => {
                        environment.launch_current(original, &recipe)
                    }
                    _ => false,
                },
            },
        }
    }

    fn capture(
        &mut self,
        owner: SessionHandle,
        capture: Capture,
    ) -> Result<(Reply, Option<EnvironmentId>), Refusal> {
        let next = self.next.checked_add(1).ok_or(Refusal::UNAVAILABLE)?;
        let token = EnvironmentId::try_new(next).ok_or(Refusal::UNAVAILABLE)?;
        self.next = next;
        let reply = match &capture {
            Capture::Launch(_) => Reply::Launch { token },
            Capture::Removals(original) => Reply::Removals {
                token,
                keys: nonempty(original.keys().map(<[u16]>::to_vec).collect()),
            },
        };
        self.captures.insert(token, (owner, capture));
        Ok((reply, Some(token)))
    }

    fn original(&self, owner: SessionHandle, token: EnvironmentId) -> Option<&Capture> {
        self.captures
            .get(&token)
            .filter(|(original, _)| *original == owner)
            .map(|(_, capture)| capture)
    }

    pub(super) fn release(&mut self, owner: SessionHandle, token: EnvironmentId) {
        if self.original(owner, token).is_some() {
            self.captures.remove(&token);
        }
    }

    pub(super) fn release_owner(&mut self, owner: SessionHandle) {
        self.captures.retain(|_, (original, _)| *original != owner);
    }
}

fn entries(values: Vec<EnvironmentEntry>) -> Vec<EnvEntry> {
    values
        .into_iter()
        .map(|entry| (entry.key, entry.value))
        .collect()
}
fn wire_entries<'a>(values: impl Iterator<Item = (&'a [u16], &'a [u16])>) -> Vec<EnvironmentEntry> {
    values
        .map(|(key, value)| EnvironmentEntry {
            key: key.to_vec(),
            value: value.to_vec(),
        })
        .collect()
}
fn nonempty<T>(values: Vec<T>) -> Option<Vec<T>> {
    (!values.is_empty()).then_some(values)
}
