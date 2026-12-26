//! Temporary Node transport for the shared plan fallback store and observations.
use napi::{
    Env, Result, Task,
    bindgen_prelude::{AsyncTask, Utf16String},
};
use napi_derive::napi;
use reverie_contracts::plan_fallback_state::{FILE_NAME, State};
use reverie_core::plan_fallback::{MoneyObservations, MoneyScreen};
use reverie_store::plan_fallback::PlanFallbackStore;
use std::{path::PathBuf, sync::Arc};

#[napi]
pub fn office_empty_plan_fallback_state() -> String {
    State::default().state_json()
}

#[napi]
pub struct OfficePlanFallbackStore {
    store: Arc<PlanFallbackStore>,
}

#[napi]
impl OfficePlanFallbackStore {
    #[napi(constructor)]
    pub fn new(file: String) -> Result<Self> {
        let path = PathBuf::from(file);
        let root = path
            .parent()
            .filter(|_| path.file_name().is_some_and(|name| name == FILE_NAME))
            .ok_or_else(|| napi::Error::from_reason("Invalid plan fallback file"))?;
        Ok(Self {
            store: Arc::new(PlanFallbackStore::new(root.to_path_buf())),
        })
    }

    #[napi]
    pub fn load(&self) -> Option<String> {
        self.store.load().ok().map(|state| state.state_json())
    }

    #[napi]
    pub fn readable(&self) -> bool {
        self.store.readable()
    }

    #[napi]
    pub fn save(&self, wire: String) -> AsyncTask<SaveFallback> {
        AsyncTask::new(SaveFallback {
            store: self.store.clone(),
            wire,
        })
    }
}

pub struct SaveFallback {
    store: Arc<PlanFallbackStore>,
    wire: String,
}

impl Task for SaveFallback {
    type Output = ();
    type JsValue = ();

    fn compute(&mut self) -> Result<()> {
        self.store
            .save(&self.wire)
            .map_err(|error| napi::Error::from_reason(error.to_string()))
    }

    fn resolve(&mut self, _: Env, (): ()) -> Result<()> {
        Ok(())
    }
}

#[napi]
#[derive(Default)]
pub struct OfficePlanMoney(MoneyObservations);

#[napi]
impl OfficePlanMoney {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn note(
        &mut self,
        account: Utf16String,
        signal: String,
        now: f64,
        extra_usage_at: Option<f64>,
    ) -> Option<f64> {
        let screen = match signal.as_str() {
            "limit" => MoneyScreen::Limit,
            "extra-usage" => MoneyScreen::ExtraUsage,
            _ => return None,
        };
        self.0.note(account.to_vec(), screen, now, extra_usage_at)
    }

    #[napi]
    pub fn limit_at(&self, account: Utf16String) -> Option<f64> {
        self.0.limit_at(&account)
    }
}
