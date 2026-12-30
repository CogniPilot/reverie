//! Sync and off-thread transports of the same checked native state writer.

use super::{OfficeStateSessions, OfficeTabLayouts, OfficeUsageHistory};
use crate::node::{
    plan_move_company::OfficePlanCompanyPublication, provider_launch::OfficeProviderLaunch,
};
use napi::{
    Env, Task,
    bindgen_prelude::{AsyncTask, Either, Function, PromiseRaw, Utf16String},
};
use napi_derive::napi;
use reverie_application::office_sessions::state_writes::{Admission, StateWrites, Turn};
use reverie_contracts::provider_launch::{LaunchScope, state_edit::AbsentLaptop};
use reverie_core::provider_launch::WriterAdmission;
use reverie_store::{
    StoreError,
    main_state::{
        DiskLaunch, LaunchWrite, MainStateImport, MainStatePublication, MainStateTransfer,
        PublicationKind, SaveDecision, StateOrigin, StoppedRevision, Submission,
    },
};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
};

mod timer;
pub use timer::OfficeSaveWake;
use timer::SaveTimer;

// The publication guard can synchronously report a new edit. Borrow the
// writer only for individual transitions and release it before calling JS.
#[napi]
pub struct OfficeMainStatePublication {
    writer: RefCell<MainStatePublication>,
    turns: StateWrites,
    timer: SaveTimer,
}

#[napi]
pub struct OfficeStoppedRevision(StoppedRevision);

#[napi]
pub struct OfficeStateSubmission(Submission);

#[napi]
impl OfficeStateSubmission {
    #[napi(getter)]
    pub fn acknowledged(&self) -> bool {
        self.0.acknowledged()
    }
}

#[napi]
pub struct OfficeProviderWrite(Option<LaunchWrite>);

#[napi(object, object_from_js = false)]
pub struct OfficeProjectedSubmission {
    pub ticket: OfficeStateSubmission,
    pub attempted: String,
}

#[napi(object, object_to_js = false)]
pub struct OfficeAbsentLaptop {
    pub session_id: Utf16String,
    pub employee_id: Utf16String,
    pub owner: Option<Utf16String>,
    pub absent: Vec<String>,
}

#[napi(object, object_from_js = false)]
pub struct OfficeAbsentSubmission {
    pub submission: OfficeProjectedSubmission,
    pub saved: String,
}

impl From<(Submission, String)> for OfficeProjectedSubmission {
    fn from((ticket, attempted): (Submission, String)) -> Self {
        Self {
            ticket: OfficeStateSubmission(ticket),
            attempted,
        }
    }
}

impl OfficeMainStatePublication {
    pub(in crate::node) fn bind_launch(
        &self,
        admission: WriterAdmission,
        scope: &LaunchScope,
        attempt: &str,
    ) -> napi::Result<OfficeProviderWrite> {
        self.writer
            .borrow()
            .bind_launch(admission, scope, attempt)
            .map(|write| OfficeProviderWrite(Some(write)))
            .map_err(import_error)
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeMainStateImport {
    pub sessions: OfficeStateSessions,
    pub layouts: OfficeTabLayouts,
    pub usage: OfficeUsageHistory,
    pub metadata: String,
    pub history: Option<String>,
    pub origin: String,
}

impl From<MainStateImport> for OfficeMainStateImport {
    fn from(import: MainStateImport) -> Self {
        let metadata = import.metadata.json();
        Self {
            sessions: OfficeStateSessions(import.sessions, import.metadata),
            layouts: OfficeTabLayouts(RefCell::new(import.layouts)),
            usage: OfficeUsageHistory(import.usage),
            metadata,
            history: import.history,
            origin: match import.origin {
                StateOrigin::New => "new",
                StateOrigin::Main => "main",
                StateOrigin::Backup => "backup",
                StateOrigin::HeldBackup => "held-backup",
                StateOrigin::Held => "held",
            }
            .into(),
        }
    }
}

fn import_error(error: StoreError) -> napi::Error {
    napi::Error::from_reason(error.to_string())
}

#[napi]
pub struct OfficeMainWriteTurn(Turn);

#[napi]
impl OfficeMainWriteTurn {
    #[napi]
    pub fn release(&mut self) {
        self.0.release();
    }
}

impl OfficeMainStatePublication {
    fn require_turn(&self, turn: &OfficeMainWriteTurn) -> napi::Result<()> {
        self.turns
            .owns(&turn.0)
            .then_some(())
            .ok_or_else(|| napi::Error::from_reason("Original state writer required"))
    }
}

#[napi]
impl OfficeMainStatePublication {
    #[napi]
    pub fn try_write(&self) -> Option<OfficeMainWriteTurn> {
        self.turns.try_write().map(OfficeMainWriteTurn)
    }

    #[napi]
    pub fn pending_writes(&self) -> f64 {
        self.turns.pending() as f64
    }

    /// Reserve synchronously. Only contending callers need a runtime wakeup.
    #[napi]
    pub fn queue_write<'env>(
        &self,
        env: &'env Env,
    ) -> napi::Result<Either<OfficeMainWriteTurn, PromiseRaw<'env, OfficeMainWriteTurn>>> {
        match self.turns.reserve() {
            Admission::Now(turn) => Ok(Either::A(OfficeMainWriteTurn(turn))),
            Admission::Waiting(receiver) => env
                .spawn_future(async move {
                    receiver.await.map(OfficeMainWriteTurn).map_err(|_| {
                        napi::Error::from_reason("State writer closed before admission")
                    })
                })
                .map(Either::B),
        }
    }

