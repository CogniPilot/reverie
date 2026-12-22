//! Interpret observations for an owner's stock provider sign-in.
mod screen;
#[cfg(test)]
mod tests;

pub use screen::{Screen, parse_screen};
use serde::{Deserialize, Serialize};

pub const ACCOUNTS_PATH: &str = "/api/plans/accounts/";
pub const LOGINS_PATH: &str = "/api/plans/logins/";
pub const BATCH_PATH: &str = "/api/plans/login-all";
pub const REQUEST_SECONDS: u64 = 45;
pub const BATCH_REQUEST_SECONDS: u64 = 180;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Starting,
    AwaitingUser,
    Verifying,
    SignedIn,
    Failed,
    Timeout,
    Cancelled,
}

impl State {
    pub fn terminal(self) -> bool {
        matches!(
            self,
            Self::SignedIn | Self::Failed | Self::Timeout | Self::Cancelled
        )
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub state: State,
    pub message: String,
    pub code_submitted: bool,
}

impl Snapshot {
    pub fn starting() -> Self {
        Self {
            state: State::Starting,
            message: "Starting the sign-in…".into(),
            code_submitted: false,
        }
    }

    pub fn cancel(&mut self) {
        if !self.state.terminal() {
            self.state = State::Cancelled;
            self.message = "Sign-in cancelled".into();
        }
    }

    pub fn update(&mut self, input: Inputs) {
        if !self.state.terminal() {
            (self.state, self.message) = input.decision(self.code_submitted);
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub logged_in: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub who: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Inputs {
    pub screen: Screen,
    pub credentials_changed: bool,
    pub status: Option<Status>,
    pub now: u64,
    pub deadline: u64,
}

impl Inputs {
    fn decision(&self, code_submitted: bool) -> (State, String) {
        if let Some(status) = self.status.as_ref().filter(|status| {
            status.logged_in && (self.credentials_changed || self.screen.exit_code == Some(0))
        }) {
            return (
                State::SignedIn,
                status
                    .who
                    .as_deref()
                    .filter(|who| !who.is_empty())
                    .map_or_else(|| "Signed in".into(), |who| format!("Signed in as {who}")),
            );
        }
        if let Some(exit) = self.screen.exit_code {
            return self.finished(exit, code_submitted);
        }
        if self.now >= self.deadline {
            return (
                State::Timeout,
                "Sign-in timed out. Start it again when you are ready.".into(),
            );
        }
        if self.credentials_changed || code_submitted {
            return verifying();
        }
        if self
            .screen
            .url
            .as_deref()
            .is_some_and(|url| !url.is_empty())
        {
            let message = if self
                .screen
                .code
                .as_deref()
                .is_some_and(|code| !code.is_empty())
            {
                "Open the link, sign in, and enter the code shown here."
            } else {
                "Open the link, sign in, then paste the code it shows you here."
            };
            return (State::AwaitingUser, message.into());
        }
        let starting = Snapshot::starting();
        (starting.state, starting.message)
    }

    fn finished(&self, exit: u32, code_submitted: bool) -> (State, String) {
        if matches!(exit, 126 | 127) {
            return (State::Failed, concat!(
                "Sign-in could not start: the provider CLI is missing or not executable in this runtime. ",
                "Try again after first-start installation, or run reverie-install-clis.",
            ).into());
        }
        if exit == 0 && self.status.is_none() {
            return verifying();
        }
        let message = match (code_submitted, self.screen.error.as_deref().filter(|error| !error.is_empty())) {
            (true, Some(error)) =>
                format!("That code was refused or has expired ({error}). Try again with a fresh code."),
            (false, Some(error)) => format!("Sign-in failed: {error}"),
            (true, None) =>
                "Sign-in did not complete: the code was refused or expired. Try again with a fresh code.".into(),
            (false, None) => "Sign-in did not complete: it was declined or closed. Try again.".into(),
        };
        (State::Failed, message)
    }
}

fn verifying() -> (State, String) {
    (State::Verifying, "Checking the sign-in…".into())
}

/// Only this character set is sent literally to the provider's waiting pane.
pub fn authorization_code(raw: &str) -> Option<&str> {
    let trimmed = raw.trim_matches(screen::is_space);
    ((8..=1024).contains(&trimmed.len())
        && trimmed
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"#_.~+/=-".contains(&byte)))
    .then_some(trimmed)
}
