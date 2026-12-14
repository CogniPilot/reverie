//! Construct authenticator requests from an admitted browser session.
use super::{Action, Expected, Outcome, Pending, Request, Snapshot, guard};
use crate::{
    error::Result,
    owner_account::{
        Revision, credential_changes::prefix, factor::Identity, invalid, read_account,
    },
};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::{borrow::Cow, path::Path, time::Duration};
use zeroize::Zeroizing;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Change {
    Begin,
    Confirm,
    Rotate,
    Disable,
}

#[derive(Default, Deserialize)]
pub struct Input {
    code: Option<Box<RawValue>>,
    password: Option<Box<RawValue>>,
}

pub struct Attempt<'a> {
    pub expected: &'a Revision,
    pub active: Option<&'a Identity>,
    pub now_ms: u64,
    pub retry_bucket: &'a str,
    pub change: Change,
    pub input: Input,
}

impl Input {
    fn action(&self, change: Change, path: &Path) -> Result<Action> {
        let units = prefix(self.code.as_deref(), 16);
        let text = Zeroizing::new(String::from_utf16_lossy(&units));
        let code = text
            .trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
            .to_owned();
        Ok(match change {
            Change::Begin => Action::Begin {
                code: (!code.is_empty()).then_some(code),
            },
            Change::Confirm => Action::Confirm {
                pending: pending(path)?,
                code,
            },
            Change::Rotate => Action::Rotate { code },
            Change::Disable => Action::Disable { code },
        })
    }
}

fn pending(path: &Path) -> Result<Option<Pending<'static>>> {
    let previous = read_account(path)?;
    let Some(bytes) = previous.existing() else {
        return Ok(None);
    };
    let observed: Snapshot<'_> = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    Ok(observed.totp_pending.map(|pending| Pending {
        secret: Cow::Owned(pending.secret.into_owned()),
        created_at: pending.created_at,
    }))
}

pub fn apply(
    path: &Path,
    wait: Duration,
    attempt: Attempt<'_>,
    permitted: impl FnOnce() -> bool,
) -> Result<Outcome> {
    let request = Request {
        expected: Expected {
            account_id: attempt.expected.account_id.clone(),
            epoch: attempt.expected.epoch,
            active: attempt.active.cloned(),
        },
        now_ms: attempt.now_ms,
        action: attempt.input.action(attempt.change, path)?,
        password: attempt.input.password,
    };
    guard::apply(path, wait, request, Some(attempt.retry_bucket), permitted)
}
