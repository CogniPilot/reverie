//! Plan sign-ins on the Plans page: the installed account catalogue and the one sign-in registry.
//!
//! The Office answers these routes for every caller with the console's statuses, envelopes and
//! texts. A sign-in is the owner's alone: the shared rules (`admission`) refuse an agent, a
//! service and an invited person, and the routes refuse the owner's browser when the request
//! also names a parent session. The registry lives in this process only, and each sign-in that
//! ends signed in is recorded for the console's plan fallback (`plan_sign_ins`).
use super::{
    Office, Problem, Reply,
    admission::{self, OwnerOnly},
    console_body,
    headers::path_component,
    json_reply,
};
use crate::{owner_identity, owner_sessions::SESSION_LOCK_WAIT};
use hyper::{Method, Request, body::Incoming};
use reverie_application::plan_login::{Account, Failure, Logins};
use reverie_contracts::{
    js_json::{Object, Value},
    plan_install_receipt::account_login::{
        ACCOUNTS_PATH, BATCH_PATH, BATCH_REQUEST_SECONDS, LOGINS_PATH, REQUEST_SECONDS,
    },
    plan_move_status::{AccountSelection, valid_id},
    subscription_profiles_v1::{PlanAccount, Refusal, Request as ProfileRequest},
};
use reverie_core::office_access as access;
use reverie_host::plan_login::Tools;
use reverie_routes::subscription_profiles::{
    installed_plan_request, observe_plan_account, observe_plan_accounts,
};
use serde::Serialize;
use serde_json::json;
use std::{env, path::PathBuf, time::Duration};
use tokio::{sync::mpsc, time::timeout};

const UNAVAILABLE: &str = "Account sign-in is unavailable";
const MISSING: &str = "No such sign-in";
/// The longest path segment taken as an id. A longer one names no account and no sign-in.
const MAX_ID: usize = 768;
const MAX_BODY: usize = 16 * 1024;
const MAX_CODE: usize = 2048;
const WORDS: OwnerOnly = OwnerOnly {
    separate: "Account sign-in is unavailable in separate-workspace mode",
    alone: "Signing in an account is the owner's alone",
    busy: UNAVAILABLE,
};

pub(super) enum Route {
    Start(String),
    Batch,
    Read(String),
    Submit(String),
    Cancel(String),
}

impl Route {
    pub(super) fn at(method: &Method, path: &str) -> Option<Self> {
        if *method == Method::POST && path == BATCH_PATH {
            return Some(Self::Batch);
        }
        if *method == Method::POST
            && let Some(account) = path
                .strip_prefix(ACCOUNTS_PATH)
                .and_then(|path| path.strip_suffix("/login"))
        {
            return component(account).map(Self::Start);
        }
        let login = path.strip_prefix(LOGINS_PATH)?;
        match *method {
            Method::GET => component(login).map(Self::Read),
            Method::POST => component(login.strip_suffix("/code")?).map(Self::Submit),
            Method::DELETE => component(login).map(Self::Cancel),
            _ => None,
        }
    }

    /// The route as the shared access rules name it.
    fn access(&self) -> access::Route<'static> {
        match self {
            Self::Start(_) => admission::route("POST", "/api/plans/accounts/:id/login"),
            Self::Batch => admission::route("POST", "/api/plans/login-all"),
            Self::Read(_) => admission::route("GET", "/api/plans/logins/:loginId"),
            Self::Submit(_) => admission::route("POST", "/api/plans/logins/:loginId/code"),
            Self::Cancel(_) => admission::route("DELETE", "/api/plans/logins/:loginId"),
        }
    }
}

/// One path segment, percent-decoded as the console's router decodes a parameter. An id no
/// account or sign-in can have is still routed here and answered as unknown.
fn component(raw: &str) -> Option<String> {
    if raw.contains('/') {
        return None;
    }
    path_component(raw, MAX_ID).filter(|id| !id.is_empty())
}

