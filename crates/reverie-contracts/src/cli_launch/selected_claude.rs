//! Defaults for the selected local Claude profile.
use crate::js_json::{self, Object, Value};
use std::fmt;

pub const CONFIG: &str = ".claude.json";
pub const SETTINGS: &str = "settings.json";

#[derive(Debug)]
pub enum InvalidProfile {
    Document(&'static str),
    Projects,
    Project,
}

impl fmt::Display for InvalidProfile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Document(file) => write!(formatter, "Selected Claude account {file} is unreadable or malformed. Repair that account's configuration before starting the expert."),
            Self::Projects => formatter.write_str("Selected Claude account projects configuration is malformed. Repair it before starting the expert."),
            Self::Project => formatter.write_str("Selected Claude account workspace configuration is malformed. Repair it before starting the expert."),
        }
    }
}

pub struct ProfileEdits {
    pub config: Option<String>,
    pub settings: Option<String>,
}

pub fn prepare(
    config: Option<&str>,
    settings: Option<&str>,
    working_dir: &[u16],
    bypass_already_selected: bool,
) -> Result<ProfileEdits, InvalidProfile> {
    let mut config = document(config, CONFIG)?;
    let mut settings = document(settings, SETTINGS)?;
    let original_config = config.clone();
    let original_settings = settings.clone();
    fill_config(&mut config, working_dir)?;
    if bypass_already_selected {
        fill(
            &mut settings,
            "skipDangerousModePermissionPrompt",
            Value::Bool(true),
        );
    }
    Ok(ProfileEdits {
        config: changed(config, &original_config),
        settings: changed(settings, &original_settings),
    })
}

fn fill_config(config: &mut Object, working_dir: &[u16]) -> Result<(), InvalidProfile> {
    let mut projects = object_or_empty(config.get("projects"), InvalidProfile::Projects)?;
    let mut project = object_or_empty(projects.get_units(working_dir), InvalidProfile::Project)?;
    fill(&mut project, "hasTrustDialogAccepted", Value::Bool(true));
    fill(
        &mut project,
        "hasCompletedProjectOnboarding",
        Value::Bool(true),
    );
    fill(
        &mut project,
        "projectOnboardingSeenCount",
        Value::Number(1.0),
    );
    projects.insert(working_dir.to_vec(), Value::Object(project));
    fill(config, "hasCompletedOnboarding", Value::Bool(true));
    fill(
        config,
        "theme",
        Value::String("dark".encode_utf16().collect()),
    );
    config.set("projects", Value::Object(projects));
    Ok(())
}

fn fill(object: &mut Object, key: &str, value: Value) {
    if object.get(key).is_none() {
        object.set(key, value);
    }
}

fn object_or_empty(value: Option<&Value>, error: InvalidProfile) -> Result<Object, InvalidProfile> {
    match value {
        None => Ok(Object::default()),
        Some(Value::Object(object)) => Ok(object.clone()),
        Some(_) => Err(error),
    }
}

fn document(wire: Option<&str>, name: &'static str) -> Result<Object, InvalidProfile> {
    let Some(wire) = wire else {
        return Ok(Object::default());
    };
    let Ok(Value::Object(object)) = js_json::parse(wire, 128) else {
        return Err(InvalidProfile::Document(name));
    };
    Ok(object)
}

fn changed(object: Object, original: &Object) -> Option<String> {
    if &object == original {
        return None;
    }
    let mut wire = String::new();
    js_json::stringify_indented(&Value::Object(object), &mut wire);
    wire.push('\n');
    Some(wire)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_explicit_choices_unknown_fields_and_other_projects() {
        let workspace = "/workspace".encode_utf16().collect::<Vec<_>>();
        let config = r#"{"theme":"light","hasCompletedOnboarding":false,"unknown":{"keep":true},"projects":{"/elsewhere":{},"/workspace":{"hasTrustDialogAccepted":false}}}"#;
        let settings = r#"{"skipDangerousModePermissionPrompt":false}"#;
        let result = prepare(Some(config), Some(settings), &workspace, true).unwrap();
        let expected = r#"{"theme":"light","hasCompletedOnboarding":false,"unknown":{"keep":true},"projects":{"/elsewhere":{},"/workspace":{"hasTrustDialogAccepted":false,"hasCompletedProjectOnboarding":true,"projectOnboardingSeenCount":1}}}"#;
        assert_eq!(
            js_json::parse(result.config.as_deref().unwrap(), 128).unwrap(),
            js_json::parse(expected, 128).unwrap()
        );
        assert!(result.settings.is_none());
    }

    #[test]
    fn returns_no_settings_update_for_an_ordinary_launch_and_rejects_malformed_documents() {
        let workspace = "/case".encode_utf16().collect::<Vec<_>>();
        assert!(
            prepare(None, None, &workspace, false)
                .unwrap()
                .settings
                .is_none()
        );
        assert!(matches!(
            prepare(None, Some("[]"), &workspace, true),
            Err(InvalidProfile::Document(SETTINGS))
        ));
        assert!(matches!(
            prepare(
                Some(r#"{"projects":{"/case":[]}}"#),
                None,
                &workspace,
                false
            ),
            Err(InvalidProfile::Project)
        ));
    }
}
