//! Sync and off-thread transports of the same checked native state writer.
use napi::{
    Env, Task,
    bindgen_prelude::{AsyncTask, Function, Utf16String},
};
use napi_derive::napi;
use reverie_store::{
    StoreError,
    main_state::{self, SaveKind, SessionFragments, SessionRetirement, StaleSession, tab_layout},
};
use serde_json::value::RawValue;
use std::path::{Path, PathBuf};

#[napi(object, object_from_js = false)]
pub struct OfficeStaleSession {
    pub id: Utf16String,
    pub name: Option<Utf16String>,
    pub owner: Option<Utf16String>,
}

impl From<StaleSession> for OfficeStaleSession {
    fn from(row: StaleSession) -> Self {
        Self {
            id: row.id.into(),
            name: row.name.map(Into::into),
            owner: row.owner.map(Into::into),
        }
    }
}

#[napi(object)]
pub struct OfficeTabLayoutLimits {
    pub groups: u32,
    pub name_units: u32,
    pub refs: u32,
}

#[napi]
pub fn office_tab_layout_limits() -> OfficeTabLayoutLimits {
    OfficeTabLayoutLimits {
        groups: tab_layout::MAX_GROUPS,
        name_units: tab_layout::MAX_NAME_UNITS,
        refs: tab_layout::MAX_REFS,
    }
}

#[napi]
pub fn office_validate_tab_layout(json: String, repair_duplicates: bool) -> napi::Result<String> {
    tab_layout::validate(&json, repair_duplicates).map_err(napi::Error::from_reason)
}

#[napi]
#[derive(Default)]
pub struct OfficeStateSessions(SessionFragments);

#[napi]
impl OfficeStateSessions {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn set(&mut self, id: Utf16String, json: String) -> napi::Result<()> {
        self.0
            .set(id.to_vec(), json)
            .map_err(|error| napi::Error::from_reason(error.to_string()))
    }

    #[napi]
    pub fn set_from_owner(
        &mut self,
        id: Utf16String,
        owner: Option<Utf16String>,
        snapshot: String,
        supplied: Vec<String>,
    ) -> napi::Result<()> {
        let owner = owner.map(|owner| owner.to_vec());
        self.0
            .set_from_owner(id.to_vec(), owner.as_deref(), snapshot, &supplied)
            .map_err(napi::Error::from_reason)
    }

    #[napi]
    pub fn delete(&mut self, id: Utf16String) {
        self.0.remove(&id);
    }

    #[napi]
    pub fn retire(&mut self, id: Utf16String) -> napi::Result<&'static str> {
        self.0
            .retire(&id)
            .map_err(napi::Error::from_reason)
            .map(|result| match result {
                SessionRetirement::Absent => "absent",
                SessionRetirement::Preserved => "preserved",
                SessionRetirement::Removed => "removed",
            })
    }

    #[napi]
    pub fn stale(&self, excluded: Vec<Utf16String>) -> Vec<OfficeStaleSession> {
        let ids = excluded.into_iter().map(|id| id.to_vec()).collect();
        self.0.stale(&ids).into_iter().map(Into::into).collect()
    }

    #[napi]
    pub fn remove_stale(&mut self, ids: Vec<Utf16String>) -> Vec<OfficeStaleSession> {
        let ids: Vec<_> = ids.into_iter().map(|id| id.to_vec()).collect();
        self.0
            .remove_stale(&ids)
            .into_iter()
            .map(Into::into)
            .collect()
    }

    #[napi]
    pub fn get(&self, id: Utf16String) -> Option<String> {
        self.0.get(&id).map(str::to_owned)
    }

    #[napi]
    pub fn sessions_json(&self) -> String {
        self.0.sessions_json()
    }

    #[napi]
    pub fn snapshot(&self, metadata: String) -> napi::Result<String> {
        let metadata = RawValue::from_string(metadata)
            .map_err(|error| napi::Error::from_reason(error.to_string()))?;
        self.0
            .snapshot(&metadata)
            .ok_or_else(|| napi::Error::from_reason("Main state assembly is incomplete"))
    }
}

#[napi(object)]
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
    expected: Option<String>,
    guard: Option<Function<'_, (), bool>>,
) -> Option<OfficeMainStateProblem> {
    let kind = if guard.is_some() {
        SaveKind::Acknowledged
    } else {
        SaveKind::Regular
    };
    main_state::publish(
        Path::new(&path),
        expected.as_deref().map(str::as_bytes),
        json.as_bytes(),
        kind,
        || guard.is_none_or(|guard| guard.call(()).unwrap_or(false)),
    )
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
    expected: Option<String>,
) -> AsyncTask<SaveState> {
    AsyncTask::new(SaveState {
        path: PathBuf::from(path),
        json,
        expected,
    })
}

pub struct SaveState {
    path: PathBuf,
    json: String,
    expected: Option<String>,
}

impl Task for SaveState {
    type Output = Option<OfficeMainStateProblem>;
    type JsValue = Option<OfficeMainStateProblem>;

    fn compute(&mut self) -> napi::Result<Self::Output> {
        Ok(main_state::publish(
            &self.path,
            self.expected.as_deref().map(str::as_bytes),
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
