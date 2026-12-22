use super::*;

pub(super) struct Material {
    pub(super) context: Value,
    pub(super) projection_digest: Value,
    pub(super) context_digest: Value,
}

impl Material {
    pub(super) fn new(target: &Object) -> Result<Self> {
        let provider = field(target, "provider")?;
        let context = if provider == text("anthropic") {
            maximum_context(true)
        } else if provider == text("openai") {
            maximum_context(false)
        } else {
            return Err(INVALID);
        };
        let material = value!(
            "version" => number(1.0), "purpose" => text("reverie-plan-material-v1"),
            "operationId" => field(target, "operationId")?, "sessionId" => field(target, "sessionId")?,
            "provider" => provider, "accountId" => field(target, "accountId")?,
            "authDigest" => hex(), "context" => context.clone(),
        );
        Ok(Self {
            projection_digest: text(&digest_value(&material)),
            context_digest: text(&digest_value(&context)),
            context,
        })
    }
}

/// Quotes reach twice their allowed UTF-8 size when escaped. The maximum
/// number of components and the required native filename bound the array.
fn maximum_context(claude: bool) -> Value {
    const NATIVE: &str = "ffffffff-ffff-4fff-8fff-ffffffffffff";
    let (prefix, filename, roles): (_, _, &[_]) = if claude {
        (
            "projects",
            format!("{NATIVE}.jsonl"),
            &["claude-projects", "claude-instructions"],
        )
    } else {
        (
            "sessions",
            format!("-{NATIVE}.jsonl"),
            &["codex-sessions", "codex-history", "codex-instructions"],
        )
    };
    let quoted = 4096 - 32 - prefix.len() - filename.len();
    let mut relative = vec![text(prefix)];
    relative.extend(
        (0..30).map(|index| text(&"\"".repeat(quoted / 30 + usize::from(index < quoted % 30)))),
    );
    relative.push(text(&filename));
    value!(
        "source" => value!("kind" => text("home"),
            "relative" => Value::Array(vec![text(&"\"".repeat(127)); 32]),
            "dev" => text("18446744073709551615"), "ino" => text("18446744073709551615")),
        "roles" => Value::Array(roles.iter().map(|role| text(role)).collect()),
        "conversation" => value!("nativeId" => text(NATIVE), "relative" => Value::Array(relative), "sha256" => hex()),
    )
}
