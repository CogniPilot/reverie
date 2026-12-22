use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::token_maintenance::{Mode, Next, TokenMaintenance};

#[napi]
pub struct OfficeTokenMaintenance(TokenMaintenance);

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

#[napi(object, object_from_js = false)]
pub struct OfficeMaintenanceTrigger {
    pub generation: u32,
    pub delay: u32,
}

#[napi(object, object_from_js = false)]
pub struct OfficeMaintenanceStep {
    pub delay: Option<u32>,
    pub command: Option<Utf16String>,
}

#[napi]
impl OfficeTokenMaintenance {
    #[napi(constructor)]
    pub fn new(compact: Option<f64>, clear: Option<f64>) -> Self {
        Self(TokenMaintenance::new(compact, clear))
    }

    #[napi]
    pub fn threshold(&self, mode: OfficeMaintenanceMode) -> f64 {
        self.0.settings(mode.into()).threshold
    }

    #[napi]
    pub fn enabled(&self, mode: OfficeMaintenanceMode) -> bool {
        self.0.settings(mode.into()).enabled
    }

    #[napi(getter)]
    pub fn prompt(&self) -> Utf16String {
        self.0.prompt().to_vec().into()
    }

    #[napi]
    pub fn running(&self, mode: OfficeMaintenanceMode) -> bool {
        self.0.running(mode.into())
    }

    #[napi]
    pub fn configure(
        &mut self,
        mode: OfficeMaintenanceMode,
        enabled: bool,
        threshold: Option<f64>,
        prompt: Option<Utf16String>,
    ) -> bool {
        self.0.configure(
            mode.into(),
            enabled,
            threshold,
            prompt.map(|text| text.to_vec()),
        )
    }

    #[napi]
    pub fn admit(
        &mut self,
        mode: OfficeMaintenanceMode,
        tokens: f64,
    ) -> Option<OfficeMaintenanceTrigger> {
        self.0
            .admit(mode.into(), tokens)
            .map(|plan| OfficeMaintenanceTrigger {
                generation: plan.generation,
                delay: plan.delay,
            })
    }

    #[napi]
    pub fn next(&mut self, generation: u32, working: bool) -> Option<OfficeMaintenanceStep> {
        self.0.next(generation, working).map(|step| match step {
            Next::Retry(delay) => OfficeMaintenanceStep {
                delay: Some(delay),
                command: None,
            },
            Next::Write(command) => OfficeMaintenanceStep {
                delay: None,
                command: Some(command.into()),
            },
        })
    }

    #[napi]
    pub fn cooldown(&mut self, generation: u32) -> Option<u32> {
        self.0.cooldown(generation)
    }

    #[napi]
    pub fn finish(&mut self, generation: u32) {
        self.0.finish(generation);
    }

    #[napi]
    pub fn cancel(&mut self) {
        self.0.cancel();
    }
}