pub(super) fn installed(root: PathBuf) -> Logins {
    Logins::new(
        Tools::new(
            env::var_os("PATH").unwrap_or_default(),
            "claude".into(),
            "codex".into(),
        ),
        root,
    )
}

fn refused(status: u16, code: &str, text: &str) -> Reply {
    admission::refusal(status, code, text)
}

fn unavailable() -> Reply {
    refused(503, "OPERATION_FAILED", UNAVAILABLE)
}

/// The console's error code for a sign-in failure of this status.
fn error_code(status: u16) -> &'static str {
    match status {
        404 => "NOT_FOUND",
        409 => "CONFLICT",
        _ => "INVALID_INPUT",
    }
}

fn failed(failure: &Failure) -> Reply {
    let status = failure.status();
    refused(status, error_code(status), failure.message())
}

fn success(data: &impl Serialize) -> Reply {
    json_reply(200, &json!({ "success": true, "data": data }))
}

/// `z.object({ code: z.string().min(1).max(2048) }).strict()` over the body, `{}` when none came.
fn code(body: Option<&Value>) -> Result<String, String> {
    let empty = Value::Object(Object::default());
    let body = console_body::object(Some(body.unwrap_or(&empty)))?;
    let code = console_body::text(body.get("code"))?;
    console_body::length(code, 1, MAX_CODE)?;
    console_body::strict(body, &["code"])?;
    String::from_utf16(code).map_err(|_| Failure::InvalidCode.message().to_owned())
}

impl Office {
    pub(super) async fn office_plan_login(
        &self,
        route: Route,
        request: Request<Incoming>,
        long_response: &mpsc::Sender<Duration>,
    ) -> Result<Reply, Problem> {
        let admitted = self.admit_owner(route.access(), request.headers(), &WORDS);
        let owner = match admitted.await {
            Ok(owner) => owner,
            Err(refused) => return Ok(refused),
        };
        let limit = if matches!(route, Route::Batch) {
            BATCH_REQUEST_SECONDS
        } else {
            REQUEST_SECONDS
        };
        let _ = long_response.try_send(Duration::from_secs(limit));
        let answered = self.run_plan_login(route, &owner, request).await;
        Ok(answered.unwrap_or_else(|refused| refused))
    }

    async fn run_plan_login(
        &self,
        route: Route,
        owner: &owner_identity::CurrentStatus,
        request: Request<Incoming>,
    ) -> Result<Reply, Reply> {
        let view = match route {
            Route::Start(id) => {
                let account = self.login_account(id).await?;
                self.require_plan_login_session(owner).await?;
                self.plan_logins.start(account).await.map(Some)
            }
            Route::Read(id) => self.plan_logins.get(&id),
            Route::Submit(id) => {
                let body = console_body::optional(request, MAX_BODY).await;
                let code = code(body.map_err(Problem::reply)?.as_ref())
                    .map_err(|issue| refused(400, "INVALID_INPUT", &issue))?;
                self.require_plan_login_session(owner).await?;
                self.plan_logins.submit(&id, code).await.map(Some)
            }
            Route::Cancel(id) => self.plan_logins.cancel(&id).await,
            Route::Batch => return self.start_plan_login_batch(owner).await,
        };
        match view {
            Ok(Some(view)) => Ok(success(&view)),
            Ok(None) => Err(refused(404, "NOT_FOUND", MISSING)),
            Err(failure) => Err(failed(&failure)),
        }
    }

    async fn login_account(&self, id: String) -> Result<Account, Reply> {
        let missing = || refused(404, "NOT_FOUND", "No such account");
        if !valid_id(&id) {
            return Err(missing());
        }
        self.read_login_catalogue(move |request| observe_plan_account(request, &id))
            .await?
            .and_then(selected_account)
            .ok_or_else(missing)
    }

