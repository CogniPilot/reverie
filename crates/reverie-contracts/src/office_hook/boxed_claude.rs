//! Fixed settings for Claude on a managed worker.
use super::{CHAT_WAKE_WINDOW_SECONDS, COMPACT_FINISHED, ChatContextEvent};
use serde::Serialize;

const CLIENT: &str = "/opt/reverie-worker-client/bin/reverie";
const TIMEOUT_SECONDS: u32 = 10;
pub const MANAGED_CLAUDE_BRIEF: &str = "REVERIE_MANAGED_CLAUDE_BRIEF";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BoxedClaudeSettings {
    attribution: Attribution,
    hooks: Hooks,
    status_line: Command,
}

#[derive(Serialize)]
struct Attribution {
    commit: &'static str,
    pr: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct Hooks {
    notification: [Hook; 5],
    stop: [Hook; 2],
    user_prompt_submit: [Hook; 2],
    pre_compact: [Hook; 1],
    session_start: [Hook; 4],
    teammate_idle: [Hook; 1],
    task_completed: [Hook; 1],
}

#[derive(Serialize)]
struct Hook {
    #[serde(skip_serializing_if = "Option::is_none")]
    matcher: Option<&'static str>,
    hooks: [Command; 1],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Command {
    #[serde(rename = "type")]
    kind: &'static str,
    command: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    timeout: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    async_rewake: Option<bool>,
}

impl Hook {
    fn command(matcher: Option<&'static str>, command: String) -> Self {
        Self {
            matcher,
            hooks: [Command {
                kind: "command",
                command,
                timeout: Some(TIMEOUT_SECONDS),
                async_rewake: None,
            }],
        }
    }

    fn report(matcher: Option<&'static str>, event: &'static str) -> Self {
        Self::command(
            matcher,
            format!("{CLIENT} worker-callback hook-event --event {event}"),
        )
    }

    fn chat_context(event: ChatContextEvent) -> Self {
        Self::command(
            None,
            format!("{CLIENT} worker-callback chat-context {}", event.name()),
        )
    }

    fn chat_wake() -> Self {
        let mut hook = Self::command(None, format!("{CLIENT} worker-callback chat-wake"));
        hook.hooks[0].async_rewake = Some(true);
        hook.hooks[0].timeout = Some(CHAT_WAKE_WINDOW_SECONDS + 30);
        hook
    }
}

pub fn boxed_claude_settings() -> BoxedClaudeSettings {
    BoxedClaudeSettings {
        attribution: Attribution { commit: "", pr: "" },
        hooks: Hooks {
            notification: [
                "idle_prompt",
                "permission_prompt",
                "elicitation_dialog",
                "elicitation_complete",
                "elicitation_response",
            ]
            .map(|event| Hook::report(Some(event), event)),
            stop: [Hook::report(None, "stop"), Hook::chat_wake()],
            user_prompt_submit: [
                Hook::report(None, "prompt_submitted"),
                Hook::chat_context(ChatContextEvent::UserPromptSubmit),
            ],
            pre_compact: [Hook::report(None, "compact_started")],
            session_start: [
                Hook::command(
                    Some("startup|resume|clear|fork"),
                    format!("{CLIENT} worker-callback session-brief"),
                ),
                Hook::report(Some("compact"), COMPACT_FINISHED),
                Hook::chat_context(ChatContextEvent::SessionStart),
                Hook::chat_wake(),
            ],
            teammate_idle: [Hook::report(None, "teammate_idle")],
            task_completed: [Hook::report(None, "task_completed")],
        },
        status_line: Command {
            kind: "command",
            command: format!("{CLIENT} worker-callback status-telemetry"),
            timeout: None,
            async_rewake: None,
        },
    }
}
