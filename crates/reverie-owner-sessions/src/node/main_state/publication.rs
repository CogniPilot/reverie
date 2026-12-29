//! Sync and off-thread transports of the same checked native state writer.

use napi::{
    Env, Task,
    bindgen_prelude::{AsyncTask, Buffer, Function},
};
use napi_derive::napi;
use reverie_store::{
    StoreError, StoreFault,
    main_state::{self, MainStatePublication, SaveKind},
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

#[napi]
pub struct OfficeMainStatePublication(MainStatePublication);

#[napi]
impl OfficeMainStatePublication {
    #[napi(constructor)]
    pub fn new(path: String) -> Self {
        Self(MainStatePublication::new(PathBuf::from(path)))
    }

    #[napi]
    pub fn observe_initial(&mut self, bytes: Option<Buffer>) {
        self.0.observe_initial(bytes.as_deref());
    }

    #[napi]
    pub fn matches_observed(&self, bytes: Option<Buffer>) -> bool {
        self.0.matches_observed(bytes.as_deref())
    }

    #[napi]
    pub fn record_acknowledged(&mut self, json: String) -> bool {
        self.0.record_acknowledged(json)
    }

    #[napi]
    pub fn record_failure(&mut self, now_ms: f64) -> OfficeSaveRetry {
        let retry = self.0.record_failure(now_ms);
        OfficeSaveRetry {
            delay_ms: retry.delay_ms,
            opened: retry.opened,
        }
    }

    #[napi]
    pub fn retry_delay_ms(&self, now_ms: f64) -> f64 {
        self.0.retry_delay_ms(now_ms)
    }

    #[napi]
    pub fn reset_retry(&mut self) -> bool {
        self.0.reset_retry()
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeSaveRetry {
    pub delay_ms: u32,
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
    let expected = match publication.0.expected(path) {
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
    let expected = publication.0.expected(&path).map_err(Into::into);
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
