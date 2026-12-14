//! Apply authenticator setup and maintenance to the admitted browser account.
use super::{Accounts, CHANGED, LOCK_WAIT, Problem, admit, now_ms, signin, store};
use crate::owner_identity::CurrentStatus;
use reverie_store::owner_account::{
    audit::CredentialEvent,
    manage_factor::{
        Enrollment, Outcome,
        browser::{self, Attempt, Change, Input},
    },
};
use serde::Serialize;

#[derive(Serialize)]
#[serde(untagged)]
pub(in crate::office_http) enum Changed {
    Enrollment(Enrollment),
    Recovery {
        #[serde(rename = "recoveryCodes")]
        codes: Vec<String>,
    },
    Removed {
        #[serde(rename = "twoFactor")]
        enabled: bool,
    },
}

impl Accounts {
    pub(in crate::office_http) fn change_factor(
        &mut self,
        browser: CurrentStatus,
        change: Change,
        input: Input,
    ) -> Result<Changed, Problem> {
        self.require_live(&browser.ticket)?;
        let account = store(signin::current(&self.root, browser.scope.clone()))?
            .filter(|account| account.revision == browser.account.revision && !account.must_change)
            .ok_or(CHANGED)?;
        let bucket = browser.ticket.retry_bucket();
        admit(&account, &bucket)?;
        let attempt = Attempt {
            expected: &account.revision,
            active: account.authenticator.as_ref(),
            now_ms: now_ms(),
            retry_bucket: &bucket,
            change,
            input,
        };
        let mut fence = None;
        let receipt = store(browser::apply(&account.path, LOCK_WAIT, attempt, || {
            let sessions = self.sessions.blocking_lock();
            if !sessions.browser_is_live(&browser.ticket, now_ms()) {
                return false;
            }
            if browser.scope != "owner"
                && !signin::current(&self.root, browser.scope.clone())
                    .is_ok_and(|current| current.is_some_and(|current| account.unchanged(&current)))
            {
                return false;
            }
            fence = Some(sessions);
            true
        }))?;
        drop(fence);
        let reason = match receipt {
            Outcome::WrongPassword => "bad_password",
            Outcome::BadCode => "bad_code",
            Outcome::ReusedCode => "reused_code",
            outcome => return self.factor_response(outcome, &browser.scope),
        };
        Err(self.failed(
            &account,
            &bucket,
            bad_factor(change, reason),
            Problem::new(401, "Wrong credentials"),
        )?)
    }

    fn factor_response(&self, outcome: Outcome, scope: &str) -> Result<Changed, Problem> {
        let (response, audit) = match outcome {
            Outcome::Begun(enrollment) => return Ok(Changed::Enrollment(enrollment)),
            Outcome::Confirmed { codes, replaced } => (
                Changed::Recovery { codes },
                if replaced {
                    CredentialEvent::TotpReplaced
                } else {
                    CredentialEvent::TotpEnabled
                },
            ),
            Outcome::Rotated { codes } => (
                Changed::Recovery { codes },
                CredentialEvent::RecoveryRegenerated,
            ),
            Outcome::Disabled => (
                Changed::Removed { enabled: false },
                CredentialEvent::TotpDisabled,
            ),
            Outcome::Changed => {
                return Err(Problem::new(
                    409,
                    "The owner account or authenticator changed; try again",
                ));
            }
            Outcome::NeedsCode => {
                return Err(Problem::new(
                    400,
                    "Enter a code from your current authenticator to replace it",
                ));
            }
            Outcome::NotEnabled => return Err(Problem::new(400, "Two-factor is not enabled")),
            Outcome::RestartEnrollment => {
                return Err(Problem::new(400, "Start two-factor setup again"));
            }
            Outcome::WrongPassword | Outcome::BadCode | Outcome::ReusedCode => {
                return Err(Problem::UNAVAILABLE);
            }
        };
        self.audit(scope, audit);
        Ok(response)
    }
}

fn bad_factor(change: Change, reason: &'static str) -> CredentialEvent<'static> {
    match change {
        Change::Begin => CredentialEvent::TotpReplaceFailed { reason },
        Change::Confirm => CredentialEvent::TotpEnrolFailed { reason },
        Change::Rotate => CredentialEvent::RecoveryRegenerateFailed { reason },
        Change::Disable => CredentialEvent::TotpDisableFailed { reason },
    }
}
