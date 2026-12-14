//! Password, challenge and remembered-device sign-in for the Rust office.
use super::{
    ACCESS_CHANGING, Accounts, CHANGED, LOCK_WAIT, LOCK_WAIT_MS, Problem, admit, now_ms, retry,
    signin, store,
};
use reverie_contracts::js_json::{self, Value};
use reverie_core::chat_message::trim;
use reverie_owner_sessions::OfficeSessions;
use reverie_store::owner_account::{
    Policy,
    audit::CredentialEvent,
    challenge, devices,
    factor::{Factor, Outcome},
    login,
    office_identity::signin::Candidate,
    password, status,
};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;
use std::net::IpAddr;
use tokio::sync::{Mutex, MutexGuard};
use zeroize::{Zeroize, Zeroizing};

const LOOPBACK: &str = "src:loopback";
const EXPIRED: Problem = Problem::new(401, "The sign-in expired; enter the password again");
const INVALID: Problem = Problem::new(401, "Wrong credentials");

#[derive(Deserialize)]
pub(in crate::office_http) struct Password {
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
pub(in crate::office_http) struct SecondFactor {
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

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(in crate::office_http) enum Next {
    Done,
    ChangePassword,
    SecondFactor,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::office_http) struct DeviceCookie {
    pub(in crate::office_http) cookie: String,
    pub(in crate::office_http) max_age_seconds: u64,
}

#[derive(Serialize)]
pub(in crate::office_http) struct Login {
    pub(in crate::office_http) next: Next,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(in crate::office_http) challenge: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(in crate::office_http) session: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(in crate::office_http) device: Option<DeviceCookie>,
}

struct Verified {
    label: Option<Box<RawValue>>,
    remembered: bool,
    method: Option<&'static str>,
    source: Option<IpAddr>,
}

impl Accounts {
    pub(in crate::office_http) fn password(
        &mut self,
        input: Password,
        cookie: Option<String>,
        source: Option<IpAddr>,
    ) -> Result<Login, Problem> {
        let _ = self.setup.available(&self.root);
        let username =
            String::from_utf16_lossy(trim(&input.username[..input.username.len().min(64)]))
                .to_lowercase();
        let account = self.login_account(&username)?;
        self.require_sign_in_access(&account.scope)?;
        let bucket = login_bucket(&account, cookie.as_deref(), source)?;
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
        self.settle_password(&account, bucket, decision, source)
    }

    fn login_account(&self, username: &str) -> Result<Candidate, Problem> {
        let result = signin::select(&self.root, username).map_err(|_| {
            Problem::new(
                503,
                "The owner account file is unreadable; the host must repair it",
            )
        })?;
        if let Some(account) = result {
            return Ok(account);
        }
        let status = store(status::primary(&self.root, Policy::Off))?;
        let reason = if status.unclaimed {
            "No owner account yet; the host sets it up with `reverie owner bootstrap`"
        } else {
            "The owner account file is missing; the host must restore it"
        };
        Err(Problem::new(503, reason))
    }

    fn settle_password(
        &mut self,
        account: &Candidate,
        bucket: String,
        decision: login::Receipt,
        source: Option<IpAddr>,
    ) -> Result<Login, Problem> {
        self.require_sign_in_access(&account.scope)?;
        match decision {
            login::Receipt::Deferred {
                retry_after_seconds,
                locked,
            } => Err(Problem::retry(locked, retry_after_seconds)),
            login::Receipt::Changed => Err(CHANGED),
            login::Receipt::Invalid => Err(self.failed(
                account,
                &bucket,
                CredentialEvent::LoginFailed {
                    reason: "bad_credentials",
                    bucket: retry::audit_bucket(&bucket),
                    ip: source,
                },
                INVALID,
                source,
            )?),
            login::Receipt::Expired => {
                self.audit(
                    &account.scope,
                    CredentialEvent::OneTimePasswordExpired { ip: source },
                );
                Err(Problem::new(
                    401,
                    "The one-time password expired; ask the host for a new one",
                ))
            }
            login::Receipt::SecondFactor => self.issue_challenge(account, bucket, source),
            login::Receipt::Verified { remembered, .. } => self.finish(
                account,
                &bucket,
                Verified {
                    label: None,
                    remembered,
                    method: None,
                    source,
                },
            ),
        }
    }

