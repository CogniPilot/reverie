//! Closed context codec shared by the Office and the worker plan installer.
use super::Provider;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeSet;

type Result<T> = std::result::Result<T, &'static str>;

const WIRE_LIMIT: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub enum Role {
    ClaudeProjects,
    ClaudeInstructions,
    CodexSessions,
    CodexHistory,
    CodexInstructions,
}
impl Role {
    pub fn filename(self) -> &'static str {
        match self {
            Self::ClaudeProjects => "projects",
            Self::ClaudeInstructions => "CLAUDE.md",
            Self::CodexSessions => "sessions",
            Self::CodexHistory => "history.jsonl",
            Self::CodexInstructions => "AGENTS.md",
        }
    }
    pub fn provider(self) -> Provider {
        match self {
            Self::ClaudeProjects | Self::ClaudeInstructions => Provider::Anthropic,
            Self::CodexSessions | Self::CodexHistory | Self::CodexInstructions => Provider::Openai,
        }
    }
    pub fn is_directory(self) -> bool {
        matches!(self, Self::ClaudeProjects | Self::CodexSessions)
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Source {
    None,
    Home {
        relative: Vec<String>,
        dev: String,
        ino: String,
    },
    Intake {
        dev: String,
        ino: String,
    },
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Conversation {
    pub native_id: String,
    pub relative: Vec<String>,
    pub sha256: String,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Context {
    pub source: Source,
    pub roles: Vec<Role>,
    #[serde(deserialize_with = "required_conversation")]
    pub conversation: Option<Conversation>,
}

fn required_conversation<'de, D: Deserializer<'de>>(
    input: D,
) -> std::result::Result<Option<Conversation>, D::Error> {
    Option::deserialize(input)
}

pub fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
pub fn valid_uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_digit() || matches!(b, b'a'..=b'f')
            }
        })
}
pub fn component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 255
        && !matches!(value, "." | "..")
        && !value
            .bytes()
            .any(|b| b < 32 || matches!(b, 127 | b'/' | b'\\'))
}
pub fn relative(values: &[String]) -> bool {
    !values.is_empty()
        && values.len() <= 32
        && values.iter().all(|v| component(v))
        && values.iter().map(|v| v.len() + 1).sum::<usize>() <= 4096
}

pub fn decimal(value: &str, positive: bool) -> Result<u64> {
    let number = value.parse::<u64>().map_err(|_| "identity-decimal")?;
    need(
        number.to_string() == value && (!positive || number > 0),
        "identity-decimal",
    )?;
    Ok(number)
}

fn need(value: bool, reason: &'static str) -> Result<()> {
    value.then_some(()).ok_or(reason)
}

impl Context {
    pub fn read(wire: &str, provider: Option<Provider>) -> Result<Self> {
        need(wire.len() <= WIRE_LIMIT, "context-bound")?;
        let context: Self = serde_json::from_str(wire).map_err(|_| "context-json")?;
        let selected = provider.or_else(|| context.roles.first().map(|role| role.provider()));
        context.validate(selected.unwrap_or(Provider::Anthropic))?;
        Ok(context)
    }

    pub fn validate(&self, provider: Provider) -> Result<()> {
        need(
            self.roles.len() <= 5
                && self.roles.iter().copied().collect::<BTreeSet<_>>().len() == self.roles.len(),
            "context-roles",
        )?;
        need(
            self.roles.iter().all(|role| role.provider() == provider),
            "context-provider",
        )?;
        match &self.source {
            Source::None => need(
                self.roles.is_empty() && self.conversation.is_none(),
                "context-none",
            )?,
            Source::Home {
                relative: path,
                dev,
                ino,
            } => {
                need(relative(path), "context-home-relative")?;
                decimal(dev, false)?;
                decimal(ino, true)?;
            }
            Source::Intake { dev, ino } => {
                decimal(dev, false)?;
                decimal(ino, true)?;
                let history = match provider {
                    Provider::Anthropic => Role::ClaudeProjects,
                    Provider::Openai => Role::CodexSessions,
                };
                need(
                    self.roles == [history] && self.conversation.is_some(),
                    "intake-selected-conversation-only",
                )?;
            }
        }
        if let Some(conversation) = &self.conversation {
            need(
                valid_uuid(&conversation.native_id)
                    && valid_digest(&conversation.sha256)
                    && relative(&conversation.relative),
                "context-conversation",
            )?;
            let role = match provider {
                Provider::Anthropic => Role::ClaudeProjects,
                Provider::Openai => Role::CodexSessions,
            };
            need(
                self.roles.contains(&role)
                    && conversation.relative.first().map(String::as_str) == Some(role.filename()),
                "context-history-role",
            )?;
            let name = conversation.relative.last().ok_or("context-conversation")?;
            let correct = match provider {
                Provider::Anthropic => name == &format!("{}.jsonl", conversation.native_id),
                Provider::Openai => name.ends_with(&format!("-{}.jsonl", conversation.native_id)),
            };
            need(correct, "context-conversation-file")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_empty_context_requires_the_explicit_nullable_conversation() {
        let wire = r#"{"source":{"kind":"none"},"roles":[],"conversation":null}"#;
        let decoded = Context::read(wire, None).unwrap();
        assert_eq!(serde_json::to_string(&decoded).unwrap(), wire);
        assert!(Context::read(r#"{"source":{"kind":"none"},"roles":[]}"#, None).is_err());
        assert!(Context::read(&" ".repeat(WIRE_LIMIT + 1), None).is_err());
    }

    #[test]
    fn the_same_context_rules_bind_provider_roles_and_intake_identity() {
        let id = "11111111-2222-4333-8444-555555555555";
        let good = json!({
            "source": {"kind":"intake","dev":"1","ino":"2"},
            "roles":["codex-sessions"],
            "conversation":{"nativeId":id,"relative":["sessions",format!("run-{id}.jsonl")],"sha256":"a".repeat(64)},
        });
        assert!(Context::read(&good.to_string(), None).is_ok());
        assert!(Context::read(&good.to_string(), Some(Provider::Openai)).is_ok());
        assert_eq!(
            Context::read(&good.to_string(), Some(Provider::Anthropic)),
            Err("context-provider")
        );

        let mut invalid = good.clone();
        invalid["conversation"]["relative"] = json!(["sessions", "..", format!("run-{id}.jsonl")]);
        assert_eq!(
            Context::read(&invalid.to_string(), None),
            Err("context-conversation")
        );
        invalid = good;
        invalid["source"]["ino"] = json!("0");
        assert_eq!(
            Context::read(&invalid.to_string(), None),
            Err("identity-decimal")
        );
    }
}
