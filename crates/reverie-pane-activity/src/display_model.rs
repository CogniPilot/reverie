//! Which model a session runs, as far as the Office can know it (`session-display-model.ts`).
//!
//! Strongest first: a custom endpoint's model, the newest report from the CLI itself (its
//! statusline exporter or its own footer), the model its config pins, the model it was
//! launched with. Pane text and statusline payloads are untrusted: they are stripped of
//! escapes and control characters, collapsed and capped before they are published.
use crate::{
    cli_patterns::ModelRule,
    screen_text::{built, collapse_space, filled_rows, strip_ansi, take_units, trim, trim_end},
};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

/// Longest model name published, in UTF-16 units.
pub const MAX_DISPLAY_MODEL_CHARS: usize = 64;
/// The reader never joins more rows than this, whatever a registry entry says.
const MAX_MODEL_ROWS: usize = 8;

static CONTROL: LazyLock<Regex> = LazyLock::new(|| {
    built(r"[\x00-\x1f\x7f-\x9f\u{200b}-\u{200f}\u{2028}-\u{202e}\u{2060}-\u{206f}\u{feff}]")
});

/// Where a published model came from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModelSource {
    CustomEndpoint,
    Statusline,
    Screen,
    Config,
    Launch,
}

impl ModelSource {
    pub fn from_report_code(code: &str) -> Option<Self> {
        match code {
            "statusline" => Some(Self::Statusline),
            "screen" => Some(Self::Screen),
            _ => None,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::CustomEndpoint => "custom-endpoint",
            Self::Statusline => "statusline",
            Self::Screen => "screen",
            Self::Config => "config",
            Self::Launch => "launch",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DisplayModel {
    pub model: String,
    pub source: ModelSource,
}

/// A model name fit to publish, or `None` when nothing printable is left.
pub fn sanitize_model_name(raw: &str) -> Option<String> {
    let stripped = strip_ansi(raw);
    let spaced = CONTROL.replace_all(&stripped, " ");
    let clean = trim(&collapse_space(&spaced)).to_owned();
    if clean.is_empty() {
        return None;
    }
    Some(trim_end(take_units(&clean, MAX_DISPLAY_MODEL_CHARS)).to_owned())
}

/// The model a pane's own chrome shows, read with the CLI's rule over its last non-blank
/// rows; a field equal to the session's folder or one of the CLI's non-model words is not
/// the model.
pub fn read_screen_model(
    pane: Option<&str>,
    rule: &ModelRule,
    cwd_basename: Option<&str>,
) -> Option<String> {
    let rows = filled_rows(pane.filter(|pane| !pane.is_empty())?);
    let take = rule.rows.clamp(1, MAX_MODEL_ROWS);
    let window = rows[rows.len().saturating_sub(take)..].join("\n");
    let field = model_field(&window, rule)?;
    if cwd_basename.is_some_and(|folder| !folder.is_empty() && folder == field) {
        return None;
    }
    if rule
        .reject_words
        .iter()
        .any(|word| word.to_lowercase() == field.to_lowercase())
    {
        return None;
    }
    sanitize_model_name(field)
}

/// The captured field of the leftmost match whose field is not a refused placeholder.
fn model_field<'w>(window: &'w str, rule: &ModelRule) -> Option<&'w str> {
    let mut start = 0;
    loop {
        let found = rule.line.first_group_at(window, start)?;
        let field = found.group.unwrap_or_default();
        if !rule
            .refuse_prefix
            .as_deref()
            .is_some_and(|prefix| field.starts_with(prefix))
        {
            return Some(field);
        }
        start = found.start
            + window[found.start..]
                .chars()
                .next()
                .map_or(1, char::len_utf8);
    }
}

/// A previous run's published model, when the CLI itself reported it.
pub fn restored_reported_model(saved: &Value) -> Option<DisplayModel> {
    let source = ModelSource::from_report_code(saved.get("source")?.as_str()?)?;
    let model = sanitize_model_name(saved.get("model")?.as_str()?)?;
    Some(DisplayModel { model, source })
}

/// What the session knows, strongest first.
#[derive(Clone, Debug, Default)]
pub struct ModelEvidence<'a> {
    pub custom_model_id: Option<&'a str>,
    pub reported: Option<&'a DisplayModel>,
    pub config_model: Option<&'a str>,
    pub launch_model: Option<&'a str>,
}

/// The model a session header shows, and where it came from.
pub fn resolve_display_model(evidence: &ModelEvidence<'_>) -> Option<DisplayModel> {
    let named = |raw: Option<&str>, source| {
        raw.and_then(sanitize_model_name)
            .map(|model| DisplayModel { model, source })
    };
    named(evidence.custom_model_id, ModelSource::CustomEndpoint)
        .or_else(|| {
            let reported = evidence.reported?;
            named(Some(&reported.model), reported.source)
        })
        .or_else(|| named(evidence.config_model, ModelSource::Config))
        .or_else(|| named(evidence.launch_model, ModelSource::Launch))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_untrusted_names() {
        assert_eq!(
            sanitize_model_name("\x1b[1m Opus\u{200b}\t5.5 \x07"),
            Some("Opus 5.5".to_owned())
        );
        assert_eq!(sanitize_model_name(" \u{feff} "), None);
        assert_eq!(
            sanitize_model_name(&"m".repeat(70)).map(|m| m.len()),
            Some(64)
        );
    }

    #[test]
    fn resolves_strongest_first() {
        let reported = DisplayModel {
            model: "Fable 5.2".to_owned(),
            source: ModelSource::Statusline,
        };
        let evidence = ModelEvidence {
            reported: Some(&reported),
            launch_model: Some("opus"),
            ..ModelEvidence::default()
        };
        assert_eq!(resolve_display_model(&evidence), Some(reported.clone()));
        let custom = ModelEvidence {
            custom_model_id: Some("qwen"),
            ..evidence
        };
        assert_eq!(
            resolve_display_model(&custom).map(|m| m.source),
            Some(ModelSource::CustomEndpoint)
        );
        assert_eq!(resolve_display_model(&ModelEvidence::default()), None);
    }

    #[test]
    fn restores_only_reports() {
        let saved = serde_json::json!({ "model": "gpt-5", "source": "screen" });
        assert_eq!(
            restored_reported_model(&saved).map(|m| m.model),
            Some("gpt-5".to_owned())
        );
        let launch = serde_json::json!({ "model": "gpt-5", "source": "launch" });
        assert_eq!(restored_reported_model(&launch), None);
    }
}