    #[napi(constructor)]
    pub fn new(path: String) -> Self {
        Self {
            writer: RefCell::new(MainStatePublication::new(PathBuf::from(path))),
            turns: StateWrites::default(),
            timer: SaveTimer::default(),
        }
    }

    #[napi]
    pub fn open(&self, defaults: String) -> napi::Result<OfficeMainStateImport> {
        self.writer
            .borrow_mut()
            .open(&defaults)
            .map(Into::into)
            .map_err(import_error)
    }

    #[napi]
    pub fn prepare_directory(&self) -> napi::Result<Option<i32>> {
        match self.writer.borrow().prepare_directory() {
            Ok(()) => Ok(None),
            Err(StoreError::Io { source, .. }) => source
                .raw_os_error()
                .map(Some)
                .ok_or_else(|| napi::Error::from_reason("State directory preparation failed")),
            Err(error) => Err(import_error(error)),
        }
    }

    #[napi]
    pub fn fresh(
        &self,
        turn: &OfficeMainWriteTurn,
        defaults: String,
    ) -> napi::Result<OfficeMainStateImport> {
        self.require_turn(turn)?;
        MainStateImport::fresh(&defaults)
            .map(Into::into)
            .map_err(import_error)
    }

    #[napi]
    pub fn import_backup(
        &self,
        turn: &OfficeMainWriteTurn,
        defaults: String,
        retained: &OfficeStateSessions,
    ) -> napi::Result<OfficeMainStateImport> {
        self.require_turn(turn)?;
        self.writer
            .borrow_mut()
            .restore_backup(&defaults, &retained.1)
            .map(Into::into)
            .map_err(import_error)
    }

    #[napi]
    pub fn check_launch(&self, id: Utf16String, expected: Option<String>) -> napi::Result<()> {
        self.writer
            .borrow()
            .check_launch(&id, DiskLaunch::Original(expected.as_deref()))
            .map_err(|_| napi::Error::from_reason("Unconfirmed original native intent file"))
    }

    #[napi]
    pub fn check_retired_launch(&self, id: Utf16String) -> napi::Result<()> {
        self.writer
            .borrow()
            .check_launch(&id, DiskLaunch::Retired)
            .map_err(|_| napi::Error::from_reason("The current native intent file changed"))
    }

    #[napi]
    pub fn select_stopped_revision(
        &self,
        id: Utf16String,
        original: Option<String>,
        previous: Option<&OfficeStoppedRevision>,
    ) -> napi::Result<OfficeStoppedRevision> {
        self.writer
            .borrow_mut()
            .select_stopped_launch(&id, original.as_deref(), previous.map(|proof| &proof.0))
            .map(OfficeStoppedRevision)
            .map_err(|_| napi::Error::from_reason("Original main writer revision changed"))
    }

    #[napi]
    pub fn check_stopped_revision(
        &self,
        revision: Option<&OfficeStoppedRevision>,
    ) -> napi::Result<()> {
        self.writer
            .borrow()
            .check_stopped(revision.map(|proof| &proof.0))
            .map_err(|_| napi::Error::from_reason("The original stopped writer revision changed"))
    }

    #[napi]
    pub fn publication_held(&self) -> bool {
        self.writer.borrow().held()
    }

    #[napi]
    pub fn allows_recovery(&self, previous: Option<&OfficeStoppedRevision>) -> bool {
        self.writer
            .borrow()
            .allows_recovery(previous.map(|proof| &proof.0))
    }

