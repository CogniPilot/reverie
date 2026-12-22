//! Closed argv for the installed worker's fresh Claude launch.
use super::{InvalidLaunch, token_matches};
use crate::office_hook::boxed_claude_settings;
use reverie_core::ids::NativeOperationId;
use serde_json::Value;
use std::collections::BTreeSet;

const MAX_WIRE: usize = 24 * 1024;
const MAX_ARGS: usize = 20;
const PROGRAM: &str = "/bin/claude";

pub struct FreshClaudeLaunch {
    arguments: Vec<String>,
    conversation: NativeOperationId,
}

impl FreshClaudeLaunch {
    pub fn checked(
        mut args: Vec<String>,
        conversation: &NativeOperationId,
    ) -> Result<Self, InvalidLaunch> {
        if args.first().map(String::as_str) != Some("claude")
            || args.len() > MAX_ARGS
            || args
                .iter()
                .any(|word| word.contains('\0') || word.len() > MAX_WIRE)
        {
            return Err(InvalidLaunch);
        }
        let mut seen = BTreeSet::new();
        let mut words = args.iter_mut().skip(1);
        while let Some(flag) = words.next() {
            if !seen.insert(flag.clone()) {
                return Err(InvalidLaunch);
            }
            if flag == "--dangerously-skip-permissions" {
                continue;
            }
            let value = words.next().ok_or(InvalidLaunch)?;
            check_value(flag, value, conversation)?;
        }
        if !seen.contains("--session-id")
            || !seen.contains("--settings")
            || [
                "--permission-mode",
                "--allowedTools",
                "--dangerously-skip-permissions",
            ]
            .into_iter()
            .filter(|flag| seen.contains(*flag))
            .count()
                > 1
        {
            return Err(InvalidLaunch);
        }
        Ok(Self {
            arguments: args,
            conversation: conversation.clone(),
        })
    }

    pub fn decode(wire: &str, conversation: &NativeOperationId) -> Result<Self, InvalidLaunch> {
        if wire.len() > MAX_WIRE {
            return Err(InvalidLaunch);
        }
        let args = serde_json::from_str(wire).map_err(|_| InvalidLaunch)?;
        Self::checked(args, conversation)
    }

    pub fn encode(&self) -> Result<String, InvalidLaunch> {
        let wire = serde_json::to_string(&self.arguments).map_err(|_| InvalidLaunch)?;
        (wire.len() <= MAX_WIRE)
            .then_some(wire)
            .ok_or(InvalidLaunch)
    }

    pub fn installed_arguments(mut self) -> Vec<String> {
        self.arguments[0] = PROGRAM.to_owned();
        self.arguments
    }

    pub fn conversation(&self) -> &NativeOperationId {
        &self.conversation
    }
}

fn check_value(
    flag: &str,
    value: &mut String,
    conversation: &NativeOperationId,
) -> Result<(), InvalidLaunch> {
    if flag == "--settings" {
        *value = managed_settings(value)?;
        return Ok(());
    }
    if value.starts_with('-') || value.len() > 512 {
        return Err(InvalidLaunch);
    }
    let valid = match flag {
        "--session-id" => value.as_str() == conversation.as_str(),
        "--model" => checked_token("model-claude", value),
        "--allowedTools" => checked_token("tool-list", value),
        "--permission-mode" => value.as_str() == "auto",
        "--effort" => matches!(value.as_str(), "low" | "medium" | "high" | "xhigh" | "max"),
        "--name" => safe_name(value),
        _ => false,
    };
    valid.then_some(()).ok_or(InvalidLaunch)
}

fn checked_token(pattern: &str, value: &str) -> bool {
    token_matches(pattern, &value.encode_utf16().collect::<Vec<_>>())
}

fn safe_name(value: &str) -> bool {
    (1..=64).contains(&value.chars().count())
        && value
            .chars()
            .all(|ch| ch.is_alphanumeric() || " ._:-".contains(ch))
}

fn managed_settings(value: &str) -> Result<String, InvalidLaunch> {
    let mut requested =
        serde_json::from_str::<serde_json::Map<String, Value>>(value).map_err(|_| InvalidLaunch)?;
    let mut stock = serde_json::to_value(boxed_claude_settings()).map_err(|_| InvalidLaunch)?;
    let settings = stock.as_object_mut().ok_or(InvalidLaunch)?;
    for (key, expected) in settings.iter() {
        if requested.remove(key).as_ref() != Some(expected) {
            return Err(InvalidLaunch);
        }
    }
    for (key, value) in requested {
        let valid = match key.as_str() {
            "advisorModel" => value.as_str().is_some_and(|model| {
                model.len() <= 128
                    && !model.starts_with('-')
                    && checked_token("model-claude", model)
            }),
            "ultracode" => value == Value::Bool(true),
            _ => false,
        };
        if !valid {
            return Err(InvalidLaunch);
        }
        settings.insert(key, value);
    }
    serde_json::to_string(&stock).map_err(|_| InvalidLaunch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxed_fresh_launch_keeps_only_the_fixed_executable_and_existing_cli_options() {
        let id = NativeOperationId::from_random_bytes([5; 16]);
        let settings = serde_json::to_string(&boxed_claude_settings()).unwrap();
        let args = [
            "claude",
            "--session-id",
            id.as_str(),
            "--model",
            "sonnet",
            "--settings",
            &settings,
        ]
        .map(str::to_owned)
        .to_vec();
        let encoded = FreshClaudeLaunch::checked(args.clone(), &id)
            .unwrap()
            .encode()
            .unwrap();
        let executable = FreshClaudeLaunch::decode(&encoded, &id)
            .unwrap()
            .installed_arguments();
        assert_eq!(executable[0], "/bin/claude");
        assert_eq!(&executable[1..5], &args[1..5]);
        let other = NativeOperationId::from_random_bytes([9; 16]);
        assert!(FreshClaudeLaunch::decode(&encoded, &other).is_err());
        for flag in ["--resume", "--continue", "--fork-session", "--plugin-dir"] {
            let mut injected = args.clone();
            injected.extend([flag.into(), "archive".into()]);
            assert!(FreshClaudeLaunch::checked(injected, &id).is_err());
        }
        let mut injected = args;
        injected[6] = settings.replace("status-telemetry", "arbitrary-command");
        assert!(FreshClaudeLaunch::checked(injected, &id).is_err());
    }
}
