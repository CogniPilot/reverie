use napi::{Error, Result, bindgen_prelude::Utf16String};
use napi_derive::napi;
use reverie_contracts::cli_launch::{
    ConfigContent, LaunchProtocolAdmission, claude_preferences, config_environment,
    launch_model_override, legacy_parameters, merge_stock, render, render_direct_claude,
    render_direct_environment, render_fresh_claude, render_mux_pane_program, render_mux_startup,
    render_transcript_plan, sanitize_session_name, token_matches,
};

#[napi]
pub fn office_cli_config_content(
    configured: Option<Utf16String>,
    selected: Option<Utf16String>,
    allow_tools: bool,
    model: Option<Utf16String>,
) -> Result<Option<String>> {
    ConfigContent {
        configured: configured.as_deref(),
        selected: selected.as_deref(),
        allow_tools,
        model: model.as_deref(),
    }
    .render()
    .map_err(|_| Error::from_reason("CLI config must be a JSON object"))
}

#[napi]
pub fn office_cli_legacy_parameters(definition: String, raw: String) -> Result<String> {
    legacy_parameters(&definition, &raw).map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub fn office_cli_launch_model_options(
    model: Utf16String,
    field: Option<Utf16String>,
    saved: Option<String>,
) -> Result<String> {
    launch_model_override(field.as_deref(), saved.as_deref(), &model)
        .map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub fn office_cli_config_environment(
    definition: String,
    raw: String,
    mappings: String,
) -> Result<String> {
    config_environment(&definition, &raw, &mappings)
        .map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub struct OfficeLaunchProtocolAdmission(LaunchProtocolAdmission);

#[napi]
impl OfficeLaunchProtocolAdmission {
    #[napi(constructor)]
    pub fn new(protocol: Option<String>) -> Self {
        Self(LaunchProtocolAdmission::capture(protocol.as_deref()))
    }

    #[napi]
    pub fn check(&mut self, observation: Option<String>) -> bool {
        self.0.check(observation.as_deref())
    }
}

#[napi]
pub fn office_same_launch_protocol(first: String, second: String) -> bool {
    LaunchProtocolAdmission::capture(Some(&first)).check(Some(&second))
}

#[napi]
pub fn office_merge_cli_definition(stock: String, patch: String) -> Result<String> {
    merge_stock(&stock, &patch).map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub fn office_cli_launch_arguments(
    definition: String,
    values: String,
    engine: String,
    gates: Vec<Utf16String>,
    fresh_claude_conversation: Option<String>,
    resume_candidates: Option<Vec<Utf16String>>,
) -> Result<Utf16String> {
    let gates = gates.into_iter().map(|gate| gate.to_vec()).collect();
    let result = match fresh_claude_conversation {
        Some(id) => render_fresh_claude(&definition, &values, &engine, gates, &id),
        None => render(
            &definition,
            &values,
            &engine,
            gates,
            resume_candidates
                .unwrap_or_default()
                .into_iter()
                .map(|id| id.to_vec())
                .collect(),
        ),
    };
    result
        .map(Into::into)
        .map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub fn office_claude_launch_plan(plan: String) -> Result<Utf16String> {
    render_transcript_plan(&plan)
        .map(Into::into)
        .map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub fn office_cli_token_matches(pattern: String, token: Utf16String) -> bool {
    token_matches(&pattern, &token)
}

#[napi]
pub fn office_mux_startup_program(
    command: Utf16String,
    priority: Option<f64>,
    local: Option<String>,
) -> Result<Utf16String> {
    let local = local
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|_| Error::from_reason("Invalid local pane startup"))?;
    render_mux_startup(&command, priority, local)
        .map(Into::into)
        .map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub fn office_mux_pane_program(
    command: Utf16String,
    directory: Option<Utf16String>,
) -> Utf16String {
    render_mux_pane_program(&command, directory.as_deref()).into()
}

#[napi(object, object_from_js = false)]
pub struct OfficeClaudePreferences {
    pub effort_level: Option<String>,
    pub settings_json: Option<String>,
}

#[napi]
pub fn office_claude_preferences(
    effort: Option<String>,
    advisor: Option<String>,
    status_line: Option<Utf16String>,
    boxed: bool,
) -> Result<OfficeClaudePreferences> {
    claude_preferences(
        effort.as_deref(),
        advisor.as_deref(),
        status_line.as_deref(),
        boxed,
    )
    .map(|plan| OfficeClaudePreferences {
        effort_level: plan.effort_level,
        settings_json: plan.settings_json,
    })
    .map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub fn office_sanitize_cli_session_name(name: Utf16String) -> Option<Utf16String> {
    sanitize_session_name(&name).map(Into::into)
}

#[napi]
pub fn office_direct_claude_arguments(request: String) -> Result<Vec<Utf16String>> {
    render_direct_claude(&request)
        .map(|args| args.into_iter().map(Into::into).collect())
        .map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub fn office_direct_environment(inherited: String, launch: String) -> Result<String> {
    let launch = serde_json::from_str(&launch)
        .map_err(|_| Error::from_reason("Invalid direct terminal environment"))?;
    render_direct_environment(&inherited, launch)
        .map_err(|_| Error::from_reason("Invalid direct terminal environment"))
}