    async fn start_plan_login_batch(
        &self,
        owner: &owner_identity::CurrentStatus,
    ) -> Result<Reply, Reply> {
        let accounts = self
            .read_login_catalogue(|request| observe_plan_accounts(request, &request.home))
            .await?
            .ok_or_else(unavailable)?;
        self.require_plan_login_session(owner).await?;
        let accounts = accounts.into_iter().filter_map(selected_account).collect();
        match self.plan_logins.start_batch(accounts).await {
            Ok(batch) => Ok(success(&batch)),
            Err(failure) => Err(failed(&failure)),
        }
    }

    async fn read_login_catalogue<T: Send + 'static>(
        &self,
        observe: impl FnOnce(&ProfileRequest) -> Result<T, Refusal> + Send + 'static,
    ) -> Result<T, Reply> {
        let owner = self.input_owner.clone();
        self.reader
            .read_from(move |root| {
                owner.check(root).map_err(|_| ())?;
                let request = installed_plan_request(root).ok_or(())?;
                let selected = observe(&request).map_err(|_| ())?;
                owner.check(root).map_err(|_| ())?;
                Ok(selected)
            })
            .await
            .map_err(|_| unavailable())
    }

    /// A sign-in starts and takes a code only while the owner's browser session is still live.
    async fn require_plan_login_session(
        &self,
        owner: &owner_identity::CurrentStatus,
    ) -> Result<(), Reply> {
        let sessions = timeout(SESSION_LOCK_WAIT, self.sessions.lock())
            .await
            .map_err(|_| unavailable())?;
        if !sessions.browser_is_live(&owner.ticket, owner_identity::now_ms()) {
            return Err(Problem::from(owner_identity::ReadRefusal::SignIn).reply());
        }
        Ok(())
    }
}

