mod driver;

use napi::bindgen_prelude::{Utf16String, spawn};
use napi_derive::napi;
use reverie_core::token_maintenance::{Mode, TokenMaintenance};
use std::sync::{Arc, Mutex};
use tokio::task::JoinHandle;

pub(super) use driver::{Completed, Dispatch};
pub use driver::{OfficeMaintenanceOutcome, OfficeMaintenanceTurn};
use driver::{State, lock, run};

#[napi]
pub struct OfficeTokenMaintenance {
    state: State,
    task: Option<JoinHandle<()>>,
}

#[napi(object, object_from_js = false)]
pub struct OfficeMaintenanceSettings {
    pub threshold: f64,
    pub enabled: bool,
    pub running: bool,
}

impl OfficeTokenMaintenance {
    pub(super) fn snapshot(&self, mode: OfficeMaintenanceMode) -> OfficeMaintenanceSettings {
        let mode = mode.into();
        let state = lock(&self.state);
        let settings = state.settings(mode);
        OfficeMaintenanceSettings {
            threshold: settings.threshold,
            enabled: settings.enabled,
            running: state.running(mode),
        }
    }
}

#[napi(string_enum = "lowercase")]
pub enum OfficeMaintenanceMode {
    Compact,
    Clear,
}

impl From<OfficeMaintenanceMode> for Mode {
    fn from(mode: OfficeMaintenanceMode) -> Self {
        match mode {
            OfficeMaintenanceMode::Compact => Self::Compact,
            OfficeMaintenanceMode::Clear => Self::Clear,
        }
    }
}

impl From<Mode> for OfficeMaintenanceMode {
    fn from(mode: Mode) -> Self {
        match mode {
            Mode::Compact => Self::Compact,
            Mode::Clear => Self::Clear,
        }
    }
}

#[napi]
impl OfficeTokenMaintenance {
    #[napi(constructor)]
    pub fn new(compact: Option<f64>, clear: Option<f64>) -> Self {
        Self {
            state: Arc::new(Mutex::new(TokenMaintenance::new(compact, clear))),
            task: None,
        }
    }

    #[napi(getter)]
    pub fn prompt(&self) -> Utf16String {
        lock(&self.state).prompt().to_vec().into()
    }

    #[napi]
    pub fn configure(
        &mut self,
        mode: OfficeMaintenanceMode,
        enabled: bool,
        threshold: Option<f64>,
        prompt: Option<Utf16String>,
    ) -> bool {
        lock(&self.state).configure(
            mode.into(),
            enabled,
            threshold,
            prompt.map(|text| text.to_vec()),
        )
    }

    #[napi]
    pub fn start(
        &mut self,
        tokens: f64,
        dispatch: Dispatch,
        completed: Completed,
    ) -> Option<OfficeMaintenanceMode> {
        let trigger = lock(&self.state).admit(tokens)?;
        let mode = trigger.mode.into();
        self.task = Some(spawn(run(
            Arc::clone(&self.state),
            trigger,
            tokens,
            dispatch,
            completed,
        )));
        Some(mode)
    }

    #[napi]
    pub fn cooling(&self, generation: u32) -> bool {
        lock(&self.state).is_cooling(generation)
    }

    #[napi]
    pub fn cancel(&mut self) {
        lock(&self.state).cancel();
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl Drop for OfficeTokenMaintenance {
    fn drop(&mut self) {
        self.cancel();
    }
}