    #[napi]
    pub fn submit(&self, json: String, purpose: String) -> napi::Result<OfficeStateSubmission> {
        let kind = match purpose.as_str() {
            "ordinary" => PublicationKind::Ordinary,
            "config" | "watcher" => PublicationKind::Checked,
            "boxed-adoption" => PublicationKind::BoxedAdoption,
            _ => return Err(napi::Error::from_reason("Invalid state publication")),
        };
        self.writer
            .borrow_mut()
            .submit(json, kind)
            .map(OfficeStateSubmission)
            .map_err(import_error)
    }

    #[napi]
    pub fn submit_plan_target(
        &self,
        issued: &OfficePlanCompanyPublication,
        base: String,
        saved: String,
    ) -> napi::Result<OfficeProjectedSubmission> {
        issued
            .0
            .submit_session(&mut self.writer.borrow_mut(), &base, &saved)
            .map(Into::into)
            .map_err(napi::Error::from_reason)
    }

    #[napi]
    pub fn submit_launch(
        &self,
        admission: &mut OfficeProviderWrite,
        base: String,
        id: Utf16String,
        snapshot: String,
        previous: Option<String>,
    ) -> napi::Result<OfficeProjectedSubmission> {
        let write = admission.0.take().ok_or_else(|| {
            napi::Error::from_reason("Original provider writer admission required")
        })?;
        self.writer
            .borrow_mut()
            .submit_launch(write, &base, id.as_ref(), previous.as_deref(), &snapshot)
            .map(Into::into)
            .map_err(import_error)
    }

    #[napi]
    pub fn submit_unused(
        &self,
        launch: &mut OfficeProviderLaunch,
        base: String,
        id: Utf16String,
        expected_prior: Option<String>,
    ) -> napi::Result<OfficeProjectedSubmission> {
        self.writer
            .borrow_mut()
            .submit_unused(
                &mut launch.publication,
                &base,
                &id,
                expected_prior.as_deref(),
            )
            .map(Into::into)
            .map_err(import_error)
    }

    #[napi]
    pub fn submit_absent(
        &self,
        base: String,
        scope: OfficeAbsentLaptop,
    ) -> napi::Result<OfficeAbsentSubmission> {
        let target = AbsentLaptop {
            session: &scope.session_id,
            employee: &scope.employee_id,
            owner: scope.owner.as_deref(),
            containers: &scope.absent,
        };
        let (ticket, attempted, saved) = self
            .writer
            .borrow_mut()
            .submit_absent(&base, &target)
            .map_err(import_error)?;
        Ok(OfficeAbsentSubmission {
            submission: (ticket, attempted).into(),
            saved,
        })
    }

    #[napi]
    pub fn submit_stopped(
        &self,
        recovery: &OfficeStoppedRevision,
        base: String,
        snapshot: String,
        launch: Option<&mut OfficeProviderLaunch>,
    ) -> napi::Result<OfficeProjectedSubmission> {
        self.writer
            .borrow_mut()
            .submit_stopped(
                &recovery.0,
                &base,
                &snapshot,
                launch.map(|op| &mut op.publication),
            )
            .map(Into::into)
            .map_err(import_error)
    }

    #[napi]
    pub fn confirm_boxed(&self, ticket: &OfficeStateSubmission) -> napi::Result<bool> {
        self.writer
            .borrow_mut()
            .confirm_boxed(&ticket.0)
            .map_err(import_error)
    }

    #[napi]
    pub fn acknowledge(&self, ticket: &OfficeStateSubmission) -> napi::Result<bool> {
        self.writer
            .borrow_mut()
            .acknowledge(&ticket.0)
            .map_err(import_error)
    }

    #[napi]
    pub fn reject_submission(
        &self,
        uncertain: bool,
        ticket: Option<&OfficeStateSubmission>,
    ) -> napi::Result<bool> {
        let held = self
            .writer
            .borrow_mut()
            .reject(ticket.map(|submitted| &submitted.0), uncertain)
            .map_err(import_error)?;
        if held {
            self.timer.cancel();
        }
        Ok(held)
    }

    #[napi]
    pub fn record_failure(&self, now_ms: f64) -> OfficeSaveRetry {
        let retry = self.writer.borrow_mut().record_failure(now_ms);
        OfficeSaveRetry {
            wake: self.timer.start(retry.wake),
            opened: retry.opened,
        }
    }

