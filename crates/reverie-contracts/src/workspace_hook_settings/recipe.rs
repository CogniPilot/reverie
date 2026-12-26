//! Ordered provider settings recipes for the existing managed hook handlers.
use indexmap::IndexMap;
use serde::Serialize;
use std::borrow::Cow;

const CALLBACK_TIMEOUT: u32 = 10;
const CONTEXT_TIMEOUT: u32 = 3;

pub struct ContextScripts<'a> {
    pub memory: &'a str,
    pub start: &'a str,
    pub submit: &'a str,
    pub post_tool: &'a str,
}

pub struct ClaudeScripts<'a> {
    pub subagent_stop: &'a str,
    pub rm_scope: &'a str,
    pub background_wake: &'a str,
    pub background_wake_timeout: u32,
}

#[derive(Serialize)]
pub struct Recipe<'a> {
    hooks: IndexMap<&'static str, Vec<Group<'a>>>,
}

impl Recipe<'_> {
    pub fn encode_hooks(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(&self.hooks)
    }
}

#[derive(Serialize)]
struct Group<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    matcher: Option<&'static str>,
    hooks: Vec<Command<'a>>,
}

impl<'a> Group<'a> {
    fn one(matcher: Option<&'static str>, command: Command<'a>) -> Self {
        Self {
            matcher,
            hooks: vec![command],
        }
    }
}

#[derive(Serialize)]
struct Command<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    command: Cow<'a, str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    args: Option<[&'a str; 2]>,
    #[serde(rename = "asyncRewake", skip_serializing_if = "Option::is_none")]
    async_rewake: Option<bool>,
    timeout: u32,
}

impl<'a> Command<'a> {
    fn context(script: &str) -> Self {
        // Both providers accept a POSIX-quoted command string for context handlers.
        Self::shell(
            format!("node -e '{}'", script.replace('\'', "'\\''")),
            CONTEXT_TIMEOUT,
        )
    }

    fn shell(command: String, timeout: u32) -> Self {
        Self {
            kind: "command",
            command: Cow::Owned(command),
            args: None,
            async_rewake: None,
            timeout,
        }
    }

    fn callback(event: &'static str, silent: bool) -> Self {
        // SessionStart and UserPromptSubmit stdout becomes model context. Discard
        // the callback response in curl so output is suppressed on success too.
        let discard = if silent { "-o /dev/null " } else { "" };
        let command = format!(
            concat!(
                r#"HOOK_DATA=$(cat 2>/dev/null || echo '{{}}'); "#,
                r#"printf '{{"event":"{}","sessionId":"%s","data":%s}}' "$REVERIE_SESSION_ID" "$HOOK_DATA" | "#,
                r#"curl -sk {}-X POST "$REVERIE_API_URL/api/hook-event" "#,
                r#"-H 'Content-Type: application/json' "#,
                r#"-H "X-Reverie-Hook-Secret: $(cat "$REVERIE_HOOK_SECRET_FILE" 2>/dev/null)" "#,
                r#"-H "X-Reverie-Hook-Generation: $REVERIE_HOOK_GENERATION" "#,
                r#"--data @- 2>/dev/null || true"#,
            ),
            event, discard,
        );
        Self::shell(command, CALLBACK_TIMEOUT)
    }

    fn inline(script: &'a str, timeout: u32, async_rewake: Option<bool>) -> Self {
        Self {
            kind: "command",
            command: Cow::Borrowed("node"),
            args: Some(["-e", script]),
            async_rewake,
            timeout,
        }
    }
}

pub fn codex(context: &ContextScripts<'_>) -> Recipe<'static> {
    Recipe {
        hooks: IndexMap::from([
            ("SessionStart", start_groups(context)),
            (
                "UserPromptSubmit",
                vec![Group::one(None, Command::context(context.submit))],
            ),
            (
                "PostToolUse",
                vec![Group::one(None, Command::context(context.post_tool))],
            ),
        ]),
    }
}

pub fn claude<'a>(context: &ContextScripts<'_>, scripts: &ClaudeScripts<'a>) -> Recipe<'a> {
    let mut start = start_groups(context);
    start.push(Group::one(
        Some("compact"),
        Command::callback("compact_finished", true),
    ));
    Recipe {
        hooks: IndexMap::from([
            ("SessionStart", start),
            ("PreCompact", callback_group("compact_started", true)),
            ("Notification", notifications()),
            ("Stop", callback_group("stop", false)),
            (
                "UserPromptSubmit",
                vec![Group {
                    matcher: None,
                    hooks: vec![
                        Command::callback("prompt_submitted", true),
                        Command::context(context.submit),
                    ],
                }],
            ),
            (
                "SubagentStop",
                vec![Group::one(
                    None,
                    Command::inline(scripts.subagent_stop, CALLBACK_TIMEOUT, None),
                )],
            ),
            (
                "PermissionRequest",
                vec![Group::one(
                    Some("Bash"),
                    Command::inline(scripts.rm_scope, CALLBACK_TIMEOUT, None),
                )],
            ),
            ("TeammateIdle", callback_group("teammate_idle", false)),
            ("TaskCompleted", callback_group("task_completed", false)),
            ("PostToolUse", post_tool_groups(context, scripts)),
        ]),
    }
}

fn start_groups<'a>(context: &ContextScripts<'_>) -> Vec<Group<'a>> {
    vec![
        Group::one(None, Command::context(context.memory)),
        Group::one(None, Command::context(context.start)),
    ]
}

fn post_tool_groups<'a>(
    context: &ContextScripts<'_>,
    scripts: &ClaudeScripts<'a>,
) -> Vec<Group<'a>> {
    vec![
        Group::one(None, Command::context(context.post_tool)),
        Group::one(
            Some("Bash"),
            Command::inline(
                scripts.background_wake,
                scripts.background_wake_timeout,
                Some(true),
            ),
        ),
    ]
}

fn callback_group(event: &'static str, silent: bool) -> Vec<Group<'static>> {
    vec![Group::one(None, Command::callback(event, silent))]
}

fn notifications() -> Vec<Group<'static>> {
    [
        "idle_prompt",
        "permission_prompt",
        "elicitation_dialog",
        "elicitation_complete",
        "elicitation_response",
    ]
    .into_iter()
    .map(|event| Group::one(Some(event), Command::callback(event, false)))
    .collect()
}
