//! Transport for the paired office's plan move policy.
use super::plan_move_activity::OfficePlanMoveActivity;
use super::plan_move_publication::ReadJournal;
use super::plan_move_reservation::OfficePlanMoveCapacity;
use napi::{
    Env, Error, Result, Task,
    bindgen_prelude::{AsyncTask, Buffer, ClassInstance, Function, Utf16String},
};
use napi_derive::napi;
use reverie_contracts::plan_move_transition;
use reverie_core::plan_move::{Decision, Phase, StepLimits, StepWatch, startup};
use reverie_store::{
    StoreError, StoreFault,
    plan_move_journal::{
        self,
        actor::{Currency, CurrencyError, JournalActor},
    },
    plan_move_journal_lock::{
        JournalRetention, PlanMoveJournalLock, RetentionObservation, retention_needed,
    },
    plan_recovery_receipts::{self, Action},
};
use std::{
    cell::RefCell,
    io::ErrorKind,
    path::{Path, PathBuf},
};

#[napi]
pub fn office_plan_move_transition(before: String, after: String) -> Option<String> {
    plan_move_transition::validate(&before, &after)
        .err()
        .map(str::to_owned)
}

#[napi]
pub fn office_docker_task_transition(after: String, before: Option<String>) -> bool {
    plan_move_transition::task_allowed(before.as_deref(), &after)
}

#[napi]
pub fn office_docker_ephemeral_transition(after: String, before: Option<String>) -> bool {
    plan_move_transition::ephemeral_allowed(before.as_deref(), &after)
}

#[napi(object)]
pub struct OfficePlanMoveDecision {
    pub action: String,
    pub reason: String,
    pub grace_ms: u32,
}

#[napi]
pub struct OfficePlanMoveWatch {
    watch: StepWatch,
    limits: StepLimits,
}

fn phase(value: &str) -> Result<Phase> {
    value.parse().map_err(Error::from_reason)
}

fn limits(value: &str) -> Result<StepLimits> {
    serde_json::from_str(value).map_err(|_| Error::from_reason("Invalid plan move step limits"))
}

#[napi]
impl OfficePlanMoveWatch {
    #[napi(constructor)]
    pub fn new(initial_phase: String, overrides: Option<String>) -> Result<Self> {
        Ok(Self {
            watch: StepWatch::new(phase(&initial_phase)?),
            limits: overrides
                .as_deref()
                .map(limits)
                .transpose()?
                .unwrap_or_default(),
        })
    }

    #[napi(getter)]
    pub fn check_ms(&self) -> u32 {
        self.limits.check_ms
    }

    #[napi]
    pub fn progress(&mut self, elapsed_ms: u32) {
        self.watch.progress(elapsed_ms);
    }

    #[napi]
    pub fn check(
        &mut self,
        current_phase: String,
        elapsed_ms: u32,
        overrides: Option<String>,
    ) -> Result<OfficePlanMoveDecision> {
        let overrides = overrides.as_deref().map(limits).transpose()?;
        let limits = overrides.as_ref().unwrap_or(&self.limits);
        let (action, reason) = match self.watch.check(phase(&current_phase)?, elapsed_ms, limits) {
            Decision::Wait => ("wait", String::new()),
            Decision::Interrupt(reason) => ("interrupt", reason),
            Decision::Release(reason) => ("release", reason),
        };
        Ok(OfficePlanMoveDecision {
            action: action.to_owned(),
            reason,
            grace_ms: limits.grace_ms,
        })
    }
}

#[napi]
pub fn office_plan_move_composer_wait(elapsed_ms: f64, answering_first_run: bool) -> bool {
    reverie_core::plan_move::composer_wait_continues(elapsed_ms, answering_first_run)
}

#[napi]
pub fn office_plan_move_maximum_states(seed: String, epoch: String) -> napi::Result<String> {
    reverie_store::plan_move_journal::capacity::maximum_states(&seed, &epoch)
        .map_err(napi::Error::from_reason)
}

#[napi]
pub struct OfficePlanMoveJournalLock(Option<PlanMoveJournalLock>);

#[napi(object, object_to_js = false)]
pub struct OfficeRetentionObservation {
    pub id: Utf16String,
    pub phase: String,
}

#[napi]
pub fn office_plan_move_retention_needed(count: u32) -> bool {
    retention_needed(count as usize)
}