    #[napi]
    pub fn request_save(&self, now_ms: f64) -> Option<OfficeSaveWake> {
        // A coalesced edit preserves the original wake.
        self.writer
            .borrow_mut()
            .request_save(now_ms)
            .map(|wake| self.timer.start(wake))
    }

    #[napi]
    pub fn take_save(&self, now_ms: f64, timer: bool) -> Either<String, OfficeSaveWake> {
        self.timer.cancel();
        match self.writer.borrow_mut().take_save(now_ms, timer) {
            SaveDecision::Idle => Either::A("idle".into()),
            SaveDecision::Write => Either::A("write".into()),
            SaveDecision::Wait(wake) => Either::B(self.timer.start(wake)),
        }
    }

    #[napi]
    pub fn stage_checked(&self, recovery: Option<&OfficeStoppedRevision>) -> napi::Result<()> {
        self.writer
            .borrow_mut()
            .stage_publication(recovery.map(|proof| &proof.0))
            .map_err(import_error)?;
        self.timer.cancel();
        Ok(())
    }

    #[napi]
    pub fn decline_checked(&self, now_ms: f64) -> Option<OfficeSaveWake> {
        self.timer
            .replace(self.writer.borrow_mut().decline_checked(now_ms))
    }

    #[napi]
    pub fn cancel_saves(&self) {
        self.writer.borrow_mut().cancel_saves();
        self.timer.cancel();
    }

    #[napi]
    pub fn next_save(&self, now_ms: f64) -> Option<OfficeSaveWake> {
        self.timer.replace(self.writer.borrow().next_save(now_ms))
    }

    #[napi]
    pub fn reset_retry(&self, now_ms: f64) -> Option<OfficeSaveWake> {
        self.timer
            .replace(self.writer.borrow_mut().reset_retry(now_ms))
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeSaveRetry {
    pub wake: OfficeSaveWake,
    pub opened: bool,
}

#[napi(object)]
#[derive(Clone)]
pub struct OfficeMainStateProblem {
    pub code: String,
    pub uncertain: bool,
    pub cleanup: Vec<String>,
}

impl From<StoreError> for OfficeMainStateProblem {
    fn from(error: StoreError) -> Self {
        let uncertain = error.is_uncertain();
        let mut cleanup = Vec::new();
        let primary = primary_code(&error, &mut cleanup);
        Self {
            code: primary.into(),
            uncertain,
            cleanup,
        }
    }
}

fn primary_code(error: &StoreError, cleanup: &mut Vec<String>) -> &'static str {
    match error {
        StoreError::CommitUncertain { cause } => primary_code(cause, cleanup),
        StoreError::Finalization { primary, secondary } => {
            cleanup.push(secondary.code().into());
            primary_code(primary, cleanup)
        }
        other => other.code(),
    }
}

#[napi]
pub fn office_publish_main_state(
    path: String,
    ticket: &OfficeStateSubmission,
    publication: &OfficeMainStatePublication,
    guard: Option<Function<'_, (), bool>>,
) -> Option<OfficeMainStateProblem> {
    let transfer =
        publication
            .writer
            .borrow_mut()
            .dispatch(Path::new(&path), &ticket.0, guard.is_some());
    // The JS guard may itself observe or edit the store. Never hold the native
    // publication borrow across the call.
    transfer
        .and_then(|write| write.execute(|| guard.is_some_and(|f| f.call(()).unwrap_or(false))))
        .err()
        .map(Into::into)
}

#[napi]
pub fn office_save_main_state(
    path: String,
    ticket: &OfficeStateSubmission,
    publication: &OfficeMainStatePublication,
) -> AsyncTask<SaveState> {
    let write = publication
        .writer
        .borrow_mut()
        .dispatch(Path::new(&path), &ticket.0, false);
    AsyncTask::new(SaveState { write: Some(write) })
}

pub struct SaveState {
    write: Option<Result<MainStateTransfer, StoreError>>,
}

impl Task for SaveState {
    type Output = Option<OfficeMainStateProblem>;
    type JsValue = Option<OfficeMainStateProblem>;

    fn compute(&mut self) -> napi::Result<Self::Output> {
        let write = self
            .write
            .take()
            .ok_or_else(|| napi::Error::from_reason("State transfer consumed"))?;
        Ok(write
            .and_then(|transfer| transfer.execute(|| false))
            .err()
            .map(Into::into))
    }

    fn resolve(&mut self, _env: Env, problem: Self::Output) -> napi::Result<Self::JsValue> {
        Ok(problem)
    }
}
