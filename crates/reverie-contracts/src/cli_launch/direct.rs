use super::{InvalidLaunch, claude_preferences, document, equals, field, sanitize_session_name};
use crate::js_json::Object;

const NAME_FLAG_MIN_VERSION: [u32; 3] = [2, 1, 224];

/// Build direct argv without provider shell quoting or a tmux startup program.
pub fn render_direct_claude(request: &str) -> Result<Vec<Vec<u16>>, InvalidLaunch> {
    let request = document(request)?;
    let kind = field(&request, "kind").ok_or(InvalidLaunch)?;
    if equals(kind, "interactive") {
        interactive(&request)
    } else if equals(kind, "prompt") {
        prompt(&request)
    } else {
        Err(InvalidLaunch)
    }
}

fn interactive(request: &Object) -> Result<Vec<Vec<u16>>, InvalidLaunch> {
    let id = field(request, "sessionId").ok_or(InvalidLaunch)?;
    let mut args = permission_args(request, false);
    flag(&mut args, "--session-id", id);
    append_model(&mut args, request);
    let effort = read_string(request, "effort");
    let advisor = read_string(request, "advisorModel");
    let preferences = claude_preferences(effort.as_deref(), advisor.as_deref(), None, false)?;
    if let Some(level) = preferences.effort_level {
        push(&mut args, "--effort");
        push(&mut args, &level);
    }
    if let Some(settings) = preferences.settings_json {
        push(&mut args, "--settings");
        push(&mut args, &settings);
    }
    if read_string(request, "cliVersion").is_some_and(|version| name_supported(&version))
        && let Some(name) = field(request, "sessionName").and_then(sanitize_session_name)
    {
        flag(&mut args, "--name", &name);
    }
    Ok(args)
}

fn prompt(request: &Object) -> Result<Vec<Vec<u16>>, InvalidLaunch> {
    let prompt = field(request, "prompt").ok_or(InvalidLaunch)?;
    let mut args = Vec::new();
    push(&mut args, "-p");
    push(&mut args, "--verbose");
    args.extend(permission_args(request, true));
    push(&mut args, "--output-format");
    push(&mut args, "stream-json");
    append_model(&mut args, request);
    args.push(prompt.to_vec());
    Ok(args)
}

fn permission_args(request: &Object, legacy_prompt_default: bool) -> Vec<Vec<u16>> {
    let mut args = Vec::new();
    let mode = field(request, "claudeMode");
    let bypass = mode.is_some_and(|mode| equals(mode, "dangerously-skip-permissions"))
        || (legacy_prompt_default && request.get("claudeMode").is_none());
    if bypass {
        push(&mut args, "--dangerously-skip-permissions");
    } else if mode.is_some_and(|mode| equals(mode, "auto")) {
        push(&mut args, "--permission-mode");
        push(&mut args, "auto");
    } else if mode.is_some_and(|mode| equals(mode, "allowedTools"))
        && let Some(tools) = field(request, "allowedTools").filter(|tools| !tools.is_empty())
    {
        flag(&mut args, "--allowedTools", tools);
    }
    args
}

fn name_supported(version: &str) -> bool {
    let mut parts = version.split('.');
    let mut checked = [0; 3];
    for (index, number) in checked.iter_mut().enumerate() {
        let Some(part) = parts.next() else {
            return false;
        };
        let part = if index == 2 {
            part.split(['-', '+']).next().unwrap_or_default()
        } else {
            part
        };
        let Ok(value) = part.parse() else {
            return false;
        };
        *number = value;
    }
    checked >= NAME_FLAG_MIN_VERSION
}

fn read_string(request: &Object, key: &str) -> Option<String> {
    String::from_utf16(field(request, key)?).ok()
}

fn append_model(args: &mut Vec<Vec<u16>>, request: &Object) {
    if let Some(model) = field(request, "model").filter(|model| !model.is_empty()) {
        flag(args, "--model", model);
    }
}

fn flag(args: &mut Vec<Vec<u16>>, name: &str, value: &[u16]) {
    push(args, name);
    args.push(value.to_vec());
}

fn push(args: &mut Vec<Vec<u16>>, value: &str) {
    args.push(value.encode_utf16().collect());
}

#[cfg(test)]
mod tests;
