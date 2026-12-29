//! Sync and off-thread transports of the same checked native state writer.

use napi::{
    Env, Task,
    bindgen_prelude::{AsyncTask, Buffer, Either, Function},
};
use napi_derive::napi;
use reverie_store::{
    StoreError, StoreFault,
    main_state::{self, MainStatePublication, SaveDecision, SaveKind, SaveWake},
};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    sync::Arc,
};

// The publication guard can synchronously report a new edit. Borrow the
// writer only for individual transitions and release it before calling JS.
#[napi]
pub struct OfficeMainStatePublication(RefCell<MainStatePublication>);

#[napi]
impl OfficeMainStatePublication {
    #[napi(constructor)]
    pub fn new(path: String) -> Self {
        Self(RefCell::new(MainStatePublication::new(PathBuf::from(path))))
    }

    #[napi]
    pub fn observe_initial(&self, bytes: Option<Buffer>) {
        self.0.borrow_mut().observe_initial(bytes.as_deref());
    }

    #[napi]
    pub fn matches_observed(&self, bytes: Option<Buffer>) -> bool {
        self.0.borrow().matches_observed(bytes.as_deref())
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

#[napi(object, object_to_js = false)]
pub struct OfficeMainStateRecoveryRevision {
    pub before: Option<String>,
}

#[napi]
pub fn office_publish_main_state(
    path: String,
    json: String,
    publication: &OfficeMainStatePublication,
    guard: Option<Function<'_, (), bool>>,
    recovery: Option<OfficeMainStateRecoveryRevision>,
) -> Option<OfficeMainStateProblem> {
    let path = Path::new(&path);
    let expected = match publication.0.borrow().expected(path) {
        Ok(expected) => expected,
        Err(error) => return Some(error.into()),
    };
    let (kind, expected) = match (&guard, &recovery) {
        (None, None) => (SaveKind::Regular, expected.as_deref()),
        (Some(_), None) => (SaveKind::Acknowledged, expected.as_deref()),
        (Some(_), Some(recovery)) => (
            SaveKind::Acknowledged,
            recovery.before.as_deref().map(str::as_bytes),
        ),
        (None, Some(_)) => return Some(StoreError::Refused(StoreFault::Changed).into()),
    };
    main_state::publish(path, expected, json.as_bytes(), kind, || {
        guard.is_none_or(|guard| guard.call(()).unwrap_or(false))
    })
    .err()
    .map(Into::into)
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
    let path = PathBuf::from(path);
    let expected = publication.0.borrow().expected(&path).map_err(Into::into);
    AsyncTask::new(SaveState {
        path,
        json,
        expected,
    })
}

pub struct SaveState {
    path: PathBuf,
    json: String,
    expected: Result<Option<Arc<[u8]>>, OfficeMainStateProblem>,
}

impl Task for SaveState {
    type Output = Option<OfficeMainStateProblem>;
    type JsValue = Option<OfficeMainStateProblem>;

    fn compute(&mut self) -> napi::Result<Self::Output> {
        let expected = match &self.expected {
            Ok(expected) => expected.as_deref(),
            Err(problem) => return Ok(Some(problem.clone())),
        };
        Ok(main_state::publish(
            &self.path,
            expected,
            self.json.as_bytes(),
            SaveKind::Regular,
            || true,
        )
        .err()
        .map(Into::into))
    }

    fn resolve(&mut self, _env: Env, problem: Self::Output) -> napi::Result<Self::JsValue> {
        Ok(problem)
    }
}
