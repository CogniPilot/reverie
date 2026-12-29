//! Sync and off-thread transports of the same checked native state writer.

use super::{OfficeStateSessions, OfficeTabLayouts, OfficeUsageHistory};
use napi::{
    Env, Task,
    bindgen_prelude::{AsyncTask, Either, Function, Utf16String},
};
use napi_derive::napi;
use reverie_store::{
    StoreError, StoreFault,
    main_state::{
        self, CheckedBase, DiskLaunch, MainStateImport, MainStatePublication, MainStateWrite,
        SaveDecision, SaveWake, StateOrigin, StoppedRevision,
    },
};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
};

// The publication guard can synchronously report a new edit. Borrow the
// writer only for individual transitions and release it before calling JS.
#[napi]
pub struct OfficeMainStatePublication(RefCell<MainStatePublication>);

#[napi]
pub struct OfficeStoppedRevision(StoppedRevision);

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
impl OfficeMainStatePublication {
    #[napi(constructor)]
    pub fn new(path: String) -> Self {
        Self(RefCell::new(MainStatePublication::new(PathBuf::from(path))))
    }

    #[napi]
    pub fn open(&self, defaults: String) -> napi::Result<OfficeMainStateImport> {
        self.0
            .borrow_mut()
            .open(&defaults)
            .map(Into::into)
            .map_err(import_error)
    }

    #[napi]
    pub fn prepare_directory(&self) -> napi::Result<Option<i32>> {
        match self.0.borrow().prepare_directory() {
            Ok(()) => Ok(None),
            Err(StoreError::Io { source, .. }) => source
                .raw_os_error()
                .map(Some)
                .ok_or_else(|| napi::Error::from_reason("State directory preparation failed")),
            Err(error) => Err(import_error(error)),
        }
    }

    #[napi]
    pub fn fresh(&self, defaults: String) -> napi::Result<OfficeMainStateImport> {
        MainStateImport::fresh(&defaults)
            .map(Into::into)
            .map_err(import_error)
    }

    #[napi]
    pub fn import_backup(
        &self,
        defaults: String,
        retained: &OfficeStateSessions,
    ) -> napi::Result<OfficeMainStateImport> {
        self.0
            .borrow_mut()
            .restore_backup(&defaults, &retained.1)
            .map(Into::into)
            .map_err(import_error)
    }

    #[napi]
    pub fn check_launch(&self, id: Utf16String, expected: Option<String>) -> napi::Result<()> {
        self.0
            .borrow()
            .check_launch(&id, DiskLaunch::Original(expected.as_deref()))
            .map_err(|_| napi::Error::from_reason("Unconfirmed original native intent file"))
    }

    #[napi]
    pub fn check_retired_launch(&self, id: Utf16String) -> napi::Result<()> {
        self.0
            .borrow()
            .check_launch(&id, DiskLaunch::Retired)
            .map_err(|_| napi::Error::from_reason("The current native intent file changed"))
    }

    #[napi]
    pub fn select_stopped_revision(
        &self,
        require_present: bool,
        previous: Option<&OfficeStoppedRevision>,
    ) -> napi::Result<OfficeStoppedRevision> {
        self.0
            .borrow()
            .select_stopped(previous.map(|proof| &proof.0), require_present)
            .map(OfficeStoppedRevision)
            .map_err(|_| napi::Error::from_reason("Original main writer revision changed"))
    }

    #[napi]
    pub fn check_stopped_revision(
        &self,
        revision: Option<&OfficeStoppedRevision>,
    ) -> napi::Result<()> {
        self.0
            .borrow()
            .check_stopped(revision.map(|proof| &proof.0))
            .map_err(|_| napi::Error::from_reason("The original stopped writer revision changed"))
    }

    #[napi]
    pub fn record_acknowledged(&self, json: String) -> bool {
        self.0.borrow_mut().record_acknowledged(json)
    }

    #[napi]
    pub fn record_failure(&self, now_ms: f64) -> OfficeSaveRetry {
        let retry = self.0.borrow_mut().record_failure(now_ms);
        OfficeSaveRetry {
            wake: retry.wake.into(),
            opened: retry.opened,
        }
    }