pub struct ArchiveSettled(Option<JournalRetention>);

impl Task for ArchiveSettled {
    type Output = Vec<Vec<u16>>;
    type JsValue = Vec<Utf16String>;

    fn compute(&mut self) -> Result<Self::Output> {
        self.0
            .take()
            .ok_or_else(closed_lock)?
            .run()
            .map_err(journal_error)
    }

    fn resolve(&mut self, _env: Env, ids: Self::Output) -> Result<Self::JsValue> {
        Ok(ids.into_iter().map(Utf16String::from).collect())
    }
}

#[napi]
impl OfficePlanMoveJournalLock {
    #[napi(constructor)]
    pub fn new(journal: String) -> Result<Self> {
        Ok(Self(Some(
            PlanMoveJournalLock::open(Path::new(&journal)).map_err(lock_error)?,
        )))
    }

    #[napi]
    pub fn try_acquire(&mut self) -> Result<bool> {
        self.0
            .as_mut()
            .ok_or_else(closed_lock)?
            .try_acquire()
            .map_err(lock_error)
    }

    #[napi]
    pub fn check(&self) -> Result<()> {
        self.held()?.check().map_err(lock_error)
    }

    #[napi]
    pub fn read(&self) -> Result<AsyncTask<ReadJournal>> {
        let read = self.held()?.read().map_err(journal_error)?;
        Ok(AsyncTask::new(ReadJournal(Some(read))))
    }

    #[napi]
    pub fn read_company(&self) -> Result<AsyncTask<ReadJournal>> {
        let read = self.held()?.read_company().map_err(journal_error)?;
        Ok(AsyncTask::new(ReadJournal(Some(read))))
    }

    #[napi]
    pub fn archive_settled(
        &self,
        observed: Vec<OfficeRetentionObservation>,
        activity: ClassInstance<'_, OfficePlanMoveActivity>,
    ) -> Result<AsyncTask<ArchiveSettled>> {
        let observed = observed
            .into_iter()
            .map(|seen| {
                Ok(RetentionObservation {
                    id: seen.id.to_vec(),
                    phase: phase(&seen.phase)?,
                })
            })
            .collect::<Result<_>>()?;
        let retention = self
            .held()?
            .retention(activity.activity(), observed)
            .map_err(journal_error)?;
        Ok(AsyncTask::new(ArchiveSettled(Some(retention))))
    }

    #[napi]
    pub fn close(&mut self) -> Result<()> {
        self.0
            .take()
            .ok_or_else(closed_lock)?
            .close()
            .map_err(lock_error)
    }
}

impl OfficePlanMoveJournalLock {
    pub(super) fn held(&self) -> Result<&PlanMoveJournalLock> {
        self.0.as_ref().ok_or_else(closed_lock)
    }
}

fn closed_lock() -> Error {
    Error::from_reason("Private Docker plan move lock has closed")
}

fn lock_error(error: StoreError) -> Error {
    if matches!(&error, StoreError::Io { fault: StoreFault::LockBusy, source }
        if source.kind() == ErrorKind::WouldBlock)
    {
        return Error::from_reason(
            "Canonical state transaction lock unavailable; nothing committed",
        );
    }
    Error::from_reason(format!(
        "Private Docker plan move lock is unavailable ({error})"
    ))
}

#[napi]
pub struct OfficePlanMoveJournal(RefCell<JournalActor>);

#[napi]
impl OfficePlanMoveJournal {
    #[napi(constructor)]
    pub fn new(file: String, capacity: ClassInstance<'_, OfficePlanMoveCapacity>) -> Self {
        Self(RefCell::new(JournalActor::new(
            PathBuf::from(file),
            capacity.0.clone(),
        )))
    }

    #[napi]
    pub fn require_current(
        &self,
        id: Utf16String,
        epoch: String,
        seed_digest: String,
        read_completed: bool,
        validate: Function<'_, String, ()>,
    ) -> Result<()> {
        let expected = Currency {
            id: &id,
            epoch: &epoch,
            seed_digest: &seed_digest,
            read_completed,
        };
        self.0
            .try_borrow_mut()
            .map_err(|_| Error::from_reason("The plan move journal is already validating"))?
            .require_current(expected, |wire| validate.call(wire.to_owned()))
            .map_err(|error| match error {
                CurrencyError::Store(error) => journal_error(error),
                CurrencyError::Compatibility(error) => error,
                CurrencyError::Refused(reason) => Error::from_reason(reason),
            })
    }
}

