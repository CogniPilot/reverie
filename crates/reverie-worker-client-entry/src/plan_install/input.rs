use super::{Failure, Result};
use reverie_contracts::plan_install_receipt::source_context;
pub(super) use reverie_contracts::plan_install_receipt::{
    Provider,
    material::{AUTH_LIMIT, Material, Payload, WIRE_LIMIT, context_digest, digest},
    source_context::{
        Context, Conversation, Role, Source, component, relative, valid_digest, valid_uuid,
    },
};

pub(super) fn decimal(value: &str, positive: bool) -> Result<u64> {
    source_context::decimal(value, positive).map_err(Failure::refused)
}

impl From<reverie_contracts::plan_install_receipt::material::Error> for Failure {
    fn from(error: reverie_contracts::plan_install_receipt::material::Error) -> Self {
        Self::refused(error.phase())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn input() -> Payload {
        Payload {
            version: 1,
            purpose: "reverie-plan-install-v1".into(),
            operation_id: "11111111-1111-4111-8111-111111111111".into(),
            session_id: "22222222-2222-4222-8222-222222222222".into(),
            container_id: "c".repeat(64),
            provider: Provider::Anthropic,
            account_id: "synthetic-account-b".into(),
            auth: r#"{"syntheticAccount":"B","paid":false}"#.into(),
            identity: format!("synthetic.{}", "a".repeat(64)),
            context: Context {
                source: Source::None,
                roles: vec![],
                conversation: None,
            },
        }
    }
    #[test]
    fn exact_canonical_payload_and_hash_bind_secret_bytes() {
        let input = input();
        let bytes = serde_json::to_vec(&input).unwrap();
        let expected = digest(&bytes);
        assert!(Payload::parse(&bytes, &expected).is_ok());
        assert!(Payload::parse(&[bytes.clone(), b"\n".to_vec()].concat(), &expected).is_ok());
        assert!(Payload::parse(&serde_json::to_vec_pretty(&input).unwrap(), &expected).is_err());
        let mut changed = input;
        changed.auth = r#"{"syntheticAccount":"A","paid":false}"#.into();
        assert!(Payload::parse(&serde_json::to_vec(&changed).unwrap(), &expected).is_err());
        assert!(Payload::parse(&bytes, &"0".repeat(64)).is_err());
        assert!(Payload::parse(&[bytes, b"\n\n".to_vec()].concat(), &expected).is_err());
    }
    #[test]
    fn closed_roles_refuse_paths_provider_confusion_and_unknown_fields() {
        for role in [
            Role::CodexSessions,
            Role::CodexHistory,
            Role::CodexInstructions,
        ] {
            let mut value = input();
            value.context = Context {
                source: Source::Home {
                    relative: vec![".claude".into()],
                    dev: "1".into(),
                    ino: "2".into(),
                },
                roles: vec![role],
                conversation: None,
            };
            assert!(value.validate().is_err());
        }
        for name in [
            "",
            ".",
            "..",
            "/elsewhere",
            "a/b",
            "a\\b",
            "bad\nname",
            "bad\0name",
        ] {
            assert!(!component(name));
        }
        let mut raw = serde_json::to_value(input()).unwrap();
        raw["command"] = serde_json::json!("never execute");
        assert!(serde_json::from_value::<Payload>(raw).is_err());
    }
    #[test]
    fn same_provider_history_requires_exact_native_file_and_digest() {
        let mut value = input();
        let native_id = "33333333-3333-4333-8333-333333333333";
        value.context = Context {
            source: Source::Home {
                relative: vec![".claude".into()],
                dev: "1".into(),
                ino: "2".into(),
            },
            roles: vec![Role::ClaudeProjects],
            conversation: Some(Conversation {
                native_id: native_id.into(),
                relative: vec![
                    "projects".into(),
                    "synthetic-workspace".into(),
                    format!("{native_id}.jsonl"),
                ],
                sha256: "b".repeat(64),
            }),
        };
        assert!(value.validate().is_ok());
        value.context.conversation.as_mut().unwrap().relative[2] = "different.jsonl".into();
        assert!(value.validate().is_err());
        value.context.conversation.as_mut().unwrap().relative[2] = format!("{native_id}.jsonl");
        value.context.roles.push(Role::ClaudeProjects);
        assert!(value.validate().is_err());
    }
    #[test]
    fn no_ambient_identity_or_unbounded_material() {
        for token in [
            String::new(),
            format!("synthetic.{}\n", "a".repeat(64)),
            "synthetic.extra.part".into(),
        ] {
            let mut value = input();
            value.identity = token;
            assert!(value.validate().is_err());
        }
        let mut value = input();
        value.auth = "x".repeat(AUTH_LIMIT + 1);
        assert!(value.validate().is_err());
        value.auth = "[]".into();
        assert!(value.validate().is_err());
        value.auth = "{}".into();
        value.account_id = "unsafe\nname".into();
        assert!(value.validate().is_err());
        assert!(decimal("01", false).is_err());
        assert!(decimal("0", true).is_err());
    }
}

#[cfg(test)]
mod role_contract_tests {
    use super::*;
    #[test]
    fn fixed_target_paths_are_provider_owned_and_never_settings_or_commands() {
        assert_eq!(Provider::Anthropic.directory(), "claude");
        assert_eq!(Provider::Anthropic.credential(), ".credentials.json");
        assert_eq!(Provider::Openai.directory(), "codex");
        assert_eq!(Provider::Openai.credential(), "auth.json");
        assert_eq!(Role::ClaudeProjects.filename(), "projects");
        assert!(Role::ClaudeProjects.is_directory());
        assert_eq!(Role::CodexSessions.filename(), "sessions");
        assert!(Role::CodexSessions.is_directory());
        for role in [
            Role::ClaudeInstructions,
            Role::CodexHistory,
            Role::CodexInstructions,
        ] {
            assert!(!role.is_directory());
            assert!(!role.filename().contains("settings"));
        }
    }
}
