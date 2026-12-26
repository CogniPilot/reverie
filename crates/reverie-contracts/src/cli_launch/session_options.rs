//! Project the original saved provider recipe for a single launch.
use super::{InvalidLaunch, legacy_config::set_launch_model};
use crate::js_json::{self, Object, Value};
use reverie_core::session_terminal::runtime::launch::{
    LaunchSettings, LaunchText, source::LocalModel,
};

pub fn project_session_launch_options(
    settings: &LaunchSettings,
    use_custom_model: bool,
    field: Option<&[u16]>,
) -> Result<String, InvalidLaunch> {
    let mut options = saved_options(settings)?;
    if let Some(model) = settings
        .custom_model()
        .filter(|_| use_custom_model)
        .and_then(LocalModel::launch_model)
    {
        set_launch_model(&mut options, field, model);
    }
    let mut json = String::new();
    js_json::stringify(&Value::Object(options), &mut json);
    Ok(json)
}

fn saved_options(settings: &LaunchSettings) -> Result<Object, InvalidLaunch> {
    let mut options = Object::default();
    for (field, name) in [
        (LaunchText::Model, "model"),
        (LaunchText::ClaudeMode, "claudeMode"),
        (LaunchText::AllowedTools, "allowedTools"),
        (LaunchText::Effort, "effort"),
        (LaunchText::AdvisorModel, "advisorModel"),
    ] {
        if let Some(text) = settings.text(field) {
            options.set(name, Value::String(text.to_vec()));
        }
    }
    for name in [
        "openCodeConfig",
        "codexConfig",
        "geminiConfig",
        "antigravityConfig",
        "piConfig",
        "grokConfig",
        "deepSeekConfig",
        "ompConfig",
    ] {
        let field = name.encode_utf16().collect::<Vec<_>>();
        if let Some(json) = settings.provider(&field) {
            let value = js_json::parse_unique(json, 128).map_err(|_| InvalidLaunch)?;
            options.insert(field, value);
        }
    }
    Ok(options)
}
