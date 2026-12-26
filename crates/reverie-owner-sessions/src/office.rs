//! One front generation owns the browser sessions of the primary and invited humans.
use super::{Account, Error, Observed, Receipt, Request, Sessions};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

pub const MAX_OFFICE_FRAME: usize = super::MAX_FRAME_BYTES + 128;
const MAX_ACCOUNTS: usize = 25;
const PRESENCE_MS: u64 = 65_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Frame<'a> {
    version: u8,
    scope: &'a str,
    #[serde(borrow)]
    request: &'a RawValue,
}

#[derive(Default)]
pub struct OfficeSessions {
    accounts: HashMap<String, Sessions>,
    changing: HashSet<String>,
    revocations: u64,
}

/// Candidate selected by an exact browser credential. It still needs a fresh account observation.
#[derive(Clone, PartialEq, Eq)]
pub struct BrowserTicket {
    scope: String,
    key: String,
}

impl BrowserTicket {
    pub fn scope(&self) -> &str {
        &self.scope
    }

    pub fn retry_bucket(&self) -> String {
        format!("ses:{}", &self.key[..16])
    }
}

pub enum BrowserAccess {
    Full,
    Restricted,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserInputScope {
    version: u8,
    kind: InputScopeKind,
    scope_id: String,
    epoch: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum InputScopeKind {
    Account,
    Session,
}

impl OfficeSessions {
    /// Hold admission while the owning roster service revokes and publishes a change.
    pub fn begin_access_change(&mut self, scope: String) -> bool {
        if scope == "owner" || !valid_scope(&scope) || self.changing.len() >= MAX_ACCOUNTS - 1 {
            return false;
        }
        let started = self.changing.insert(scope);
        if started {
            self.revocations = self.revocations.wrapping_add(1);
        }
        started
    }

    pub fn end_access_change(&mut self, scope: &str) -> bool {
        self.changing.remove(scope)
    }

    pub fn access_changing(&self, scope: &str) -> bool {
        self.changing.contains(scope)
    }

    /// A primary browser was issued in this active account registry.
    pub fn primary_registered(&self) -> bool {
        self.accounts.contains_key("owner")
    }

    /// Issue a browser credential from an application-verified installed account snapshot.
    pub fn issue_browser(
        &mut self,
        scope: &str,
        now: u64,
        account: &RawValue,
    ) -> Result<Option<String>, Error> {
        if !valid_scope(scope) {
            return Err(Error::Input);
        }
        let account = account_snapshot(account)?;
        let observed_epoch = Some(account.epoch);
        match self.run(
            scope,
            Request::Issue {
                now_ms: now,
                account,
                observed_epoch,
            },
        )? {
            Receipt::Issued { token } => Ok(Some(token)),
            _ => Ok(None),
        }
    }

    /// Dispatch a bounded observation from this generation's private console channel.
    pub fn dispatch(&mut self, wire: &str) -> Result<String, Error> {
        if wire.len() > MAX_OFFICE_FRAME {
            return Err(Error::Input);
        }
        let frame: Frame<'_> = serde_json::from_str(wire).map_err(|_| Error::Input)?;
        if frame.version != 1
            || !valid_scope(frame.scope)
            || frame.request.get().len() > super::MAX_FRAME_BYTES
        {
            return Err(Error::Input);
        }
        let request = serde_json::from_str(frame.request.get()).map_err(|_| Error::Input)?;
        serde_json::to_string(&self.run(frame.scope, request)?).map_err(|_| Error::Encoding)
    }

    /// Find the one resident account for this credential before touching the filesystem.
    pub fn browser(&self, token: &str, now: u64) -> Option<BrowserTicket> {
        let key = token_key(token)?;
        let mut matching = self.accounts.iter().filter(|(scope, account)| {
            !self.access_changing(scope)
                && account
                    .live
                    .get(&key)
                    .is_some_and(|session| session.live_at(now))
        });
        let (scope, _) = matching.next()?;
        matching.next().is_none().then(|| BrowserTicket {
            scope: scope.clone(),
            key,
        })
    }

    /// Revoke the exact credential even when the account store cannot currently vouch for it.
    pub fn revoke_browser(&mut self, token: &str) -> Vec<String> {
        let Some(key) = token_key(token) else {
            return Vec::new();
        };
        let scopes: Vec<_> = self
            .accounts
            .iter_mut()
            .filter_map(|(scope, sessions)| sessions.live.remove(&key).map(|_| scope.clone()))
            .collect();
        if !scopes.is_empty() {
            self.revocations = self.revocations.wrapping_add(1);
        }
        scopes
    }

    pub fn clear_browser_scope(&mut self, scope: &str) {
        if self.accounts.remove(scope).is_some() {
            self.revocations = self.revocations.wrapping_add(1);
        }
    }

    /// A changed sequence tells the transport owner to check tracked sessions after an explicit revocation.
    pub fn revocations(&self) -> u64 {
        self.revocations
    }

    pub fn browser_is_live(&self, ticket: &BrowserTicket, now: u64) -> bool {
        !self.access_changing(&ticket.scope)
            && self
                .accounts
                .get(&ticket.scope)
                .and_then(|account| account.live.get(&ticket.key))
                .is_some_and(|session| session.live_at(now))
    }

    /// Read the input journal partition of the exact unrestricted browser.
    pub fn input_scope(
        &self,
        ticket: &BrowserTicket,
        now: u64,
        observed: &RawValue,
    ) -> Result<Option<BrowserInputScope>, Error> {
        if self.access_changing(&ticket.scope) {
            return Ok(None);
        }
        let Some(sessions) = self.accounts.get(&ticket.scope) else {
            return Ok(None);
        };
        let account = account_snapshot(observed)?;
        let Receipt::Registration { scope_id, .. } =
            sessions.registration(&ticket.key, now, &account)?
        else {
            return Ok(None);
        };
        let (kind, id) = account
            .account_id
            .map_or((InputScopeKind::Session, scope_id), |id| {
                (InputScopeKind::Account, id)
            });
        let scope_id =
            serde_json::to_string(&[id, ticket.scope.clone()]).map_err(|_| Error::Encoding)?;
        Ok(Some(BrowserInputScope {
            version: 1,
            kind,
            scope_id,
            epoch: account.epoch,
        }))
    }

    /// Update the attendance of an already admitted human browser.
    pub fn heartbeat(&mut self, ticket: &BrowserTicket, now: u64) -> bool {
        if self.access_changing(&ticket.scope) {
            return false;
        }
        let Some(session) = self
            .accounts
            .get_mut(&ticket.scope)
            .and_then(|account| account.live.get_mut(&ticket.key))
            .filter(|session| !session.restricted && session.live_at(now))
        else {
            return false;
        };
        session.presence_at = Some(now);
        true
    }

    pub fn present(&self, scope: &str, now: u64) -> bool {
        !self.access_changing(scope)
            && self.accounts.get(scope).is_some_and(|account| {
                account.live.values().any(|session| {
                    !session.restricted
                        && session.live_at(now)
                        && session
                            .presence_at
                            .is_some_and(|at| now.saturating_sub(at) <= PRESENCE_MS)
                })
            })
    }

    /// Bind the token to the installed account. Background checks can leave the idle deadline alone.
    pub fn admit_browser(
        &mut self,
        ticket: &BrowserTicket,
        now: u64,
        epoch: u64,
        account_id: Option<Uuid>,
        must_change: bool,
        touch: bool,
    ) -> Option<BrowserAccess> {
        if self.access_changing(&ticket.scope) {
            return None;
        }
        let sessions = self.accounts.get_mut(&ticket.scope)?;
        let session = sessions.live.get(&ticket.key)?;
        if session
            .account_id
            .as_deref()
            .map(Uuid::parse_str)
            .transpose()
            .ok()?
            != account_id
        {
            return None;
        }
        match sessions.lookup(
            &ticket.key,
            now,
            Some(Observed { epoch, must_change }),
            touch,
        ) {
            Receipt::Current { restricted: false } => Some(BrowserAccess::Full),
            Receipt::Current { restricted: true } => Some(BrowserAccess::Restricted),
            _ => {
                self.revocations = self.revocations.wrapping_add(1);
                None
            }
        }
    }

    fn run(&mut self, scope: &str, request: Request) -> Result<Receipt, Error> {
        if matches!(request, Request::Clear) {
            self.clear_browser_scope(scope);
            return Ok(Receipt::Cleared);
        }
        if self.access_changing(scope) && !matches!(request, Request::Revoke { .. }) {
            return Ok(Receipt::Missing);
        }
        if let Some(sessions) = self.accounts.get_mut(scope) {
            if matches!(&request, Request::Revoke { key } if sessions.live.contains_key(key)) {
                self.revocations = self.revocations.wrapping_add(1);
            }
            return sessions.run(request);
        }
        if let Request::Issue { now_ms, .. } = &request {
            return self.issue(scope, *now_ms, request);
        }
        Sessions::default().run(request)
    }

    fn issue(&mut self, scope: &str, now: u64, request: Request) -> Result<Receipt, Error> {
        if self.accounts.len() == MAX_ACCOUNTS {
            self.accounts.retain(|_, account| {
                account.live.retain(|_, session| session.live_at(now));
                !account.live.is_empty()
            });
        }
        if self.accounts.len() == MAX_ACCOUNTS {
            return Ok(Receipt::Full);
        }
        let mut sessions = Sessions::default();
        let result = sessions.run(request)?;
        if matches!(result, Receipt::Issued { .. }) {
            self.accounts.insert(scope.to_owned(), sessions);
        }
        Ok(result)
    }
}

fn account_snapshot(account: &RawValue) -> Result<Account, Error> {
    if account.get().len() > super::MAX_FRAME_BYTES {
        return Err(Error::Input);
    }
    serde_json::from_str(account.get()).map_err(|_| Error::Input)
}

fn token_key(token: &str) -> Option<String> {
    (token.len() == 43
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')))
    .then(|| format!("{:x}", Sha256::digest(token.as_bytes())))
}

fn valid_scope(scope: &str) -> bool {
    scope == "owner" || (scope.len() == 36 && Uuid::parse_str(scope).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn issue(sessions: &mut OfficeSessions, scope: &str, now: u64) -> String {
        sessions.dispatch(&json!({
                "version": 1, "scope": scope, "request": {
                "op":"issue", "nowMs":now, "observedEpoch":1,
                "account": {
                    "version":1, "username":"fixture", "epoch":1, "passwordChangedAt":1,
                    "mustChange": false,
                    "password":{"algo":"scrypt","N":32768,"r":8,"p":1,"salt":"00","hash":"11"}
                }
            }
        }).to_string()).unwrap()
    }

    #[test]
    fn presence_expires_and_follows_exact_browser_revocations() {
        let mut sessions = OfficeSessions::default();
        let first: Value = serde_json::from_str(&issue(&mut sessions, "owner", 10)).unwrap();
        let second: Value = serde_json::from_str(&issue(&mut sessions, "owner", 11)).unwrap();
        let first = first["token"].as_str().unwrap();
        let second = second["token"].as_str().unwrap();
        let first_ticket = sessions.browser(first, 12).unwrap();
        let second_ticket = sessions.browser(second, 12).unwrap();
        assert!(!sessions.present("owner", 12));
        assert!(sessions.heartbeat(&first_ticket, 12));
        assert!(sessions.heartbeat(&second_ticket, 13));
        sessions.revoke_browser(first);
        assert!(!sessions.heartbeat(&first_ticket, 14));
        assert!(sessions.present("owner", 13 + PRESENCE_MS));
        assert!(!sessions.present("owner", 14 + PRESENCE_MS));
        assert!(sessions.browser_is_live(&second_ticket, 14 + PRESENCE_MS));
        sessions.clear_browser_scope("owner");
        assert!(!sessions.heartbeat(&second_ticket, 14 + PRESENCE_MS));
    }

    #[test]
    fn roster_changes_hold_admission_and_allow_scope_invalidation() {
        let mut sessions = OfficeSessions::default();
        let scope = "00000000-0000-4000-8000-000000000001";
        let guest: Value = serde_json::from_str(&issue(&mut sessions, scope, 1)).unwrap();
        let owner: Value = serde_json::from_str(&issue(&mut sessions, "owner", 1)).unwrap();
        let guest = guest["token"].as_str().unwrap();
        let owner = owner["token"].as_str().unwrap();
        let ticket = sessions.browser(guest, 2).unwrap();
        assert!(!sessions.begin_access_change("owner".to_owned()));
        assert!(sessions.begin_access_change(scope.to_owned()));
        assert!(!sessions.begin_access_change(scope.to_owned()));
        assert!(sessions.browser(guest, 2).is_none());
        assert!(!sessions.browser_is_live(&ticket, 2));
        let blocked: Value = serde_json::from_str(&issue(&mut sessions, scope, 2)).unwrap();
        assert_eq!(blocked["outcome"], "missing");
        assert!(sessions.browser(owner, 2).is_some());
        sessions.clear_browser_scope(scope);
        assert!(sessions.end_access_change(scope));
        assert!(sessions.browser(guest, 2).is_none());
        let renewed: Value = serde_json::from_str(&issue(&mut sessions, scope, 3)).unwrap();
        assert_eq!(renewed["outcome"], "issued");
    }

    #[test]
    fn account_limit_rejects_new_registries_then_reclaims_expired_scopes() {
        let mut sessions = OfficeSessions::default();
        for id in 1..=MAX_ACCOUNTS {
            let scope = Uuid::from_u128(id as u128).hyphenated().to_string();
            let receipt: Value = serde_json::from_str(&issue(&mut sessions, &scope, 1)).unwrap();
            assert_eq!(receipt["outcome"], "issued");
        }
        assert_eq!(issue(&mut sessions, "owner", 2), r#"{"outcome":"full"}"#);
        let later: Value =
            serde_json::from_str(&issue(&mut sessions, "owner", super::super::IDLE_MS + 2))
                .unwrap();
        assert_eq!(later["outcome"], "issued");
        assert_eq!(sessions.accounts.len(), 1);
    }

    #[test]
    fn malformed_or_unbounded_observations_cannot_allocate_a_registry() {
        let mut sessions = OfficeSessions::default();
        for request in [
            r#"{"version":1,"scope":"another-company/file","request":{"op":"clear"}}"#,
            r#"{"version":1,"scope":"owner","request":{"op":"clear"},"extra":true}"#,
            r#"{"version":1,"scope":"owner","request":{"op":"unknown"}}"#,
            r#"{"version":2,"scope":"owner","request":{"op":"clear"}}"#,
            &" ".repeat(MAX_OFFICE_FRAME + 1),
        ] {
            assert!(sessions.dispatch(request).is_err());
        }
        assert!(sessions.accounts.is_empty());
    }

    #[test]
    fn browser_ticket_needs_the_current_account_incarnation_and_epoch() {
        let mut sessions = OfficeSessions::default();
        let receipt: Value = serde_json::from_str(&issue(&mut sessions, "owner", 1)).unwrap();
        let token = receipt["token"].as_str().unwrap();
        assert!(sessions.browser("other-token", 2).is_none());
        let ticket = sessions.browser(token, 2).unwrap();
        assert!(
            sessions
                .admit_browser(&ticket, 2, 1, Some(Uuid::nil()), false, true)
                .is_none()
        );
        let ticket = sessions.browser(token, 2).unwrap();
        assert!(matches!(
            sessions.admit_browser(&ticket, 2, 1, None, true, true),
            Some(BrowserAccess::Restricted)
        ));
        let ticket = sessions.browser(token, 2).unwrap();
        assert!(
            sessions
                .admit_browser(&ticket, 2, 2, None, false, true)
                .is_none()
        );
        assert!(sessions.browser(token, 2).is_none());
    }

    #[test]
    fn browser_rechecks_leave_the_idle_deadline_untouched() {
        let mut sessions = OfficeSessions::default();
        let receipt: Value = serde_json::from_str(&issue(&mut sessions, "owner", 1)).unwrap();
        let token = receipt["token"].as_str().unwrap();
        let deadline = super::super::IDLE_MS + 1;
        let ticket = sessions.browser(token, deadline - 1).unwrap();
        assert!(matches!(
            sessions.admit_browser(&ticket, deadline - 1, 1, None, false, false),
            Some(BrowserAccess::Full)
        ));
        assert!(sessions.browser(token, deadline + 1).is_none());
    }

    #[test]
    fn revocation_removes_only_the_exact_browser_credential() {
        let mut sessions = OfficeSessions::default();
        let scope = Uuid::from_u128(1).hyphenated().to_string();
        let owner: Value = serde_json::from_str(&issue(&mut sessions, "owner", 1)).unwrap();
        let invited: Value = serde_json::from_str(&issue(&mut sessions, &scope, 1)).unwrap();
        let token = invited["token"].as_str().unwrap();
        assert_eq!(sessions.revoke_browser(token), [scope]);
        assert!(sessions.revoke_browser(token).is_empty());
        assert!(sessions.browser(token, 2).is_none());
        assert!(
            sessions
                .browser(owner["token"].as_str().unwrap(), 2)
                .is_some()
        );
    }
}
