//! Plan binding facts from the primary owner's durable session snapshot.
use crate::{
    chat_database::office_rooms::{plan_coordinators, role_plan_grant},
    cli_registry,
    error::Result,
    main_state,
    owner_account::office_identity::employee_plan_grant,
};
use reverie_contracts::{
    js_json::{Object, Value},
    subscription_profiles_v1::{JsString, PlanSelection, Provider},
};
use std::path::Path;

pub struct SavedSession {
    pub id: String,
    pub name: String,
    pub mode: String,
    pub status: String,
    pub selection: PlanSelection,
}

/// Fresh server-level plan grants for a previously admitted, current employee.
pub fn worker_may_view_all(root: &Path, employee: &str, session: &str) -> bool {
    employee_plan_grant(root, employee, session).unwrap_or(false)
        || plan_coordinators(root).is_ok_and(|ids| ids.contains(session))
        || role_plan_grant(root, employee).unwrap_or(false)
}

pub fn primary_sessions(root: &Path) -> Result<Vec<SavedSession>> {
    let Some(sessions) = main_state::sessions(root)? else {
        return Ok(Vec::new());
    };
    let overrides = cli_registry::overrides(root)?;
    Ok(sessions
        .into_entries()
        .into_iter()
        .filter_map(|(id, saved)| primary_session(&id, &saved, overrides.as_ref()))
        .collect())
}

fn primary_session(id: &[u16], value: &Value, overrides: Option<&Object>) -> Option<SavedSession> {
    let saved = object(Some(value))?;
    if !matches!(saved.get("owner"), None | Some(Value::Null)) {
        return None;
    }
    let id = String::from_utf16(id).ok()?;
    let mode = match saved.get("mode") {
        None | Some(Value::Null) => Some("claude".to_owned()),
        value => display_text(value),
    };
    let selection = session_selection(
        saved,
        object(saved.get("__envOverrides")),
        mode.as_deref()
            .and_then(|mode| default_provider(mode, overrides)),
    );
    Some(SavedSession {
        name: display_text(saved.get("name")).unwrap_or_else(|| id.clone()),
        mode: mode.unwrap_or_default(),
        status: display_text(saved.get("status")).unwrap_or_else(|| "stopped".into()),
        id,
        selection,
    })
}

fn display_text(value: Option<&Value>) -> Option<String> {
    let Some(Value::String(units)) = value else {
        return None;
    };
    Some(String::from_utf16_lossy(units))
}

fn default_provider(mode: &str, overrides: Option<&Object>) -> Option<Provider> {
    let relocation = overrides
        .and_then(|entries| object(entries.get(mode)))
        .and_then(|entry| object(entry.get("capabilities")))
        .and_then(|caps| object(caps.get("mcpConfig")))
        .and_then(|config| object(config.get("relocation")))
        .and_then(|location| text(location.get("envVar")));
    if let Some(name) = relocation {
        return Provider::for_native_relocation(&String::from_utf16(name.units()).ok()?);
    }
    match mode {
        "claude" => Some(Provider::Anthropic),
        "codex" => Some(Provider::Openai),
        _ => None,
    }
}

pub(crate) fn session_selection(
    saved: &Object,
    env: Option<&Object>,
    native_provider: Option<Provider>,
) -> PlanSelection {
    PlanSelection {
        profile_id: object(saved.get("subscriptionProfile"))
            .and_then(|profile| text(profile.get("id"))),
        claude_config_dir: env.and_then(|env| text(env.get("CLAUDE_CONFIG_DIR"))),
        codex_home: env.and_then(|env| text(env.get("CODEX_HOME"))),
        native_provider,
    }
}

pub(crate) fn object(value: Option<&Value>) -> Option<&Object> {
    let Some(Value::Object(value)) = value else {
        return None;
    };
    Some(value)
}

fn text(value: Option<&Value>) -> Option<JsString> {
    let Some(Value::String(value)) = value else {
        return None;
    };
    Some(value.clone().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker_storage::instruction_temporary_name;
    use serde_json::json;
    use std::{
        fs::{self, DirBuilder, OpenOptions},
        io::Write,
        os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    };

    #[test]
    fn quota_visibility_uses_installed_permissions_and_never_an_employee_title() {
        let root = std::env::temp_dir().join(instruction_temporary_name().unwrap());
        DirBuilder::new().mode(0o700).create(&root).unwrap();
        let write = |name: &str, value: serde_json::Value| {
            let mut file = OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .mode(0o600)
                .open(root.join(name))
                .unwrap();
            writeln!(file, "{value}").unwrap();
        };
        let company = |permissions| {
            json!({"employees":[
                {"id":"e1","name":"Ada","position":"Admin","sessionId":"s1","permissions":permissions}
            ]})
        };
        write("company.json", company(json!({})));
        assert!(!worker_may_view_all(&root, "e1", "s1"));
        let roles = |rank, granted| {
            json!({
                "version":1,
                "assignments":[{"employeeId":"e1","roleId":"quota-reviewer"}],
                "roles":[{"id":"quota-reviewer","rank":rank,"permissions":granted}],
            })
        };
        write("roles.json", roles(100, json!(["plans.view_all"])));
        assert!(!worker_may_view_all(&root, "e1", "s1"));
        write("roles.json", roles(15, json!(["plans.view_all"])));
        assert!(worker_may_view_all(&root, "e1", "s1"));
        write("roles.json", roles(15, json!(["messages.post"])));
        assert!(!worker_may_view_all(&root, "e1", "s1"));
        write("company.json", company(json!({"moveOwnPlan":true})));
        assert!(worker_may_view_all(&root, "e1", "s1"));
        assert!(!worker_may_view_all(&root, "e1", "replaced"));
        fs::remove_dir_all(root).unwrap();
    }
}
