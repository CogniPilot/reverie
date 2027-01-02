use super::Documents;
use crate::office_sessions::creation::{SessionCreation, SessionParts};
use reverie_contracts::terminal_lane_v1::{
    Refusal,
    document::{Transfer, TransferReply},
    session_graph::{
        ChangeId, Creation, EnvironmentId, EnvironmentRequest, Priority, Reply, Request,
        SelectionId, SessionHandle, Snapshot,
    },
};
use reverie_core::session_terminal::runtime::RuntimeSelection;
use std::collections::HashMap;

pub(super) enum Returned {
    None,
    Session(SessionHandle),
    Selection(SessionHandle, SelectionId),
    Change(SessionHandle, ChangeId),
    Environment(SessionHandle, EnvironmentId),
}

#[derive(Default)]
pub(super) struct Memory {
    highest: u64,
    next_selection: u64,
    sessions: HashMap<SessionHandle, SessionParts>,
    selections: HashMap<SelectionId, (SessionHandle, RuntimeSelection)>,
    environments: super::environment::Views,
    changes: super::change::Changes,
}

impl Memory {
    pub(super) fn read(
        &mut self,
        documents: &mut Documents<Returned>,
        request: Transfer,
    ) -> Result<TransferReply, Refusal> {
        let result = documents.read(request, |request| self.dispatch(request));
        if let Some(returned) = result.abandoned {
            match returned {
                Returned::None => {}
                Returned::Session(handle) => self.release(handle),
                Returned::Selection(handle, id) => self.release_selection(handle, id),
                Returned::Change(handle, id) => self.changes.release(handle, id),
                Returned::Environment(handle, id) => self.environments.release(handle, id),
            }
        }
        result.reply
    }

    fn dispatch(&mut self, request: Request) -> Result<(Reply, Returned), Refusal> {
        let reply = match request {
            Request::Create { handle, config } => return self.create(handle, *config),
            Request::Read { handle } => Reply::Snapshot {
                value: Box::new(snapshot(self.subject(handle)?)),
            },
            Request::Release { handle } => {
                self.release(handle);
                Reply::Done
            }
            Request::AssignOwner { handle, owner } => {
                self.subject(handle)?.identity.set_owner(owner);
                Reply::Done
            }
            Request::SelectRuntime {
                handle,
                mode,
                accepts_prompts,
            } => {
                self.subject(handle)?.runtime.select(mode, accepts_prompts);
                Reply::Done
            }
            Request::CaptureSelection { handle } => return self.capture(handle),
            Request::BeginChange { handle } => {
                let subject = self.sessions.get(&handle).ok_or(Refusal::REPLACED)?;
                let id = self.changes.begin(handle, subject)?;
                return Ok((Reply::Change { id }, Returned::Change(handle, id)));
            }
            Request::Change {
                handle,
                id,
                request,
            } => {
                let subject = self.sessions.get_mut(&handle).ok_or(Refusal::REPLACED)?;
                self.changes.dispatch(handle, subject, id, request)?
            }
            Request::SelectionCurrent { handle, selection } => {
                let subject = self.sessions.get(&handle).ok_or(Refusal::REPLACED)?;
                Reply::Current {
                    value: self
                        .selections
                        .get(&selection)
                        .is_some_and(|(owner, original)| {
                            *owner == handle && subject.runtime.generation_current(original)
                        }),
                }
            }
            Request::ReleaseSelection { handle, selection } => {
                self.release_selection(handle, selection);
                Reply::Done
            }
            Request::Tab { handle, request } => {
                super::tab::dispatch(&mut self.subject(handle)?.tab.borrow_mut(), request)
            }
            Request::Environment { handle, request } => return self.environment(handle, request),
            Request::Conversation { handle, request } => {
                super::conversation::dispatch(self.subject(handle)?, request)
            }
            Request::Usage { handle, request } => Reply::Usage {
                value: super::usage::dispatch(
                    &mut self.subject(handle)?.usage.borrow_mut(),
                    request,
                ),
            },
        };
        Ok((reply, Returned::None))
    }

    fn subject(&mut self, handle: SessionHandle) -> Result<&mut SessionParts, Refusal> {
        self.sessions.get_mut(&handle).ok_or(Refusal::REPLACED)
    }

    fn environment(
        &mut self,
        handle: SessionHandle,
        request: EnvironmentRequest,
    ) -> Result<(Reply, Returned), Refusal> {
        let subject = self.sessions.get_mut(&handle).ok_or(Refusal::REPLACED)?;
        let (value, captured) =
            self.environments
                .dispatch(handle, &mut subject.environment, request)?;
        Ok((
            Reply::Environment { value },
            captured.map_or(Returned::None, |id| Returned::Environment(handle, id)),
        ))
    }

    fn create(
        &mut self,
        handle: SessionHandle,
        config: Creation,
    ) -> Result<(Reply, Returned), Refusal> {
        if handle.get() <= self.highest {
            return Err(Refusal::INVALID);
        }
        self.highest = handle.get();
        let parts = SessionCreation::from(config)
            .create()
            .map_err(|_| Refusal::INVALID)?;
        self.sessions.insert(handle, parts);
        Ok((Reply::Created, Returned::Session(handle)))
    }

    fn capture(&mut self, handle: SessionHandle) -> Result<(Reply, Returned), Refusal> {
        let original = self.subject(handle)?.runtime.generation();
        let next = self
            .next_selection
            .checked_add(1)
            .ok_or(Refusal::UNAVAILABLE)?;
        let id = SelectionId::try_new(next).ok_or(Refusal::UNAVAILABLE)?;
        self.next_selection = next;
        self.selections.insert(id, (handle, original));
        Ok((Reply::Selection { id }, Returned::Selection(handle, id)))
    }

    fn release(&mut self, handle: SessionHandle) {
        self.sessions.remove(&handle);
        self.selections.retain(|_, (owner, _)| *owner != handle);
        self.environments.release_owner(handle);
        self.changes.release_owner(handle);
    }

    fn release_selection(&mut self, handle: SessionHandle, selection: SelectionId) {
        if self
            .selections
            .get(&selection)
            .is_some_and(|(owner, _)| *owner == handle)
        {
            self.selections.remove(&selection);
        }
    }
}

fn snapshot(parts: &SessionParts) -> Snapshot {
    let tab = parts.tab.borrow();
    let conversation = parts.conversation.selected();
    let priority = parts.runtime.priority();
    let origin = parts.identity.origin();
    Snapshot {
        id: parts.controls.subject.id().to_vec(),
        owner: parts.controls.subject.owner(),
        mode: parts.controls.subject.mode(),
        accepts_prompts: parts.runtime.accepts_prompts(),
        resume_id: parts.runtime.resume_id(),
        version: parts.runtime.version(),
        priority: Priority {
            enabled: priority.enabled(),
            nice_value: priority.nice_value().into(),
        },
        created_at: origin.created_at.into(),
        history_limit: origin.history_limit.into(),
        parent_session_id: origin.parent_session_id.clone(),
        name: tab.name().to_vec(),
        name_source: tab.name_source().into(),
        conversation: conversation.id().map(<[u16]>::to_vec),
        conversation_pending: conversation.is_pending(),
        conversation_first_hand: conversation.is_first_hand(),
        conversation_chain: conversation.chain().to_vec(),
    }
}