    fn issue_challenge(
        &mut self,
        account: &Candidate,
        bucket: String,
        source: Option<IpAddr>,
    ) -> Result<Login, Problem> {
        self.current_login(account)?;
        match self.challenge(account, challenge::Action::Issue { bucket })? {
            challenge::Receipt::Issued { challenge } => {
                self.audit(
                    &account.scope,
                    CredentialEvent::PasswordOkSecondFactorRequired { ip: source },
                );
                Ok(Login {
                    next: Next::SecondFactor,
                    challenge: Some(challenge),
                    session: None,
                    device: None,
                })
            }
            challenge::Receipt::Changed => Err(CHANGED),
            challenge::Receipt::Full => Err(Problem::new(
                429,
                "Too many pending sign-ins; try again later",
            )),
            _ => Err(Problem::UNAVAILABLE),
        }
    }

    pub(in crate::office_http) fn second_factor(
        &mut self,
        mut input: SecondFactor,
        source: Option<IpAddr>,
    ) -> Result<Login, Problem> {
        let challenge = js_prefix(&input.challenge, 128);
        let challenge::Receipt::Route { subject } = self.challenges.resolve(&challenge, now_ms())
        else {
            return Err(EXPIRED);
        };
        self.require_sign_in_access(&subject)?;
        let account = store(signin::current(&self.root, subject))?.ok_or(EXPIRED)?;
        let action = challenge::Action::Inspect {
            challenge: challenge.clone(),
        };
        let challenge::Receipt::Active { bucket } = self.challenge(&account, action)? else {
            return Err(EXPIRED);
        };
        admit(&account, &bucket)?;
        let (factor, code) = input.proof()?;
        let label = input.device_label()?;
        let result = self.challenge(
            &account,
            challenge::Action::Verify {
                challenge,
                factor,
                code,
            },
        )?;
        self.require_sign_in_access(&account.scope)?;
        match result {
            challenge::Receipt::Verified {
                result: Outcome::Accepted,
            } => self.finish(
                &account,
                &bucket,
                Verified {
                    label,
                    remembered: false,
                    method: Some(match factor {
                        Factor::Totp => "totp",
                        Factor::Recovery => "recovery",
                    }),
                    source,
                },
            ),
            challenge::Receipt::Verified {
                result: Outcome::Changed,
            } => Err(CHANGED),
            challenge::Receipt::Verified { result } => Err(self.failed(
                &account,
                &bucket,
                CredentialEvent::SecondFactorFailed {
                    reason: match (factor, result) {
                        (Factor::Recovery, _) => "bad_recovery_code",
                        (Factor::Totp, Outcome::ReusedCode) => "reused_code",
                        (Factor::Totp, _) => "bad_code",
                    },
                    bucket: retry::audit_bucket(&bucket),
                    ip: source,
                },
                INVALID,
                source,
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
        let request = challenge::Request::new(
            account.scope.clone(),
            account.path.clone(),
            account.revision.clone(),
            now_ms(),
            LOCK_WAIT_MS,
            action,
        );
        let mut fence = None;
        let result = self.challenges.dispatch_if(request, || {
            fence = access_fence(&self.sessions, &account.scope);
            fence.is_some()
        });
        drop(fence);
        store(result)
    }

    fn require_sign_in_access(&self, scope: &str) -> Result<(), Problem> {
        access_fence(&self.sessions, scope)
            .map(drop)
            .ok_or(ACCESS_CHANGING)
    }

    fn current_login(&self, account: &Candidate) -> Result<Candidate, Problem> {
        self.require_sign_in_access(&account.scope)?;
        store(signin::current(&self.root, account.scope.clone()))?
            .filter(|current| {
                account.unchanged(current) && current.authenticator == account.authenticator
            })
            .ok_or(CHANGED)
    }

    fn finish(
        &self,
        account: &Candidate,
        bucket: &str,
        verified: Verified,
    ) -> Result<Login, Problem> {
        match retry(account, bucket, retry::Action::Success)? {
            retry::Receipt::Cleared => {}
            retry::Receipt::Changed => return Err(CHANGED),
            _ => return Err(Problem::UNAVAILABLE),
        }
        let current = self.current_login(account)?;
        let token = self.issue(&current)?;
        let result = verified
            .label
            .map(|label| self.remember(&current, label))
            .transpose();
        let device = match result {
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
                remembered: verified.remembered || device.is_some(),
                method: verified.method,
                ip: verified.source,
            },
        );
        let next = if current.must_change {
            Next::ChangePassword
        } else {
            Next::Done
        };
        Ok(Login {
            next,
            challenge: None,
            session: Some(token),
            device,
        })
    }

    fn remember(&self, account: &Candidate, label: Box<RawValue>) -> Result<DeviceCookie, Problem> {
        let active = account.authenticator.clone().ok_or(CHANGED)?;
        let request = devices::Request::new(
            account.revision.clone(),
            now_ms(),
            devices::Action::Remember { active, label },
        );
        let mut fence = None;
        let result = devices::dispatch_if(&account.path, LOCK_WAIT, &request, || {
            fence = access_fence(&self.sessions, &account.scope);
            fence.is_some()
        });
        drop(fence);
        match store(result)? {
            devices::Receipt::Remembered {
                cookie,
                max_age_seconds,
            } => Ok(DeviceCookie {
                cookie,
                max_age_seconds,
            }),
            devices::Receipt::Full => Err(Problem::new(
                409,
                "Too many remembered devices; revoke some first",
            )),
            devices::Receipt::Changed => Err(CHANGED),
            _ => Err(Problem::UNAVAILABLE),
        }
    }
}

fn access_fence<'a>(
    sessions: &'a Mutex<OfficeSessions>,
    scope: &str,
) -> Option<MutexGuard<'a, OfficeSessions>> {
    let sessions = sessions.blocking_lock();
    (!sessions.access_changing(scope)).then_some(sessions)
}

fn login_bucket(
    account: &Candidate,
    cookie: Option<&str>,
    source: Option<IpAddr>,
) -> Result<String, Problem> {
    let device = cookie
        .map(|cookie| {
            login::lookup_device(
                &account.path,
                &login::DeviceLookup::new(account.revision.clone(), cookie.to_owned(), now_ms()),
            )
        })
        .transpose();
    Ok(store(device)?
        .flatten()
        .map_or_else(|| source_bucket(source), |id| format!("dev:{id}")))
}

fn source_bucket(source: Option<IpAddr>) -> String {
    match source.map(|address| address.to_canonical()) {
        Some(address) if !address.is_loopback() => format!("src:{address}"),
        _ => LOOPBACK.to_owned(),
    }
}

fn js_prefix(text: &str, length: usize) -> String {
    String::from_utf16_lossy(&text.encode_utf16().take(length).collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_retry_keys_use_existing_ipv4_mapped_and_loopback_buckets() {
        let source = |value: &str| source_bucket(Some(value.parse().unwrap()));
        assert_eq!(source("::ffff:192.0.2.4"), "src:192.0.2.4");
        assert_eq!(source("192.0.2.4"), "src:192.0.2.4");
        assert_eq!(source("2001:db8::4"), "src:2001:db8::4");
        for loopback in ["127.0.0.1", "::ffff:127.0.0.5", "::1"] {
            assert_eq!(source(loopback), LOOPBACK);
        }
    }
}
