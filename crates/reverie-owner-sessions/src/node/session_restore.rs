//! Decode the console's retained records and return the native restore configuration.
use super::{
    limit_resume::OfficeResumeSchedule,
    session_environment::{OfficeEnvEntry, OfficeEnvironmentLaunchCheck, OfficeSessionEnvironment},
    session_runtime::{
        OfficeSessionRuntime,
        launch::{decode_local_model, replace_custom_model},
    },
    session_tab::OfficeSessionTab,
    session_terminal::OfficeSessionTerminal,
    session_usage::{OfficeSessionUsage, describe_restore_error},
    token_maintenance::OfficeMaintenanceMode,
};
use napi::{
    Error, Result,
    bindgen_prelude::{ClassInstance, Utf16String},
};
use napi_derive::napi;
use reverie_contracts::js_json::{Object, Value, parse, stringify};
use reverie_core::{
    session_tab::SessionTab,
    session_terminal::{
        RestoreTarget, RestoreTransport,
        runtime::{
            Runtime, RuntimeGeneration,
            launch::{CustomModelRevision, source::LocalModel},
        },
    },
    session_usage::SessionUsage,
};
use reverie_store::office_sessions::restore;
use std::{cell::RefCell, rc::Rc};

#[napi]
pub fn office_boot_session_config(
    mux: String,
    saved: String,
    nested_resume: bool,
) -> Result<Option<String>> {
    Ok(restore::surviving_pane(&record(&mux)?, &record(&saved)?, nested_resume).map(encode))
}