pub(super) fn journal_error(error: StoreError) -> Error {
    Error::from_reason(format!(
        "Private Docker plan move journal is unavailable ({error})"
    ))
}

#[napi]
pub fn office_read_plan_move_journal(file: String) -> AsyncTask<ReadInstalledJournal> {
    AsyncTask::new(ReadInstalledJournal(PathBuf::from(file)))
}

#[napi(object, object_from_js = false)]
pub struct OfficeStartupChange {
    pub index: u32,
    pub phase: &'static str,
    pub reason: Option<&'static str>,
}

#[napi(object, object_from_js = false)]
pub struct OfficeStartupJournal {
    pub wire: String,
    pub changes: Vec<OfficeStartupChange>,
}

#[napi]
pub fn office_load_plan_move_startup(file: String) -> AsyncTask<ReadStartupJournal> {
    AsyncTask::new(ReadStartupJournal(file.into()))
}

pub struct ReadStartupJournal(PathBuf);

impl Task for ReadStartupJournal {
    type Output = plan_move_journal::startup::StartupJournal;
    type JsValue = OfficeStartupJournal;

    fn compute(&mut self) -> Result<Self::Output> {
        plan_move_journal::startup::load(&self.0)
            .map_err(|error| Error::from_reason(error.to_string()))
    }

    fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
        Ok(OfficeStartupJournal {
            wire: output.wire,
            changes: output
                .changes
                .into_iter()
                .map(|change| OfficeStartupChange {
                    index: change.index,
                    phase: change.phase.as_str(),
                    reason: change.reason,
                })
                .collect(),
        })
    }
}

#[napi(object, object_to_js = false)]
pub struct OfficeRestartObservation {
    pub phase: String,
    pub resource: bool,
}

#[napi(object, object_from_js = false)]
pub struct OfficeRestartPhase {
    pub phase: &'static str,
    pub reason: Option<&'static str>,
}

#[napi]
pub fn office_plan_move_restart_phases(
    observed: Vec<OfficeRestartObservation>,
) -> Result<Vec<OfficeRestartPhase>> {
    observed
        .into_iter()
        .map(|row| {
            let state = startup::restarted(phase(&row.phase)?, row.resource);
            Ok(OfficeRestartPhase {
                phase: state.phase.as_str(),
                reason: state.reason,
            })
        })
        .collect()
}

pub struct ReadInstalledJournal(PathBuf);

impl Task for ReadInstalledJournal {
    type Output = Option<Vec<u8>>;
    type JsValue = Option<Buffer>;

    fn compute(&mut self) -> Result<Self::Output> {
        plan_move_journal::read_installed(&self.0).map_err(journal_error)
    }

    fn resolve(&mut self, _env: Env, bytes: Self::Output) -> Result<Self::JsValue> {
        Ok(bytes.map(Buffer::from))
    }
}

#[napi]
pub fn office_plan_recovery_receipt(
    file: String,
    id: Utf16String,
    action: String,
    record: Option<String>,
) -> Result<AsyncTask<RecoveryReceipt>> {
    let action = match action.as_str() {
        "pending" => Action::Pending,
        "confirm" => Action::Confirm,
        _ => return Err(Error::from_reason("Invalid plan recovery receipt action")),
    };
    Ok(AsyncTask::new(RecoveryReceipt {
        file: file.into(),
        id: id.to_vec(),
        action: Some(action),
        record,
    }))
}

pub struct RecoveryReceipt {
    file: PathBuf,
    id: Vec<u16>,
    action: Option<Action>,
    record: Option<String>,
}

impl Task for RecoveryReceipt {
    type Output = bool;
    type JsValue = bool;

    fn compute(&mut self) -> Result<bool> {
        let action = self
            .action
            .take()
            .ok_or_else(|| Error::from_reason("Plan recovery receipt already requested"))?;
        plan_recovery_receipts::apply(
            &self.file,
            std::mem::take(&mut self.id),
            action,
            self.record.as_deref(),
        )
        .map_err(|error| Error::from_reason(error.to_string()))
    }

    fn resolve(&mut self, _env: Env, verified: bool) -> Result<bool> {
        Ok(verified)
    }
}
