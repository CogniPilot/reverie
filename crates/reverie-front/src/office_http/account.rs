//! Coordinate installed account verification, retries, and browser issuance.
use super::{
    Problem,
    setup::{Attempts, CLAIMED, Gate},
};
use crate::owner_identity::{CurrentStatus, now_ms};
use reverie_contracts::js_json::{self, Value};
use reverie_core::chat_message::trim;
use reverie_owner_sessions::OfficeSessions;
use reverie_store::owner_account::{
    audit::{self, CredentialEvent},
    challenge::{self, Challenges},
    devices,
    factor::{Factor, Outcome},
    login,
    office_identity::signin::{self, Candidate},
    password, retry, setup,
};
use serde::{Deserialize, Deserializer};
use serde_json::value::RawValue;
use std::{net::IpAddr, path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::Mutex;
use zeroize::{Zeroize, Zeroizing};

const LOCK_WAIT_MS: u64 = 500;
const LOCK_WAIT: Duration = Duration::from_millis(LOCK_WAIT_MS);
const LOOPBACK: &str = "src:loopback";
const EXPIRED: Problem = Problem::new(401, "The sign-in expired; enter the password again");
const CHANGED: Problem = Problem::new(409, "The owner account or authenticator changed; try again");
const INVALID: Problem = Problem::new(401, "Incorrect username, password, or code");

mod credentials;
pub(super) mod factors;

#[derive(Deserialize)]
pub(super) struct Password {
    #[serde(deserialize_with = "wire_units")]
    username: Vec<u16>,
    #[serde(deserialize_with = "wire_units")]
    password: Vec<u16>,
}

fn wire_units<'de, D: Deserializer<'de>>(de: D) -> Result<Vec<u16>, D::Error> {
    use serde::de::Error as _;
    let value = Box::<RawValue>::deserialize(de)?;
    match js_json::parse(value.get(), 1) {
        Ok(Value::String(units)) => Ok(units),
        _ => Err(D::Error::custom("Expected an Office credential string")),
    }
}

impl Drop for Password {
    fn drop(&mut self) {
        self.password.zeroize();
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SecondFactor {
    challenge: String,
    code: Option<String>,
    recovery_code: Option<String>,
    #[serde(default)]
    remember: bool,
    label: Option<Box<RawValue>>,
}

impl Drop for SecondFactor {
    fn drop(&mut self) {
        self.code.zeroize();
        self.recovery_code.zeroize();
    }
}

impl SecondFactor {
    fn proof(&mut self) -> Result<(Factor, String), Problem> {
        if let Some(code) = self.code.take() {
            let code = Zeroizing::new(code);
            return Ok((Factor::Totp, js_prefix(&code, 16).trim().to_owned()));
        }
        self.recovery_code
            .take()
            .map(|code| {
                let code = Zeroizing::new(code);
                (Factor::Recovery, js_prefix(&code, 32))
            })
            .ok_or(Problem::new(
                400,
                "Give a code from the authenticator app or a recovery code",
            ))
    }

    fn device_label(&self) -> Result<Option<Box<RawValue>>, Problem> {
        if !self.remember {
            return Ok(None);
        }
        let label = self
            .label
            .as_deref()
            .and_then(|value| js_json::parse(value.get(), 1).ok());
        let mut text = String::new();
        match label {
            Some(Value::String(label)) if !label.is_empty() => {
                js_json::quote(&mut text, &label[..label.len().min(80)]);
            }
            _ => text.push_str(r#""Device""#),
        }
        RawValue::from_string(text)
            .map(Some)
            .map_err(|_| Problem::UNAVAILABLE)
    }
}

pub(super) enum Login {
    Challenge(String),
    Session {
        token: String,
        restricted: bool,
        device: Option<String>,
    },
}

pub(super) struct Accounts {
    root: PathBuf,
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

    pub(super) fn password(
        &mut self,
        input: Password,
        cookie: Option<String>,
    ) -> Result<Login, Problem> {
        let _ = self.setup.available(&self.root);
        let username =
            String::from_utf16_lossy(trim(&input.username[..input.username.len().min(64)]))
                .to_lowercase();
        let account = store(signin::select(&self.root, &username))?
            .ok_or(Problem::new(401, "Sign in first"))?;
        let bucket = match &cookie {
            Some(value) => store(login::lookup_device(
                &account.path,
                &login::DeviceLookup::new(account.revision.clone(), value.clone(), now_ms()),
            ))?
            .map_or_else(|| LOOPBACK.to_owned(), |id| format!("dev:{id}")),
            None => LOOPBACK.to_owned(),
        };
        let request = login::Request::new(
            account.revision.clone(),
            username,
            cookie,
            bucket.clone(),
            now_ms(),
        );
        let password = Zeroizing::new(String::from_utf16_lossy(
            &input.password[..input.password.len().min(1024)],
        ));
        let decision = store(login::authenticate(
            &account.path,
            LOCK_WAIT,
            &request,
            |record| password::verify_installed(password.as_bytes(), record),
        ))?;
        match decision {
            login::Receipt::Deferred {
                retry_after_seconds,
                locked,
            } => Err(Problem::retry(locked, retry_after_seconds)),
            login::Receipt::Changed => Err(CHANGED),
            login::Receipt::Invalid => Err(self.failed(
                &account,
                &bucket,
                CredentialEvent::LoginFailed {
                    reason: "bad_credentials",
                },
                INVALID,
            )?),
            login::Receipt::Expired => {
                self.audit(&account.scope, CredentialEvent::OneTimePasswordExpired);
                Err(Problem::new(
                    401,
                    "The one-time password expired; ask the host for a new one",
                ))
            }
            login::Receipt::SecondFactor => self.issue_challenge(&account, bucket),
            login::Receipt::Verified { remembered, .. } => {
                self.finish(&account, &bucket, None, remembered, None)
            }
        }
    }

    fn issue_challenge(&mut self, account: &Candidate, bucket: String) -> Result<Login, Problem> {
        self.current(account)?;
        match self.challenge(account, challenge::Action::Issue { bucket })? {
            challenge::Receipt::Issued { challenge } => {
                self.audit(
                    &account.scope,
                    CredentialEvent::PasswordOkSecondFactorRequired,
                );
                Ok(Login::Challenge(challenge))
            }
            challenge::Receipt::Changed => Err(CHANGED),
            challenge::Receipt::Full => Err(Problem::new(
                429,
                "Too many pending sign-ins; try again later",
            )),
            _ => Err(Problem::UNAVAILABLE),
        }
    }

    pub(super) fn second_factor(&mut self, mut input: SecondFactor) -> Result<Login, Problem> {
        let (factor, code) = input.proof()?;
        let challenge = js_prefix(&input.challenge, 128);
        let challenge::Receipt::Route { subject } = self.challenges.resolve(&challenge, now_ms())
        else {
            return Err(EXPIRED);
        };
        let account = store(signin::current(&self.root, subject))?.ok_or(EXPIRED)?;
        let action = challenge::Action::Inspect {
            challenge: challenge.clone(),
        };
        let challenge::Receipt::Active { bucket } = self.challenge(&account, action)? else {
            return Err(EXPIRED);
        };
        admit(&account, &bucket)?;
        match self.challenge(
            &account,
            challenge::Action::Verify {
                challenge,
                factor,
                code,
            },
        )? {
            challenge::Receipt::Verified {
                result: Outcome::Accepted,
            } => self.finish(
                &account,
                &bucket,
                input.device_label()?,
                false,
                Some(match factor {
                    Factor::Totp => "totp",
                    Factor::Recovery => "recovery",
                }),
            ),
            challenge::Receipt::Verified {
                result: Outcome::Changed,
            } => Err(CHANGED),
            challenge::Receipt::Verified { result } => Err(self.failed(
                &account,
                &bucket,
                CredentialEvent::SecondFactorFailed {
                    reason: if result == Outcome::ReusedCode {
                        "reused_code"
                    } else {
                        "bad_code"
                    },
                },
                INVALID,
            )?),
            challenge::Receipt::Expired => Err(EXPIRED),
            _ => Err(Problem::UNAVAILABLE),
        }
    }

    fn challenge(
        &mut self,
        account: &Candidate,
        action: challenge::Action,
    ) -> Result<challenge::Receipt, Problem> {
        store(self.challenges.dispatch(challenge::Request::new(
            account.scope.clone(),
            account.path.clone(),
            account.revision.clone(),
            now_ms(),
            LOCK_WAIT_MS,
            action,
        )))
    }

    fn current(&self, account: &Candidate) -> Result<Candidate, Problem> {
        store(signin::current(&self.root, account.scope.clone()))?
            .filter(|current| account.unchanged(current))
            .ok_or(CHANGED)
    }

    fn finish(
        &self,
        account: &Candidate,
        bucket: &str,
        label: Option<Box<RawValue>>,
        remembered: bool,
        method: Option<&'static str>,
    ) -> Result<Login, Problem> {
        match retry(account, bucket, retry::Action::Success)? {
            retry::Receipt::Cleared => {}
            retry::Receipt::Changed => return Err(CHANGED),
            _ => return Err(Problem::UNAVAILABLE),
        }
        let current = self.current(account)?;
        let token = self.issue(&current)?;
        let device = match label.map(|label| remember(account, label)).transpose() {
            Ok(device) => device,
            Err(problem) => {
                self.sessions.blocking_lock().revoke_browser(&token);
                return Err(problem);
            }
        };
        self.audit(
            &current.scope,
            CredentialEvent::LoginOk {
                restricted: current.must_change,
                remembered: remembered || device.is_some(),
                method,
            },
        );
        Ok(Login::Session {
            token,
            restricted: current.must_change,
            device,
        })
    }

    fn issue(&self, account: &Candidate) -> Result<String, Problem> {
        store(self.sessions.blocking_lock().issue_browser(
            &account.scope,
            now_ms(),
            account.session(),
        ))?
        .ok_or(Problem::retry(false, 1))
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
    ) -> Result<Problem, Problem> {
        match retry(account, bucket, retry::Action::Failure)? {
            retry::Receipt::Failed { lockout } => {
                self.audit(&account.scope, event);
                if let Some(lockout) = lockout
                    && let Ok(event) = lockout.audit_event(bucket)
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

fn remember(account: &Candidate, label: Box<RawValue>) -> Result<String, Problem> {
    let active = account.authenticator.clone().ok_or(CHANGED)?;
    let request = devices::Request::new(
        account.revision.clone(),
        now_ms(),
        devices::Action::Remember { active, label },
    );
    match store(devices::dispatch(&account.path, LOCK_WAIT, &request))? {
        devices::Receipt::Remembered { cookie, .. } => Ok(cookie),
        devices::Receipt::Full => Err(Problem::new(
            409,
            "Too many remembered devices; revoke some first",
        )),
        devices::Receipt::Changed => Err(CHANGED),
        _ => Err(Problem::UNAVAILABLE),
    }
}

fn js_prefix(text: &str, length: usize) -> String {
    String::from_utf16_lossy(&text.encode_utf16().take(length).collect::<Vec<_>>())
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
