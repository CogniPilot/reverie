//! Async transport for staging and verifying the plan journal's native writer.
use super::plan_move::{OfficePlanMoveJournalLock, journal_error};
use super::plan_move_reservation::{OfficePlanMoveCapacity, ReadReservation, projection_error};
use napi::{
    Env, Error, Result, Task,
    bindgen_prelude::{AsyncTask, ClassInstance, Utf16String},
};
use napi_derive::napi;
use reverie_store::plan_move_journal::{capacity::SettlementCapacity, docker};
use reverie_store::plan_move_journal_lock::{
    JournalDraft, JournalPublication, JournalRead, JournalRevision, JournalWrite,
};

#[napi]
pub struct OfficePlanMoveJournalRevision(JournalRevision);

#[napi]
impl OfficePlanMoveJournalRevision {
    #[napi]
    pub fn wire(&self) -> Option<String> {
        self.0.wire().map(str::to_owned)
    }

    #[napi]
    pub fn reserve_docker(
        &self,
        wire: String,
        capacity: ClassInstance<'_, OfficePlanMoveCapacity>,
    ) -> AsyncTask<ReadReservation> {
        AsyncTask::new(ReadReservation(self.0.clone(), wire, capacity.0.clone()))
    }

    #[napi]
    pub fn stage_docker_edit(
        &self,
        id: Utf16String,
        expected: String,
        command: String,
        capacity: ClassInstance<'_, OfficePlanMoveCapacity>,
    ) -> AsyncTask<EditJournal> {
        AsyncTask::new(EditJournal {
            revision: self.0.clone(),
            id,
            expected,
            command,
            capacity: capacity.0.clone(),
        })
    }

    #[napi]
    pub fn prepare(&self, wire: String) -> AsyncTask<PrepareJournal> {
        AsyncTask::new(PrepareJournal(Some(self.0.write(wire))))
    }
}

#[napi]
pub fn office_plan_move_containers(cursor: String) -> Result<String> {
    docker::containers(&cursor).map_err(Error::from_reason)
}

#[napi]
pub fn office_plan_move_restored_compatible(cursor: String, observed: String) -> bool {
    docker::restored_compatible(&cursor, &observed)
}

pub struct EditJournal {
    revision: JournalRevision,
    id: Utf16String,
    expected: String,
    command: String,
    capacity: SettlementCapacity,
}

impl Task for EditJournal {
    type Output = Option<JournalDraft>;
    type JsValue = Option<OfficePlanMoveJournalDraft>;

    fn compute(&mut self) -> Result<Self::Output> {
        self.revision
            .edit_docker(&self.id, &self.expected, &self.command)
            .map_err(Error::from_reason)?
            .stage(&self.capacity)
            .map_err(projection_error)
    }

    fn resolve(&mut self, _env: Env, draft: Self::Output) -> Result<Self::JsValue> {
        Ok(draft.map(OfficePlanMoveJournalDraft::from_draft))
    }
}

#[napi]
pub struct OfficePlanMoveJournalDraft(Option<JournalDraft>, bool);

impl OfficePlanMoveJournalDraft {
    pub(super) fn from_draft(draft: JournalDraft) -> Self {
        Self(Some(draft), false)
    }
}

#[napi]
impl OfficePlanMoveJournalDraft {
    #[napi]
    pub fn wire(&self) -> Result<String> {
        let draft = self.0.as_ref().ok_or_else(consumed)?;
        Ok(draft.wire().to_owned())
    }

    #[napi]
    pub fn reserved_row(&self) -> Option<String> {
        self.0.as_ref()?.reserved_row().map(str::to_owned)
    }

    #[napi]
    pub fn publish(
        &mut self,
        lock: ClassInstance<'_, OfficePlanMoveJournalLock>,
    ) -> Result<AsyncTask<FinishJournal>> {
        let held = lock.held()?;
        let publication = take(&mut self.0)?.publish(held);
        self.1 = match &publication {
            Ok(_) => true,
            Err(error) => error.is_uncertain(),
        };
        let publication = publication.map_err(journal_error)?;
        Ok(AsyncTask::new(FinishJournal::Confirm(Some(publication))))
    }

    #[napi]
    pub fn issued(&self) -> bool {
        self.1
    }

    #[napi]
    pub fn discard(&mut self) -> Option<AsyncTask<FinishJournal>> {
        self.0
            .take()
            .map(|draft| AsyncTask::new(FinishJournal::Discard(Some(draft))))
    }
}

pub struct ReadJournal(pub(super) Option<JournalRead>);

impl Task for ReadJournal {
    type Output = JournalRevision;
    type JsValue = OfficePlanMoveJournalRevision;

    fn compute(&mut self) -> Result<Self::Output> {
        take(&mut self.0)?.load().map_err(journal_error)
    }

    fn resolve(&mut self, _env: Env, revision: Self::Output) -> Result<Self::JsValue> {
        Ok(OfficePlanMoveJournalRevision(revision))
    }
}

pub struct PrepareJournal(Option<JournalWrite>);

impl Task for PrepareJournal {
    type Output = JournalDraft;
    type JsValue = OfficePlanMoveJournalDraft;

    fn compute(&mut self) -> Result<Self::Output> {
        take(&mut self.0)?.prepare().map_err(journal_error)
    }

    fn resolve(&mut self, _env: Env, draft: Self::Output) -> Result<Self::JsValue> {
        Ok(OfficePlanMoveJournalDraft::from_draft(draft))
    }
}

pub enum FinishJournal {
    Confirm(Option<JournalPublication>),
    Discard(Option<JournalDraft>),
}

impl Task for FinishJournal {
    type Output = ();
    type JsValue = ();

    fn compute(&mut self) -> Result<()> {
        match self {
            Self::Confirm(publication) => take(publication)?.confirm(),
            Self::Discard(draft) => take(draft)?.discard(),
        }
        .map_err(journal_error)
    }

    fn resolve(&mut self, _env: Env, (): ()) -> Result<()> {
        Ok(())
    }
}

fn take<T>(slot: &mut Option<T>) -> Result<T> {
    slot.take().ok_or_else(consumed)
}

fn consumed() -> Error {
    Error::from_reason("The plan move journal operation has been consumed")
}
