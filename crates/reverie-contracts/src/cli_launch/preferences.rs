use super::{InvalidLaunch, document};
use crate::{
    js_json::{self, Object, Value},
    office_hook::boxed_claude_settings,
};
use regex::Regex;
use std::sync::LazyLock;

const EFFORT_LEVELS: &[&str] = &["low", "medium", "high", "xhigh", "max", "ultracode"];

static ADVISOR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A(?:fable|opus|sonnet|claude-(?:fable|opus|sonnet)-[a-z0-9]+(?:-[a-z0-9]+)*)\z")
        .expect("fixed advisor pattern")
});
static EXCLUDED_NAME_CHARACTERS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[^\p{L}\p{N} ._:-]").expect("fixed session-name pattern"));

pub(crate) fn valid_claude_advisor(model: &str) -> bool {
    model.len() <= 64 && ADVISOR.is_match(model)
}

pub(crate) fn valid_claude_effort(effort: &str) -> bool {
    EFFORT_LEVELS.contains(&effort)
}

/// A single settings document carries all soft preferences and managed hooks.
pub struct ClaudePreferences {
    pub effort_level: Option<String>,
    pub settings_json: Option<String>,
}

pub fn claude_preferences(
    effort: Option<&str>,
    advisor: Option<&str>,
    status_line: Option<&[u16]>,
    boxed: bool,
) -> Result<ClaudePreferences, InvalidLaunch> {
    let mut settings = Object::default();
    if effort == Some("ultracode") {
        settings.set("ultracode", Value::Bool(true));
    }
    if let Some(model) = advisor.filter(|model| valid_claude_advisor(model)) {
        set_text(&mut settings, "advisorModel", model);
    }
    if let Some(command) = status_line.filter(|command| !command.is_empty()) {
        let mut exporter = Object::default();
        set_text(&mut exporter, "type", "command");
        exporter.set("command", Value::String(command.to_vec()));
        settings.set("statusLine", Value::Object(exporter));
    }
    if boxed {
        let stock = serde_json::to_string(&boxed_claude_settings()).map_err(|_| InvalidLaunch)?;
        for (key, value) in document(&stock)?.into_entries() {
            settings.insert(key, value);
        }
    }
    Ok(ClaudePreferences {
        effort_level: effort
            .filter(|level| *level != "ultracode" && valid_claude_effort(level))
            .map(str::to_owned),
        settings_json: (!settings.is_empty()).then(|| encode(settings)),
    })
}

pub fn sanitize_session_name(units: &[u16]) -> Option<Vec<u16>> {
    let text = String::from_utf16_lossy(units);
    let filtered = EXCLUDED_NAME_CHARACTERS.replace_all(&text, "");
    let collapsed = filtered
        .split_ascii_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let name = collapsed.trim_start_matches([' ', '.', '_', ':', '-']);
    let units: Vec<_> = name.encode_utf16().take(64).collect();
    let name = reverie_core::chat_message::trim(&units);
    (!name.is_empty()).then(|| name.to_vec())
}

pub(super) fn encode(object: Object) -> String {
    let mut json = String::new();
    js_json::stringify(&Value::Object(object), &mut json);
    json
}

pub(super) fn set_text(object: &mut Object, key: &str, value: &str) {
    object.set(key, Value::String(value.encode_utf16().collect()));
}
