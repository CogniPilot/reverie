//! Bind credential mutations and replacement cookies to the admitted browser.
use super::{Accounts, CHANGED, LOCK_WAIT, Problem, admit, now_ms, signin, store};
use crate::owner_identity::CurrentStatus;
use reverie_owner_sessions::{BrowserTicket, OfficeSessions};
use reverie_store::owner_account::{
    audit::CredentialEvent,
    credential_changes::{self, Input, Receipt, Request},
    office_identity::signin::Candidate,
};
use std::net::IpAddr;
use tokio::sync::MutexGuard;

const SIGN_IN: Problem = Problem::new(401, "Sign in first");

impl Accounts {
    pub(in crate::office_http) fn change_password(
        &mut self,
        browser: CurrentStatus,
        input: Input,
        device_cookie: Option<String>,
        source: Option<IpAddr>,
    ) -> Result<String, Problem> {
        self.require_live(&browser.ticket)?;
        let account = store(signin::current(&self.root, browser.scope.clone()))?
            .filter(|current| current.revision == browser.account.revision)
            .ok_or(CHANGED)?;
        if let Some(name) = input.requested_username()
            && !store(signin::username_available(
                &self.root,
                &browser.scope,
                &name,
            ))?
        {
            return Err(Problem::new(409, "That login username is already in use"));
        }
        let bucket = browser.ticket.retry_bucket();
        admit(&account, &bucket)?;
        let request = Request {
            expected: account.revision.clone(),
            input,
            now_ms: now_ms(),
            restricted: browser.restricted,
            device_cookie,
            bucket: bucket.clone(),
        };
        let mut fence = None;
        let result =
            credential_changes::change_password_if(&account.path, LOCK_WAIT, &request, || {
                fence = self.commit_session(&browser, &account);
                fence.is_some()
            });
        if !matches!(&result, Ok(Receipt::Updated { .. })) {
            drop(fence.take());
        }
        match store(result)? {
            Receipt::Updated { epoch, kept_device } => {
                let result =
                    self.replace_cookie(&browser, epoch, fence.ok_or(Problem::UNAVAILABLE)?);
                self.audit(
                    &browser.scope,
                    CredentialEvent::PasswordChanged {
                        kept_device,
                        ip: source,
                    },
                );
                result
            }
            Receipt::NeedsFactor => Err(Problem::new(
                400,
                "Enter a code from your authenticator app",
            )),
            Receipt::SamePassword => Err(Problem::new(
                400,
                "Choose a password different from the current one",
            )),
            Receipt::Weak { reason } => Err(Problem::new(400, reason.message())),
            Receipt::InvalidUsername => Err(Problem::new(
                400,
                "Usernames are 2-32 of a-z 0-9 _ - and start alphanumeric",
            )),
            refusal @ (Receipt::WrongPassword | Receipt::BadCode | Receipt::ReusedCode) => {
                let reason = match refusal {
                    Receipt::WrongPassword => "bad_current_password",
                    Receipt::ReusedCode => "reused_code",
                    _ => "bad_code",
                };
                Err(self.failed(
                    &account,
                    &bucket,
                    CredentialEvent::PasswordChangeFailed { reason, ip: source },
                    Problem::new(401, "Wrong credentials"),
                    source,
                )?)
            }
            Receipt::Changed => Err(CHANGED),
        }
    }

    pub(super) fn require_live(&self, ticket: &BrowserTicket) -> Result<(), Problem> {
        self.sessions
            .blocking_lock()
            .browser_is_live(ticket, now_ms())
            .then_some(())
            .ok_or(SIGN_IN)
    }

    fn replace_cookie(
        &self,
        browser: &CurrentStatus,
        epoch: u64,
        mut sessions: MutexGuard<'_, OfficeSessions>,
    ) -> Result<String, Problem> {
        sessions.clear_browser_scope(&browser.scope);
        let expected = browser.account.revision.with_epoch(epoch);
        let current = store(signin::current(&self.root, browser.scope.clone()))?
            .filter(|account| account.revision == expected && !account.must_change)
            .ok_or(CHANGED)?;
        store(sessions.issue_browser(&current.scope, now_ms(), current.session()))?
            .ok_or(Problem::retry(false, 1))
    }

    pub(super) fn commit_session(
        &self,
        browser: &CurrentStatus,
        account: &Candidate,
    ) -> Option<MutexGuard<'_, OfficeSessions>> {
        // An invitation can lose its roster grant during password verification.
        if browser.scope != "owner"
            && !signin::current(&self.root, browser.scope.clone())
                .is_ok_and(|current| current.is_some_and(|current| account.unchanged(&current)))
        {
            return None;
        }
        let sessions = self.sessions.blocking_lock();
        sessions
            .browser_is_live(&browser.ticket, now_ms())
            .then_some(sessions)
    }

    pub(in crate::office_http) fn sign_out_everywhere(
        &mut self,
        browser: CurrentStatus,
        source: Option<IpAddr>,
    ) -> Result<(), Problem> {
        self.require_live(&browser.ticket)?;
        let account = store(signin::current(&self.root, browser.scope.clone()))?.ok_or(CHANGED)?;
        let mut fence = None;
        if !store(credential_changes::sign_out_everywhere_if(
            &account.path,
            LOCK_WAIT,
            &browser.account.revision,
            || {
                fence = self.commit_session(&browser, &account);
                fence.is_some()
            },
        ))? {
            return Err(CHANGED);
        }
        let mut sessions = fence.ok_or(Problem::UNAVAILABLE)?;
        sessions.clear_browser_scope(&browser.scope);
        drop(sessions);
        self.audit(
            &browser.scope,
            CredentialEvent::LogoutEverywhere { ip: source },
        );
        Ok(())
    }
}