    #[napi]
    pub fn request_save(&self, now_ms: f64) -> Option<OfficeSaveWake> {
        self.0.borrow_mut().request_save(now_ms).map(Into::into)
    }

    #[napi]
    pub fn take_save(&self, now_ms: f64, timer: bool) -> Either<String, OfficeSaveWake> {
        match self.0.borrow_mut().take_save(now_ms, timer) {
            SaveDecision::Idle => Either::A("idle".into()),
            SaveDecision::Write => Either::A("write".into()),
            SaveDecision::Wait(wake) => Either::B(wake.into()),
        }
    }

    #[napi]
    pub fn stage_checked(&self) -> napi::Result<()> {
        self.0
            .borrow_mut()
            .stage_checked()
            .map_err(|e| napi::Error::from_reason(e.to_string()))
    }

    #[napi]
    pub fn seal_checked(&self) -> napi::Result<()> {
        self.0
            .borrow_mut()
            .seal_checked()
            .map_err(|e| napi::Error::from_reason(e.to_string()))
    }

    #[napi]
    pub fn decline_checked(&self, now_ms: f64) -> Option<OfficeSaveWake> {
        self.0.borrow_mut().decline_checked(now_ms).map(Into::into)
    }

    #[napi]
    pub fn cancel_saves(&self) {
        self.0.borrow_mut().cancel_saves();
    }

    #[napi]
    pub fn next_save(&self, now_ms: f64) -> Option<OfficeSaveWake> {
        self.0.borrow().next_save(now_ms).map(Into::into)
    }

    #[napi]
    pub fn reset_retry(&self, now_ms: f64) -> Option<OfficeSaveWake> {
        self.0.borrow_mut().reset_retry(now_ms).map(Into::into)
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeSaveRetry {
    pub wake: OfficeSaveWake,
    pub opened: bool,
}

#[napi(object, object_from_js = false)]
pub struct OfficeSaveWake {
    pub delay_ms: f64,
    pub retry: bool,
}

impl From<SaveWake> for OfficeSaveWake {
    fn from(wake: SaveWake) -> Self {
        Self {
            delay_ms: wake.delay_ms,
            retry: wake.retry,
        }
    }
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
    json: String,
    publication: &OfficeMainStatePublication,
    guard: Option<Function<'_, (), bool>>,
    recovery: Option<&OfficeStoppedRevision>,
) -> Option<OfficeMainStateProblem> {
    let write = match publication.0.borrow().prepare_write(Path::new(&path)) {
        Ok(write) => write,
        Err(error) => return Some(error.into()),
    };
    let result = match guard {
        Some(guard) => {
            let base = match &recovery {
                Some(old) => CheckedBase::Reconcile(&old.0),
                None => CheckedBase::Observed,
            };
            write.publish_checked(json.as_bytes(), base, || guard.call(()).unwrap_or(false))
        }
        None if recovery.is_none() => write.save(json.as_bytes()),
        None => Err(StoreError::Refused(StoreFault::Changed)),
    };
    result.err().map(Into::into)
}

#[napi]
pub fn office_confirm_main_state_revision(root: String, expected: String) -> napi::Result<bool> {
    main_state::confirm_revision(Path::new(&root), expected.as_bytes())
        .map_err(|error| napi::Error::from_reason(error.to_string()))
}

#[napi]
pub fn office_save_main_state(
    path: String,
    json: String,
    publication: &OfficeMainStatePublication,
) -> AsyncTask<SaveState> {
    let write = publication
        .0
        .borrow()
        .prepare_write(Path::new(&path))
        .map_err(Into::into);
    AsyncTask::new(SaveState { write, json })
}

pub struct SaveState {
    write: Result<MainStateWrite, OfficeMainStateProblem>,
    json: String,
}

impl Task for SaveState {
    type Output = Option<OfficeMainStateProblem>;
    type JsValue = Option<OfficeMainStateProblem>;

    fn compute(&mut self) -> napi::Result<Self::Output> {
        Ok(match &self.write {
            Ok(write) => write.save(self.json.as_bytes()).err().map(Into::into),
            Err(problem) => Some(problem.clone()),
        })
    }

    fn resolve(&mut self, _env: Env, problem: Self::Output) -> napi::Result<Self::JsValue> {
        Ok(problem)
    }
}
