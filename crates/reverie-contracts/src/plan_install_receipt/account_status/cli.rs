//! Provider sign-in output is evidence only after the caller checks the
//! process exit and the identity of the selected account.
use super::Provider;
use serde::Deserialize;
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginState {
    SignedIn,
    SignedOut,
    Unavailable,
    Error,
}

impl LoginState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SignedIn => "signed-in",
            Self::SignedOut => "signed-out",
            Self::Unavailable => "unavailable",
            Self::Error => "error",
        }
    }
}

pub fn arguments(provider: Provider) -> &'static [&'static str] {
    match provider {
        Provider::Anthropic => &["auth", "status", "--json"],
        Provider::Openai => &["login", "status"],
    }
}

/// Retain the usage reader's status vocabulary, including a signed-out CLI exit.
pub fn classify(provider: Provider, success: bool, stdout: &[u8], stderr: &[u8]) -> LoginState {
    if provider == Provider::Anthropic
        && let Some(state) = claude_profile_state(success, stdout)
    {
        return state;
    }
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(stdout),
        String::from_utf8_lossy(stderr)
    )
    .to_ascii_lowercase();
    if text.contains("not logged in") {
        return LoginState::SignedOut;
    }
    if success && provider == Provider::Openai {
        return if text.contains("logged in") {
            LoginState::SignedIn
        } else {
            LoginState::SignedOut
        };
    }
    LoginState::Error
}

fn claude_profile_state(success: bool, stdout: &[u8]) -> Option<LoginState> {
    let body = serde_json::from_slice::<Value>(stdout).ok()?;
    match (success, body["loggedIn"].as_bool()) {
        (true, Some(true)) => Some(LoginState::SignedIn),
        (true, _) if !body.is_null() => Some(LoginState::SignedOut),
        (false, Some(false)) => Some(LoginState::SignedOut),
        _ => None,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeStatus {
    logged_in: bool,
    api_provider: String,
    auth_method: String,
}

/// Check the stock-provider shape shared by the Office and prepared laptops.
/// The caller must first confirm a successful process exit.
pub fn authenticated(provider: Provider, stdout: &[u8], stderr: &[u8]) -> bool {
    match provider {
        Provider::Anthropic => serde_json::from_slice::<ClaudeStatus>(stdout).is_ok_and(|status| {
            status.logged_in
                && status.api_provider == "firstParty"
                && !status.auth_method.is_empty()
        }),
        Provider::Openai => codex_status(stdout) || codex_status(stderr),
    }
}

fn codex_status(bytes: &[u8]) -> bool {
    const LOGGED_IN: &str = "Logged in";
    String::from_utf8_lossy(bytes)
        .split(['\n', '\r', '\u{2028}', '\u{2029}'])
        .any(|line| {
            let Some((prefix, suffix)) = line.split_at_checked(LOGGED_IN.len()) else {
                return false;
            };
            prefix.eq_ignore_ascii_case(LOGGED_IN)
                && suffix
                    .chars()
                    .next()
                    .is_none_or(|c| c.is_whitespace() || c == '\u{feff}')
        })
}