#[napi]
pub fn office_reboot_session_config(saved: String) -> Result<String> {
    Ok(encode(restore::reboot(&record(&saved)?)))
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeRestoreTarget {
    SurvivingPane,
    Launch,
}

#[napi(object, object_from_js = false)]
pub struct OfficeRestoreThresholdWarning {
    pub mode: OfficeMaintenanceMode,
    pub threshold: f64,
}

#[napi(object, object_from_js = false)]
pub struct OfficeRestoredAutomation {
    pub threshold_warnings: Vec<OfficeRestoreThresholdWarning>,
    pub resume: Option<OfficeResumeSchedule>,
    pub usage_warning: Option<String>,
}

#[napi]
pub struct OfficeSessionRestore {
    effects: restore::RestoreEffects,
    tab: Rc<RefCell<SessionTab>>,
    usage: Rc<RefCell<SessionUsage>>,
    runtime: Rc<RefCell<Runtime>>,
    generation: RuntimeGeneration,
    transport: RestoreTransport,
    custom_model_revision: CustomModelRevision,
    environment: OfficeEnvironmentLaunchCheck,
    preparation: Option<RestorePreparation>,
}

struct RestorePreparation {
    custom_model: Option<LocalModel>,
}

#[napi]
impl OfficeSessionRestore {
    #[napi(constructor)]
    pub fn new(
        saved: String,
        target: OfficeRestoreTarget,
        tab: ClassInstance<'_, OfficeSessionTab>,
        usage: ClassInstance<'_, OfficeSessionUsage>,
        runtime: ClassInstance<'_, OfficeSessionRuntime>,
        terminal: &OfficeSessionTerminal,
        environment: &OfficeSessionEnvironment,
    ) -> Result<Self> {
        let runtime = runtime.shared();
        let generation = runtime.borrow().generation();
        let custom_model_revision = runtime.borrow().launch().custom_model_revision();
        let target = match target {
            OfficeRestoreTarget::SurvivingPane => RestoreTarget::SurvivingPane,
            OfficeRestoreTarget::Launch => RestoreTarget::Launch,
        };
        Ok(Self {
            effects: restore::RestoreEffects::new(
                &record(&saved)?,
                matches!(target, RestoreTarget::SurvivingPane),
            ),
            tab: tab.shared(),
            usage: usage.shared(),
            runtime,
            generation,
            transport: terminal.terminal.restore_transport(target),
            custom_model_revision,
            environment: environment.capture_launch(restore_environment_recipe()),
            preparation: None,
        })
    }

    #[napi]
    pub fn current(
        &self,
        terminal: &OfficeSessionTerminal,
        environment: &OfficeSessionEnvironment,
    ) -> bool {
        let requires_model_environment = self
            .preparation
            .as_ref()
            .is_some_and(|prepared| prepared.custom_model.is_some());
        self.binding_current(terminal)
            && (!requires_model_environment
                || environment.launch_current(&self.environment, restore_environment_recipe()))
    }

    #[napi]
    pub fn take_preparation(&mut self, terminal: &OfficeSessionTerminal) -> Result<Option<String>> {
        if !self.binding_current(terminal) {
            return Ok(None);
        }
        let Some(effects) = self.effects.take_preparation() else {
            return Ok(None);
        };
        let custom_model = effects
            .get("customModel")
            .map(|value| decode_local_model(encode_value(value)))
            .transpose()?;
        self.preparation = Some(RestorePreparation { custom_model });
        Ok(Some(encode(effects)))
    }

    #[napi]
    pub fn confirm_preparation(
        &mut self,
        terminal: &OfficeSessionTerminal,
        environment: &mut OfficeSessionEnvironment,
        assign: Vec<OfficeEnvEntry>,
    ) -> bool {
        if self.preparation.is_none() || !self.current(terminal, environment) {
            return false;
        }
        let mut runtime = self.runtime.borrow_mut();
        if !self
            .effects
            .confirm_preparation(&mut self.tab.borrow_mut(), &mut runtime)
        {
            return false;
        }
        if let Some(model) = self
            .preparation
            .take()
            .and_then(|prepared| prepared.custom_model)
        {
            replace_custom_model(&mut runtime, environment, Some(model), assign);
            self.custom_model_revision = runtime.launch().custom_model_revision();
        }
        true
    }

    #[napi]
    pub fn complete(
        &mut self,
        now: f64,
        terminal: &mut OfficeSessionTerminal,
    ) -> Option<OfficeRestoredAutomation> {
        if !self.binding_current(terminal)
            || !terminal.terminal.restore_transport_ready(&self.transport)
        {
            return None;
        }
        let completion = self.effects.complete(
            &mut self.tab.borrow_mut(),
            &mut self.usage.borrow_mut(),
            now,
        )?;
        let threshold_warnings = completion
            .automation
            .maintenance
            .into_iter()
            .filter_map(|rule| configure_maintenance(terminal, rule))
            .collect();
        let resume = completion
            .automation
            .resume
            .and_then(|settings| terminal.restore_resume(true, settings.scheduled_at, now));
        Some(OfficeRestoredAutomation {
            threshold_warnings,
            resume,
            usage_warning: completion
                .usage_rejection
                .map(|(saved, error)| describe_restore_error(saved, error)),
        })
    }
}

impl OfficeSessionRestore {
    fn binding_current(&self, terminal: &OfficeSessionTerminal) -> bool {
        let runtime = self.runtime.borrow();
        terminal.terminal.restore_transport_current(&self.transport)
            && runtime.generation_current(&self.generation)
            && runtime
                .launch()
                .custom_model_current(&self.custom_model_revision)
    }
}

fn restore_environment_recipe() -> Utf16String {
    "saved-custom-model"
        .encode_utf16()
        .collect::<Vec<_>>()
        .into()
}

fn configure_maintenance(
    terminal: &mut OfficeSessionTerminal,
    rule: restore::RestoredMaintenance,
) -> Option<OfficeRestoreThresholdWarning> {
    let accepted = terminal.configure_maintenance(
        rule.mode.into(),
        rule.enabled,
        rule.threshold,
        rule.prompt.map(Into::into),
    );
    if accepted {
        return None;
    }
    Some(OfficeRestoreThresholdWarning {
        mode: rule.mode.into(),
        threshold: rule.threshold?,
    })
}

fn record(wire: &str) -> Result<Object> {
    match parse(wire, 128) {
        Ok(Value::Object(record)) => Ok(record),
        _ => Err(Error::from_reason("Invalid saved session recovery record")),
    }
}

fn encode(config: Object) -> String {
    encode_value(&Value::Object(config))
}

fn encode_value(value: &Value) -> String {
    let mut wire = String::new();
    stringify(value, &mut wire);
    wire
}
