//! Render the retained boxed Claude recipe before the recovery stop can dispatch.
use crate::plan_move_journal::company::HeldTargetScope;
use reverie_contracts::{
    cli_launch::{FreshClaudeLaunch, STOCK_CLAUDE_LAUNCH, render_fresh_claude_argv, token_matches},
    office_hook::boxed_claude_settings,
};
use reverie_core::ids::{NativeOperationId, ProfileSessionId};
use serde::Deserialize;
use serde_json::{Value, json, value::RawValue};
use std::collections::HashSet;

#[derive(Clone, PartialEq, Eq)]
pub struct FreshLaunch {
    original: ProfileSessionId,
    params: String,
    engine: String,
    last_submit: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Saved<'a> {
    status: &'a str,
    owner: Option<&'a str>,
    claude_mode: Option<&'a str>,
    allowed_tools: Option<&'a str>,
    model: Option<&'a str>,
    effort: Option<&'a str>,
    advisor_model: Option<&'a str>,
    claude_session_chain: Option<Vec<&'a str>>,
    resume_session_id: Option<&'a str>,
    last_submit_at: Option<u64>,
    terminal_input_held: Option<bool>,
    provider_dispatch_held: Option<bool>,
    custom_model: Option<&'a RawValue>,
    #[serde(rename = "__customModel")]
    custom_model_recipe: Option<&'a RawValue>,
}

impl FreshLaunch {
    pub(crate) fn read(wire: &str, session: &str, plan: Option<&HeldTargetScope>) -> Option<Self> {
        let saved: Saved<'_> = serde_json::from_str(wire).ok()?;
        if !saved.status_admitted(session, plan) || !saved.eligible() {
            return None;
        }
        let original = saved
            .claude_session_chain
            .as_ref()
            .and_then(|chain| chain.last().copied())
            .or(saved.resume_session_id)
            .unwrap_or(session);
        let (settings, effort) = saved.settings()?;
        let recipe = Self {
            original: ProfileSessionId::parse(original).ok()?,
            params: json!({
                "claudeMode": saved.claude_mode,
                "allowedTools": saved.allowed_tools,
                "model": saved.model,
            })
            .to_string(),
            engine: json!({
                "sessionId": session, "effortLevel": effort, "effortSettingsJson": settings,
            })
            .to_string(),
            last_submit: saved.last_submit_at,
        };
        Some(recipe)
    }

    pub fn original_conversation(&self) -> &ProfileSessionId {
        &self.original
    }

    pub fn render(&self, conversation: &NativeOperationId) -> Option<FreshClaudeLaunch> {
        let arguments = render_fresh_claude_argv(
            STOCK_CLAUDE_LAUNCH,
            &self.params,
            &self.engine,
            HashSet::new(),
            conversation.as_str(),
        )
        .ok()?;
        FreshClaudeLaunch::checked(arguments, conversation).ok()
    }
}

impl Saved<'_> {
    fn status_admitted(&self, session: &str, plan: Option<&HeldTargetScope>) -> bool {
        // The console may save a plan target as busy while its provider is
        // parked before its composer. Only the exact held move may inspect
        // that target; the native pane proof decides whether to stop it.
        self.status == "idle"
            || (self.status == "busy" && plan.is_some_and(|scope| scope.matches_session(session)))
    }

    fn eligible(&self) -> bool {
        self.owner.is_none()
            && self.terminal_input_held != Some(true)
            && self.provider_dispatch_held != Some(true)
            && self.custom_model.is_none()
            && self.custom_model_recipe.is_none()
            && matches!(
                self.claude_mode,
                None | Some("normal" | "auto" | "allowedTools" | "dangerously-skip-permissions")
            )
            && valid_token("model-claude", self.model)
            && valid_token("tool-list", self.allowed_tools)
    }

    fn settings(&self) -> Option<(String, Option<&str>)> {
        let Value::Object(mut settings) = serde_json::to_value(boxed_claude_settings()).ok()?
        else {
            return None;
        };
        if let Some(advisor) = self.advisor_model {
            settings.insert("advisorModel".into(), json!(advisor));
        }
        let effort = self.effort.filter(|value| *value != "ultracode");
        if self.effort == Some("ultracode") {
            settings.insert("ultracode".into(), Value::Bool(true));
        }
        Some((serde_json::to_string(&settings).ok()?, effort))
    }
}

fn valid_token(pattern: &str, value: Option<&str>) -> bool {
    value.is_none_or(|value| {
        !value.starts_with('-') && token_matches(pattern, &value.encode_utf16().collect::<Vec<_>>())
    })
}
