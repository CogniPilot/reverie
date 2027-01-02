//! Keep the original runtime, environment and conversation together across a plan move.
use crate::office_sessions::{creation::SessionParts, runtime::change::RuntimeChange};
use reverie_contracts::terminal_lane_v1::{
    Refusal,
    session_graph::{ChangeId, ChangeRequest, Reply, SessionHandle},
};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Changes {
    next: u64,
    changes: HashMap<ChangeId, (SessionHandle, RuntimeChange)>,
}

impl Changes {
    pub(super) fn begin(
        &mut self,
        handle: SessionHandle,
        subject: &SessionParts,
    ) -> Result<ChangeId, Refusal> {
        let next = self.next.checked_add(1).ok_or(Refusal::UNAVAILABLE)?;
        let id = ChangeId::try_new(next).ok_or(Refusal::UNAVAILABLE)?;
        let change = subject.runtime.begin_runtime_change(
            subject.identity.assignment(),
            &subject.environment,
            &subject.conversation,
        );
        self.next = next;
        self.changes.insert(id, (handle, change));
        Ok(id)
    }

    pub(super) fn dispatch(
        &mut self,
        handle: SessionHandle,
        subject: &mut SessionParts,
        id: ChangeId,
        request: ChangeRequest,
    ) -> Result<Reply, Refusal> {
        let outcome = match request {
            ChangeRequest::ReplaceRecipe { recipe } => self.original(handle, id)?.replace_recipe(
                &mut subject.runtime,
                &mut subject.environment,
                &mut subject.conversation,
                *recipe,
            ),
            ChangeRequest::RefreshAccount { account } => self
                .original(handle, id)?
                .refresh_account(&subject.runtime, &mut subject.environment, account),
            ChangeRequest::Rollback => {
                return Ok(Reply::Changed {
                    value: self.original(handle, id)?.rollback(
                        &mut subject.runtime,
                        &mut subject.environment,
                        &mut subject.conversation,
                    ),
                });
            }
            ChangeRequest::Release => {
                self.release(handle, id);
                return Ok(Reply::Done);
            }
        };
        Ok(match outcome {
            Ok(()) => Reply::Done,
            Err(error) => Reply::Failure {
                failure: error.message().to_owned(),
            },
        })
    }

    fn original(
        &mut self,
        handle: SessionHandle,
        id: ChangeId,
    ) -> Result<&mut RuntimeChange, Refusal> {
        self.changes
            .get_mut(&id)
            .filter(|(owner, _)| *owner == handle)
            .map(|(_, change)| change)
            .ok_or(Refusal::REPLACED)
    }

    pub(super) fn release(&mut self, handle: SessionHandle, id: ChangeId) {
        if self
            .changes
            .get(&id)
            .is_some_and(|(owner, _)| *owner == handle)
        {
            self.changes.remove(&id);
        }
    }

    pub(super) fn release_owner(&mut self, handle: SessionHandle) {
        self.changes.retain(|_, (owner, _)| *owner != handle);
    }
}
