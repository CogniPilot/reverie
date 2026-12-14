//! Coordinate installed account verification, retries, and browser issuance.
use super::{
    Problem,
    setup::{Attempts, CLAIMED, Gate},
};
use crate::owner_identity::{CurrentStatus, now_ms};
use reverie_owner_sessions::OfficeSessions;
use reverie_store::owner_account::{
    audit::{self, CredentialEvent},
    challenge::Challenges,
    devices,
    office_identity::signin::{self, Candidate},
    retry, setup,
};
use std::{net::IpAddr, path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::Mutex;

const LOCK_WAIT_MS: u64 = 500;
const LOCK_WAIT: Duration = Duration::from_millis(LOCK_WAIT_MS);
const CHANGED: Problem = Problem::new(409, "The owner account or authenticator changed; try again");
const ACCESS_CHANGING: Problem =
    Problem::new(429, "Account access is changing; sign in again shortly");

mod board;
mod credentials;
pub(super) mod factors;
pub(super) mod login;
pub(super) mod roster;

pub(super) struct Accounts {
    pub(super) root: PathBuf,
    sessions: Arc<Mutex<OfficeSessions>>,
    challenges: Challenges,
    setup: Gate,
    setup_attempts: Attempts,
}

impl Accounts {
    pub(super) fn new(root: PathBuf, sessions: Arc<Mutex<OfficeSessions>>, setup: Gate) -> Self {
        Self {
            root,
            sessions,
            challenges: Challenges::default(),
            setup,
            setup_attempts: Attempts::default(),
        }
    }

    pub(super) fn setup(
        &mut self,
        input: setup::Input,
        source: Option<IpAddr>,
    ) -> Result<String, Problem> {
        if !self.setup.available(&self.root) {
            return Err(CLAIMED);
        }
        self.setup_attempts.admit(source)?;
        let request = setup::Request {
            input,
            now_ms: now_ms(),
        };
        let receipt =
            setup::claim_primary(&self.root, LOCK_WAIT, &request, || self.setup.may_open());
        match store(receipt)? {
            setup::Receipt::Claimed { account_id } => {
                self.setup.close();
                self.audit("owner", CredentialEvent::OwnerSetup { ip: source });
                let revision = setup::revision(account_id);
                let account = store(signin::current(&self.root, "owner".to_owned()))?
                    .filter(|account| account.revision == revision)
                    .ok_or(CHANGED)?;
                self.issue(&account)
            }
            setup::Receipt::AlreadyClaimed => {
                self.setup.close();
                Err(CLAIMED)
            }
            setup::Receipt::InvalidUsername => Err(Problem::new(
                400,
                "Usernames are 2-32 of a-z 0-9 _ - and start alphanumeric",
            )),
            setup::Receipt::PasswordMismatch => {
                Err(Problem::new(400, "The two passwords must match"))
            }
            setup::Receipt::Weak { reason } => Err(Problem::new(400, reason.message())),
        }
    }

    pub(super) fn revoke_device(
        &self,
        browser: CurrentStatus,
        id: String,
        source: Option<IpAddr>,
    ) -> Result<(), Problem> {
        let account = store(signin::current(&self.root, browser.scope.clone()))?
            .filter(|account| account.revision == browser.account.revision && !account.must_change)
            .ok_or(CHANGED)?;
        let request = devices::Request::new(
            account.revision.clone(),
            now_ms(),
            devices::Action::Revoke { id: id.clone() },
        );
        let mut fence = None;
        let receipt = store(devices::dispatch_if(
            &account.path,
            LOCK_WAIT,
            &request,
            || {
                fence = self.commit_session(&browser, &account);
                fence.is_some()
            },
        ))?;
        drop(fence);
        match receipt {
            devices::Receipt::Revoked => {
                self.audit(
                    &browser.scope,
                    CredentialEvent::DeviceRevoked {
                        device: &id,
                        ip: source,
                    },
                );
                Ok(())
            }
            devices::Receipt::Absent => Err(Problem::new(404, "No such device")),
            devices::Receipt::Changed => Err(CHANGED),
            _ => Err(Problem::UNAVAILABLE),
        }
    }

    fn issue(&self, account: &Candidate) -> Result<String, Problem> {
        let mut sessions = self.sessions.blocking_lock();
        if sessions.access_changing(&account.scope) {
            return Err(ACCESS_CHANGING);
        }
        store(sessions.issue_browser(&account.scope, now_ms(), account.session()))?.ok_or(
            Problem::new(
                429,
                "Too many active sign-ins; sign out another browser or sign out everywhere",
            ),
        )
    }

    fn audit(&self, scope: &str, event: CredentialEvent<'_>) {
        let _ = audit::append_credential(&self.root, scope, now_ms(), event);
    }

    fn failed(
        &self,
        account: &Candidate,
        bucket: &str,
        event: CredentialEvent<'_>,
        problem: Problem,
        source: Option<IpAddr>,
    ) -> Result<Problem, Problem> {
        match retry(account, bucket, retry::Action::Failure)? {
            retry::Receipt::Failed { lockout } => {
                self.audit(&account.scope, event);
                if let Some(lockout) = lockout
                    && let Ok(event) = lockout.audit_event(bucket, source)
                {
                    self.audit(&account.scope, event);
                }
                Ok(problem)
            }
            retry::Receipt::Changed => Err(CHANGED),
            _ => Err(Problem::UNAVAILABLE),
        }
    }
}

fn retry(
    account: &Candidate,
    bucket: &str,
    action: retry::Action,
) -> Result<retry::Receipt, Problem> {
    store(retry::dispatch(
        &account.path,
        LOCK_WAIT,
        &retry::Request::new(&account.revision, bucket.to_owned(), now_ms(), action),
    ))
}

fn admit(account: &Candidate, bucket: &str) -> Result<(), Problem> {
    match retry(account, bucket, retry::Action::Admit)? {
        retry::Receipt::Admitted => Ok(()),
        retry::Receipt::Deferred {
            retry_after_seconds,
            locked,
        } => Err(Problem::retry(locked, retry_after_seconds)),
        retry::Receipt::Changed => Err(CHANGED),
        _ => Err(Problem::UNAVAILABLE),
    }
}

fn store<T>(result: Result<T, impl std::error::Error>) -> Result<T, Problem> {
    result.map_err(|_| Problem::UNAVAILABLE)
}