fn selected_account(row: PlanAccount) -> Option<Account> {
    let binding = AccountSelection::from_catalogue(&row)?;
    Some(Account {
        id: binding.id().to_owned(),
        label: String::from_utf16_lossy(row.label.units()),
        provider: binding.provider().into(),
        config_dir: binding.real_dir().to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use reverie_contracts::js_json;
    use reverie_core::office_access::{Action, Caller};

    fn routes() -> Vec<Route> {
        let id = || "x".to_owned();
        vec![
            Route::Start(id()),
            Route::Batch,
            Route::Read(id()),
            Route::Submit(id()),
            Route::Cancel(id()),
        ]
    }

    #[test]
    fn the_five_sign_in_routes_are_taken_with_any_one_segment_id() {
        let at = |method: Method, path: &str| Route::at(&method, path);
        assert!(matches!(
            at(Method::POST, "/api/plans/accounts/anthropic-default/login"),
            Some(Route::Start(id)) if id == "anthropic-default"
        ));
        assert!(matches!(
            at(Method::POST, "/api/plans/login-all"),
            Some(Route::Batch)
        ));
        assert!(matches!(
            at(Method::GET, "/api/plans/logins/login-1"),
            Some(Route::Read(id)) if id == "login-1"
        ));
        assert!(matches!(
            at(Method::POST, "/api/plans/logins/login-1/code"),
            Some(Route::Submit(id)) if id == "login-1"
        ));
        assert!(matches!(
            at(Method::DELETE, "/api/plans/logins/login-1"),
            Some(Route::Cancel(id)) if id == "login-1"
        ));
        // An id nothing can have is still this route's to answer as unknown.
        assert!(matches!(
            at(Method::GET, "/api/plans/logins/a%20b"),
            Some(Route::Read(id)) if id == "a b"
        ));
        assert!(matches!(
            at(Method::POST, "/api/plans/accounts/a%2Fb/login"),
            Some(Route::Start(id)) if id == "a/b"
        ));
        for (method, path) in [
            (Method::GET, "/api/plans/login-all"),
            (Method::GET, "/api/plans/accounts/a/login"),
            (Method::POST, "/api/plans/accounts//login"),
            (Method::POST, "/api/plans/accounts/a/b/login"),
            (Method::POST, "/api/plans/logins/a"),
            (Method::GET, "/api/plans/logins/"),
            (Method::GET, "/api/plans/logins/a/code"),
            (Method::PUT, "/api/plans/logins/a"),
            (Method::GET, "/api/plans/logins/%zz"),
            (Method::GET, "/api/plans"),
            (Method::POST, "/api/plans/suggest"),
        ] {
            assert!(at(method.clone(), path).is_none(), "{method} {path}");
        }
    }

    #[test]
    fn only_the_owner_is_let_through_and_writes_only_from_this_console() {
        for route in routes() {
            let decide = |caller, own_origin| admission::decide(route.access(), caller, own_origin);
            assert!(decide(Caller::Owner, true) == Action::Allow);
            let elsewhere = decide(Caller::Owner, false);
            if matches!(route, Route::Read(_)) {
                assert!(elsewhere == Action::Allow);
            } else {
                assert!(elsewhere == Action::CrossOrigin);
            }
            for caller in [Caller::Agent, Caller::Service, Caller::Invalid] {
                assert!(decide(caller, true) == Action::OwnerOnly);
            }
            assert!(decide(Caller::Limited, true) == Action::OwnerOnly);
            assert!(decide(Caller::Anonymous, true) == Action::Unauthenticated);
            assert!(decide(Caller::RestrictedOwner, true) == Action::Restricted);
        }
    }

    #[test]
    fn an_invited_person_is_refused_on_every_sign_in_route() {
        for route in routes() {
            let limited = |restricted, mixed, own_origin| {
                admission::decide_limited(route.access(), restricted, mixed, own_origin)
            };
            assert!(limited(false, true, true) == Action::MixedIdentity);
            assert!(limited(false, false, true) == Action::Limited);
            assert!(limited(true, false, true) == Action::Restricted);
        }
    }

    #[test]
    fn a_code_is_checked_as_the_console_schema_checked_it() {
        let check = |body: Option<&str>| {
            let value = body.map(|text| js_json::parse(text, 8).unwrap());
            code(value.as_ref())
        };
        assert_eq!(check(Some(r#"{"code":"abc#1"}"#)).unwrap(), "abc#1");
        let expected_string = "Invalid input: expected string, received undefined";
        assert_eq!(check(None).unwrap_err(), expected_string);
        assert_eq!(check(Some("{}")).unwrap_err(), expected_string);
        assert_eq!(
            check(Some("[]")).unwrap_err(),
            "Invalid input: expected object, received array"
        );
        assert_eq!(
            check(Some(r#"{"code":7}"#)).unwrap_err(),
            "Invalid input: expected string, received number"
        );
        assert_eq!(
            check(Some(r#"{"code":""}"#)).unwrap_err(),
            "Too small: expected string to have >=1 characters"
        );
        let long = format!(r#"{{"code":"{}"}}"#, "a".repeat(MAX_CODE + 1));
        assert_eq!(
            check(Some(&long)).unwrap_err(),
            "Too big: expected string to have <=2048 characters"
        );
        assert_eq!(
            check(Some(r#"{"code":"a","other":1}"#)).unwrap_err(),
            r#"Unrecognized key: "other""#
        );
    }

    #[test]
    fn a_sign_in_failure_carries_the_console_error_code_for_its_status() {
        let code = |failure: Failure| error_code(failure.status());
        assert_eq!(code(Failure::Missing), "NOT_FOUND");
        assert_eq!(code(Failure::Busy), "CONFLICT");
        assert_eq!(code(Failure::Completed), "CONFLICT");
        assert_eq!(code(Failure::InvalidCode), "INVALID_INPUT");
        // The console gave a provider that could not start its code for every other status.
        assert_eq!(code(Failure::Unavailable), "INVALID_INPUT");
        assert_eq!(failed(&Failure::Missing).status().as_u16(), 404);
        assert_eq!(failed(&Failure::Unavailable).status().as_u16(), 503);
    }
}
