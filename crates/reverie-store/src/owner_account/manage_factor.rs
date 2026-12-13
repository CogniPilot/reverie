//! Own enrollment, recovery-code rotation and authenticator removal as single account edits.
use super::{
    Operation,
    factor::{Authenticator, Step},
    invalid, recovery, totp, transact,
};
use crate::error::Result;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::value::{RawValue, to_raw_value};
use std::{borrow::Cow, path::Path, time::Duration};

const ENROLLMENT_TTL_MS: u64 = 10 * 60 * 1_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Request {
    expected: Expected,
    now_ms: u64,
    action: Action,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Expected {
    account_id: Option<String>,
    epoch: u64,
    active: Option<ActiveIdentity>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ActiveIdentity {
    secret: String,
    enabled_at: f64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", deny_unknown_fields, rename_all = "snake_case")]
enum Action {
    Begin {
        code: Option<String>,
    },
    Confirm {
        pending: Option<Pending<'static>>,
        code: String,
    },
    Rotate {
        code: String,
    },
    Disable {
        code: String,
    },
}

#[derive(Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Outcome {
    Begun { secret: String },
    Confirmed { codes: Vec<String>, replaced: bool },
    Rotated { codes: Vec<String> },
    Disabled,
    Changed,
    NeedsCode,
    BadCode,
    ReusedCode,
    NotEnabled,
    RestartEnrollment,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot<'a> {
    account_id: Option<String>,
    epoch: u64,
    #[serde(borrow)]
    totp: Option<Authenticator<'a>>,
    #[serde(borrow)]
    totp_pending: Option<Pending<'a>>,
}

impl Snapshot<'_> {
    fn matches(&self, expected: &Expected) -> bool {
        self.account_id == expected.account_id
            && self.epoch == expected.epoch
            && match (&self.totp, &expected.active) {
                (None, None) => true,
                (Some(actual), Some(expected)) => {
                    actual.secret == expected.secret && actual.enabled_at == expected.enabled_at
                }
                _ => false,
            }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Pending<'a> {
    secret: Cow<'a, str>,
    created_at: u64,
}

#[derive(Serialize)]
struct RecoveryHash<'a> {
    hash: &'a str,
}

type Fields = IndexMap<String, Box<RawValue>>;
type Edit = (Outcome, Option<Vec<u8>>);

fn set(fields: &mut Fields, name: &str, value: &impl Serialize) -> Result<()> {
    fields.insert(name.to_owned(), to_raw_value(value).map_err(|_| invalid())?);
    Ok(())
}

fn read_fields(input: &[u8]) -> Result<Fields> {
    serde_json::from_slice(input).map_err(|_| invalid())
}

fn commit(outcome: Outcome, fields: &Fields) -> Result<Edit> {
    let bytes = serde_json::to_vec(fields).map_err(|_| invalid())?;
    Ok((outcome, Some(bytes)))
}

fn set_step(fields: &mut Fields, step: u64) -> Result<()> {
    let raw = fields.get("totp").ok_or_else(invalid)?;
    let mut authenticator = read_fields(raw.get().as_bytes())?;
    set(&mut authenticator, "lastStep", &step)?;
    set(fields, "totp", &authenticator)
}

fn issue_codes(fields: &mut Fields) -> Result<Vec<String>> {
    let codes = recovery::issue()?;
    let hashes: Vec<_> = codes
        .iter()
        .map(|entry| RecoveryHash { hash: &entry.hash })
        .collect();
    set(fields, "recovery", &hashes)?;
    Ok(codes.into_iter().map(|entry| entry.code).collect())
}

fn authorize(
    active: &Authenticator<'_>,
    code: &str,
    now_ms: u64,
) -> Result<std::result::Result<u64, Outcome>> {
    Ok(match active.step(code, now_ms)? {
        Step::Accepted(step) => Ok(step),
        Step::BadCode => Err(Outcome::BadCode),
        Step::ReusedCode => Err(Outcome::ReusedCode),
    })
}

fn begin(input: &[u8], account: &Snapshot<'_>, code: Option<&str>, now_ms: u64) -> Result<Edit> {
    let mut fields = read_fields(input)?;
    if let Some(active) = &account.totp {
        let Some(code) = code else {
            return Ok((Outcome::NeedsCode, None));
        };
        match authorize(active, code, now_ms)? {
            Ok(step) => set_step(&mut fields, step)?,
            Err(refusal) => return Ok((refusal, None)),
        }
    }
    let secret = totp::new_secret()?;
    set(
        &mut fields,
        "totpPending",
        &Pending {
            secret: Cow::Borrowed(&secret),
            created_at: now_ms,
        },
    )?;
    commit(Outcome::Begun { secret }, &fields)
}

fn confirm(
    input: &[u8],
    account: &Snapshot<'_>,
    expected: Option<&Pending<'_>>,
    code: &str,
    now_ms: u64,
) -> Result<Edit> {
    let current = account.totp_pending.as_ref().zip(expected);
    let Some((pending, _)) = current.filter(|(actual, expected)| {
        actual.secret == expected.secret
            && actual.created_at == expected.created_at
            && now_ms.saturating_sub(actual.created_at) <= ENROLLMENT_TTL_MS
    }) else {
        return Ok((Outcome::RestartEnrollment, None));
    };
    let Some(step) = totp::match_step(&pending.secret, code, now_ms) else {
        return Ok((Outcome::BadCode, None));
    };
    let mut fields = read_fields(input)?;
    set(
        &mut fields,
        "totp",
        &serde_json::json!({
            "secret": pending.secret, "enabledAt": now_ms, "lastStep": step,
        }),
    )?;
    fields.shift_remove("totpPending");
    let codes = issue_codes(&mut fields)?;
    commit(
        Outcome::Confirmed {
            codes,
            replaced: account.totp.is_some(),
        },
        &fields,
    )
}

fn verified_edit(
    input: &[u8],
    account: &Snapshot<'_>,
    code: &str,
    now_ms: u64,
    action: impl FnOnce(&mut Fields, u64) -> Result<Outcome>,
) -> Result<Edit> {
    let Some(active) = &account.totp else {
        return Ok((Outcome::NotEnabled, None));
    };
    let step = match authorize(active, code, now_ms)? {
        Ok(step) => step,
        Err(refusal) => return Ok((refusal, None)),
    };
    let mut fields = read_fields(input)?;
    let outcome = action(&mut fields, step)?;
    commit(outcome, &fields)
}

fn next(input: Option<&[u8]>, request: &Request) -> Result<Edit> {
    let Some(input) = input else {
        return Ok((Outcome::Changed, None));
    };
    let account: Snapshot<'_> = serde_json::from_slice(input).map_err(|_| invalid())?;
    if !account.matches(&request.expected) {
        return Ok((Outcome::Changed, None));
    }
    let now = request.now_ms;
    match &request.action {
        Action::Begin { code } => begin(input, &account, code.as_deref(), now),
        Action::Confirm { pending, code } => confirm(input, &account, pending.as_ref(), code, now),
        Action::Rotate { code } => verified_edit(input, &account, code, now, |fields, step| {
            set_step(fields, step)?;
            Ok(Outcome::Rotated {
                codes: issue_codes(fields)?,
            })
        }),
        Action::Disable { code } => verified_edit(input, &account, code, now, |fields, _| {
            fields.shift_remove("totp");
            fields.shift_remove("totpPending");
            set(fields, "recovery", &[] as &[String; 0])?;
            set(fields, "devices", &[] as &[String; 0])?;
            Ok(Outcome::Disabled)
        }),
    }
}

/// Commit a guarded authenticator change before returning a secret or one-time codes.
pub fn manage(path: &Path, wait: Duration, request: &Request) -> Result<Outcome> {
    let mut outcome = Outcome::Changed;
    transact(path, Operation::Edit, wait, |account| {
        let (receipt, updated) = next(account, request)?;
        outcome = receipt;
        Ok(updated)
    })?;
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
    const FUTURE: &str = r#"\ud800"#;

    fn request(action: serde_json::Value, now: u64, active: Option<u64>) -> Request {
        serde_json::from_value(serde_json::json!({
            "expected": { "epoch": 3, "active": active.map(|enabled_at| {
                serde_json::json!({ "secret": SECRET, "enabledAt": enabled_at })
            }) },
            "nowMs": now,
            "action": action,
        }))
        .unwrap()
    }

    fn draft(created_at: u64) -> String {
        format!(
            r#"{{"epoch":3,"totpPending":{{"secret":"{SECRET}","createdAt":{created_at}}},"future":"{FUTURE}"}}"#
        )
    }

    fn confirmation(created_at: u64, now: u64) -> Request {
        request(
            serde_json::json!({
                "kind": "confirm", "code": "287082", "pending": { "secret": SECRET, "createdAt": created_at },
            }),
            now,
            None,
        )
    }

    #[test]
    fn confirmation_commits_factor_step_and_hashes_together() {
        let input = draft(10);
        let (result, updated) = next(Some(input.as_bytes()), &confirmation(10, 30_000)).unwrap();
        let Outcome::Confirmed {
            codes,
            replaced: false,
        } = result
        else {
            panic!("confirmation should reveal the new recovery codes");
        };
        let saved = read_fields(&updated.unwrap()).unwrap();
        assert_eq!(saved["future"].get(), format!(r#""{FUTURE}""#));
        assert!(!saved.contains_key("totpPending"));
        let factor = read_fields(saved["totp"].get().as_bytes()).unwrap();
        assert_eq!(factor["lastStep"].get(), "1");
        assert_eq!(codes.len(), 10);
        assert!(
            codes
                .iter()
                .all(|code| !saved["recovery"].get().contains(code))
        );
    }

    #[test]
    fn replaced_or_expired_enrollment_cannot_install_an_authenticator() {
        let input = draft(10);
        for stale in [
            confirmation(9, 30_000),
            confirmation(10, ENROLLMENT_TTL_MS + 11),
        ] {
            let (outcome, updated) = next(Some(input.as_bytes()), &stale).unwrap();
            assert!(matches!(outcome, Outcome::RestartEnrollment));
            assert!(updated.is_none());
        }
    }

    #[test]
    fn changing_recovery_codes_and_removing_totp_each_require_a_fresh_step() {
        let input = format!(
            r#"{{"epoch":3,"totp":{{"secret":"{SECRET}","enabledAt":10,"lastStep":1,"future":123}},"devices":[{{}}]}}"#
        );
        let rotate = request(
            serde_json::json!({"kind":"rotate","code":"359152"}),
            60_000,
            Some(10),
        );
        let (outcome, rotated) = next(Some(input.as_bytes()), &rotate).unwrap();
        assert!(matches!(outcome, Outcome::Rotated { codes } if codes.len() == 10));
        let rotated = rotated.unwrap();
        let document = read_fields(&rotated).unwrap();
        let factor = read_fields(document["totp"].get().as_bytes()).unwrap();
        assert_eq!(factor["lastStep"].get(), "2");
        assert_eq!(factor["future"].get(), "123");
        let replay = request(
            serde_json::json!({"kind":"disable","code":"359152"}),
            60_000,
            Some(10),
        );
        let (outcome, updated) = next(Some(&rotated), &replay).unwrap();
        assert!(matches!(outcome, Outcome::ReusedCode));
        assert!(updated.is_none());
        let disable = request(
            serde_json::json!({"kind":"disable","code":"969429"}),
            90_000,
            Some(10),
        );
        let (outcome, reset) = next(Some(&rotated), &disable).unwrap();
        assert!(matches!(outcome, Outcome::Disabled));
        let reset = read_fields(&reset.unwrap()).unwrap();
        assert!(!reset.contains_key("totp"));
        assert_eq!(reset["devices"].get(), "[]");
        assert_eq!(reset["recovery"].get(), "[]");
    }
}
