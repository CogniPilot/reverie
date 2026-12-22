//! Worker-pool transport for a revision-bound plan journal reservation.
use super::plan_move::journal_error;
use super::plan_move_publication::OfficePlanMoveJournalDraft;
use napi::{Env, Error, Result, Task, bindgen_prelude::AsyncTask};
use napi_derive::napi;
use reverie_store::{
    plan_move_journal::{capacity::SettlementCapacity, reservation::wire_fits},
    plan_move_journal_lock::{JournalDraft, JournalReservation, JournalRevision, ReservationError},
};

#[napi]
#[derive(Default)]
pub struct OfficePlanMoveCapacity(pub(super) SettlementCapacity);

#[napi]
impl OfficePlanMoveCapacity {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn budget(&self, wire: String) -> Result<Option<String>> {
        self.0.budget_wire(&wire).map_err(Error::from_reason)
    }
}

#[napi]
pub struct OfficePlanMoveReservation(Option<JournalReservation>);

#[napi]
impl OfficePlanMoveReservation {
    #[napi]
    pub fn requires_disjoint_admission(&self) -> Result<bool> {
        Ok(self
            .0
            .as_ref()
            .ok_or_else(consumed)?
            .requires_disjoint_admission())
    }

    #[napi]
    pub fn stage(&mut self) -> Result<AsyncTask<StageReservation>> {
        let reservation = self.0.take().ok_or_else(consumed)?;
        Ok(AsyncTask::new(StageReservation(Some(reservation))))
    }
}

fn consumed() -> Error {
    Error::from_reason("The plan move reservation has been consumed")
}

pub struct ReadReservation(
    pub(super) JournalRevision,
    pub(super) String,
    pub(super) SettlementCapacity,
);

impl Task for ReadReservation {
    type Output = JournalReservation;
    type JsValue = OfficePlanMoveReservation;

    fn compute(&mut self) -> Result<Self::Output> {
        self.0
            .reserve_docker(&self.1, self.2.clone())
            .map_err(Error::from_reason)
    }

    fn resolve(&mut self, _env: Env, reservation: Self::Output) -> Result<Self::JsValue> {
        Ok(OfficePlanMoveReservation(Some(reservation)))
    }
}

pub struct StageReservation(Option<JournalReservation>);

impl Task for StageReservation {
    type Output = Option<JournalDraft>;
    type JsValue = Option<OfficePlanMoveJournalDraft>;

    fn compute(&mut self) -> Result<Self::Output> {
        self.0
            .take()
            .ok_or_else(consumed)?
            .stage()
            .map_err(projection_error)
    }

    fn resolve(&mut self, _env: Env, draft: Self::Output) -> Result<Self::JsValue> {
        Ok(draft.map(OfficePlanMoveJournalDraft::from_draft))
    }
}

pub(super) fn projection_error(error: ReservationError) -> Error {
    match error {
        ReservationError::Invalid(reason) => Error::from_reason(reason),
        ReservationError::Store(error) => journal_error(error),
    }
}

#[napi]
pub fn office_plan_move_journal_fits(wire: String) -> AsyncTask<JournalFits> {
    AsyncTask::new(JournalFits(wire))
}

pub struct JournalFits(String);

impl Task for JournalFits {
    type Output = bool;
    type JsValue = bool;

    fn compute(&mut self) -> Result<bool> {
        wire_fits(&self.0).map_err(Error::from_reason)
    }

    fn resolve(&mut self, _env: Env, fits: bool) -> Result<bool> {
        Ok(fits)
    }
}
