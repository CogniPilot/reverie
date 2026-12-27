//! Decode the console's retained records and return the native restore configuration.
use super::{
    limit_resume::OfficeResumeSchedule,
    session_environment::{OfficeEnvEntry, OfficeSessionEnvironment, entries},
    session_identity::OfficeSessionSource,
    session_runtime::OfficeSessionRuntime,
    session_tab::OfficeSessionTab,
    session_terminal::OfficeSessionTerminal,
    session_usage::describe_restore_error,
    token_maintenance::OfficeMaintenanceMode,
};
use napi::{Error, Result, bindgen_prelude::ClassInstance};
use napi_derive::napi;
use reverie_application::office_sessions::settings_restore::SettingsRestore;
use reverie_contracts::js_json::{Object, Value, parse, stringify};
use reverie_core::session_terminal::RestoreTarget;
use reverie_store::office_sessions::restore;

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
pub struct OfficeSettingsRestore(SettingsRestore);

#[napi]
impl OfficeSettingsRestore {
    #[napi(constructor)]
    pub fn new(
        saved: String,
        target: OfficeRestoreTarget,
        tab: ClassInstance<'_, OfficeSessionTab>,
        source: &OfficeSessionSource,
        runtime: ClassInstance<'_, OfficeSessionRuntime>,
        terminal: &OfficeSessionTerminal,
        environment: &OfficeSessionEnvironment,
    ) -> Result<Self> {
        let target = match target {
            OfficeRestoreTarget::SurvivingPane => RestoreTarget::SurvivingPane,
            OfficeRestoreTarget::Launch => RestoreTarget::Launch,
        };
        SettingsRestore::new(
            &record(&saved)?,
            target,
            &source.shared(),
            tab.shared(),
            runtime.shared(),
            &terminal.terminal,
            environment.state(),
        )
        .map(Self)
        .map_err(Error::from_reason)
    }

    #[napi]
    pub fn current(
        &self,
        terminal: &OfficeSessionTerminal,
        environment: &OfficeSessionEnvironment,
    ) -> bool {
        self.0.current(&terminal.terminal, environment.state())
    }

    #[napi]
    pub fn prepare(
        &mut self,
        terminal: &OfficeSessionTerminal,
        environment: &OfficeSessionEnvironment,
    ) -> Result<Option<String>> {
        match self.0.prepare(&terminal.terminal, environment.state()) {
            Some(restore::RestorePreparation::Ready) => Ok(None),
            Some(restore::RestorePreparation::RebuildModel(json)) => Ok(Some(json)),
            None => Err(Error::from_reason(
                "Session restore preparation was already taken or revoked",
            )),
        }
    }

    #[napi]
    pub fn confirm_model(
        &mut self,
        terminal: &OfficeSessionTerminal,
        environment: &mut OfficeSessionEnvironment,
        assign: Vec<OfficeEnvEntry>,
    ) -> bool {
        self.0
            .confirm_model(&terminal.terminal, environment.state_mut(), entries(assign))
    }

    #[napi]
    pub fn complete(
        &mut self,
        now: f64,
        terminal: &mut OfficeSessionTerminal,
    ) -> Option<OfficeRestoredAutomation> {
        let completion = self.0.complete(&terminal.terminal, now)?;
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
    let mut wire = String::new();
    stringify(&Value::Object(config), &mut wire);
    wire
}
