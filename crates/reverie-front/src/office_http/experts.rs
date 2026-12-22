//! Expert templates and hiring settings, over the console's `experts.json`.
//!
//! Replies, refusal texts and statuses are the console's, and so is who may call: the owner reads
//! and changes, an agent or a named service reads the templates (`admission`). Hiring and retiring
//! stay with the console, which reaches the same file through the same store.
mod admission;

use self::admission::Admitted;
use super::{Office, Problem, Reply, console_body, headers::path_component, response, rooms};
use crate::{owner_identity, owner_sessions::SESSION_LOCK_WAIT};
use hyper::{Method, Request, body::Incoming};
use reverie_contracts::js_json::{self, Object, Value};
use reverie_store::{
    chat_database::office_rooms::{Visibility, visibility},
    experts::{self, Error, Limits, PermissionChange, Refusal, Settings, State},
    owner_account::office_identity::primary_employee_session,
};
use std::path::PathBuf;
use tokio::time::timeout;

const MAX_BODY: usize = 1024 * 1024;
/// The longest path segment taken as an id. The handlers refuse an id the console refuses.
const MAX_ID: usize = 1200;
const UNAVAILABLE: Problem = Problem::new(503, experts::UNAVAILABLE);
const UNCONFIRMED: Problem = Problem::new(503, experts::UNCONFIRMED);
const NO_SESSION: &str = "Current employee session is unavailable";
const SESSION_CHANGED: &str = "Employee session changed; refresh permission";
const PERMISSION_CHANGED: &str = "Hiring permission changed; refresh before saving";
const MOVED: &str = "Employee moved while the permission was saved. Refresh to inspect the saved employee permission.";

pub(super) enum Route {
    List,
    Detail(String),
    Put(String),
    Delete(String),
    Settings,
    Limits,
    Permission(String),
    SetPermission(String),
}

impl Route {
    pub(super) fn at(method: &Method, path: &str) -> Option<Self> {
        match (method, path) {
            (&Method::GET, "/api/experts") => return Some(Self::List),
            (&Method::PUT, "/api/experts-settings") => return Some(Self::Settings),
            (&Method::PATCH, "/api/experts-settings/hiring-limits") => return Some(Self::Limits),
            _ => {}
        }
        if let Some(id) = path.strip_prefix("/api/experts/") {
            let id = component(id)?;
            return match *method {
                Method::GET => Some(Self::Detail(id)),
                Method::PUT => Some(Self::Put(id)),
                Method::DELETE => Some(Self::Delete(id)),
                _ => None,
            };
        }
        let id = path
            .strip_prefix("/api/company/employees/")?
            .strip_suffix("/hiring-permission")
            .and_then(component)?;
        match *method {
            Method::GET => Some(Self::Permission(id)),
            Method::PUT => Some(Self::SetPermission(id)),
            _ => None,
        }
    }

    /// What the console says only the owner does, for the routes it keeps to the owner.
    fn owner_only(&self) -> Option<&'static str> {
        match self {
            Self::List | Self::Detail(_) => None,
            Self::Put(_) => Some("Only the owner creates or changes an expert template"),
            Self::Delete(_) => Some("Only the owner removes an expert template"),
            Self::Settings => Some("Only the owner changes the experts settings"),
            Self::Limits => Some("Only the owner changes company hiring limits"),
            Self::Permission(_) | Self::SetPermission(_) => {
                Some("Only the owner changes employee hiring permissions")
            }
        }
    }

    fn writes(&self) -> bool {
        !matches!(self, Self::List | Self::Detail(_) | Self::Permission(_))
    }

    fn has_body(&self) -> bool {
        self.writes() && !matches!(self, Self::Delete(_))
    }
}

/// One path segment, percent-decoded as the console's router decodes a parameter.
fn component(raw: &str) -> Option<String> {
    if raw.contains('/') {
        return None;
    }
    path_component(raw, MAX_ID).filter(|id| !id.is_empty())
}

fn seed_directory() -> Option<PathBuf> {
    std::env::var_os("REVERIE_EXPERTS_SEED_DIR")
        .filter(|directory| !directory.is_empty())
        .map(PathBuf::from)
}

fn refused(refusal: &Refusal) -> Reply {
    rooms::refusal(refusal.status, refusal.code(), &refusal.message)
}

/// The console's refusal of a change, or of the permission read, that the owner did not make as the owner.
fn forbidden(route: &Route) -> Reply {
    let text = route.owner_only().unwrap_or("Only the owner may do this");
    rooms::refusal(403, "FORBIDDEN", text)
}

fn failure(error: Error) -> Result<Reply, Problem> {
    match error.refusal() {
        Some(refusal) => Ok(refused(&refusal)),
        None if matches!(&error, Error::Store(store) if store.is_uncertain()) => Err(UNCONFIRMED),
        None => Err(UNAVAILABLE),
    }
}

fn success(data: &Value) -> Reply {
    let mut body = String::from(r#"{"success":true,"data":"#);
    js_json::stringify(data, &mut body);
    body.push('}');
    response(200, body)
}

fn text(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}

fn object(fields: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    let mut object = Object::default();
    for (key, value) in fields {
        object.set(key, value);
    }
    Value::Object(object)
}

/// One admitted request against the data directory.
struct Work {
    root: PathBuf,
    seed: Option<PathBuf>,
    admin: String,
    now: u64,
}

impl Work {
    fn time(&self) -> f64 {
        self.now as f64
    }

    fn read(&self) -> Result<State, Error> {
        experts::read(&self.root, self.seed.as_deref(), self.time())
    }

    fn update<T>(&self, change: impl FnOnce(&mut State) -> Result<T, Refusal>) -> Result<T, Error> {
        experts::update(&self.root, self.seed.as_deref(), self.time(), change)
    }

    /// The console's audit is best effort too: the change is already saved.
    fn audit(&self, action: &str, target: Option<&str>, detail: Option<&Value>) {
        let _ = experts::audit(&self.root, self.now, &self.admin, action, target, detail);
    }

    fn run(&self, route: Route, body: Option<Value>) -> Result<Value, Error> {
        let body = body.as_ref();
        match route {
            Route::List => self.list(),
            Route::Detail(id) => self
                .read()?
                .detail(&id)
                .ok_or_else(|| Refusal::new(404, "No such expert template").into()),
            Route::Put(id) => self.put(&id, body),
            Route::Delete(id) => self.delete(&id),
            Route::Settings => self.settings(body),
            Route::Limits => self.limits(body),
            Route::Permission(id) => self.permission(&id),
            Route::SetPermission(id) => self.set_permission(&id, body),
        }
    }

    fn list(&self) -> Result<Value, Error> {
        let state = self.read()?;
        let saved = experts::saved_sessions(&self.root)?;
        Ok(state.listing(self.time(), |session| saved.contains(session)))
    }

    fn room_exists(&self, room: &[u16]) -> Result<bool, Refusal> {
        let Ok(room) = String::from_utf16(room) else {
            return Ok(false);
        };
        visibility(&self.root, &room)
            .map(|found| !matches!(found, Visibility::Missing))
            .map_err(|_| Refusal::new(503, "The channel catalog is unavailable"))
    }

    fn put(&self, id: &str, body: Option<&Value>) -> Result<Value, Error> {
        let saved = self.update(|state| {
            state.put_template(id, body, self.time(), |room| self.room_exists(room))
        })?;
        let detail = object([
            ("created", Value::Bool(saved.created)),
            ("personaSha256", text(&saved.persona_sha256)),
        ]);
        self.audit("expert_template_set", Some(id), Some(&detail));
        Ok(object([("expert", saved.expert)]))
    }

    fn delete(&self, id: &str) -> Result<Value, Error> {
        self.update(|state| state.remove_template(id))?;
        self.audit("expert_template_delete", Some(id), None);
        Ok(object([]))
    }

    fn settings(&self, body: Option<&Value>) -> Result<Value, Error> {
        let settings = Settings::from_owner(body)?;
        let saved = self.update(|state| Ok(state.replace_settings(&settings)))?;
        self.audit("expert_settings", Some("experts-settings"), Some(&saved));
        Ok(object([("settings", saved)]))
    }

    fn limits(&self, body: Option<&Value>) -> Result<Value, Error> {
        let selected = Limits::parse(body)?;
        let settings = self.update(|state| state.change_limits(&selected))?;
        self.audit("expert_hiring_limits", None, Some(&selected.detail()));
        Ok(object([("settings", settings)]))
    }

    /// The session the employee is bound to now. Identity, never a grant.
    fn employee_session(&self, employee: &str) -> Result<String, Refusal> {
        primary_employee_session(&self.root, employee)
            .map_err(|_| Refusal::new(503, "Employee hiring permissions are unavailable"))?
            .ok_or_else(|| Refusal::new(409, NO_SESSION))
    }

    fn permission(&self, employee: &str) -> Result<Value, Error> {
        let session = self.employee_session(employee)?;
        let state = self.read()?;
        if self.employee_session(employee)? != session {
            return Err(Refusal::new(409, SESSION_CHANGED).into());
        }
        let (enabled, source) = state.hiring_permission(employee, &session);
        Ok(grant(employee, &session, enabled, source))
    }

    fn set_permission(&self, employee: &str, body: Option<&Value>) -> Result<Value, Error> {
        let session = self.employee_session(employee)?;
        let selected = PermissionChange::parse(body)?;
        if !selected.expects(&session) {
            return Err(Refusal::new(409, SESSION_CHANGED).into());
        }
        self.update(|state| {
            if self.employee_session(employee)? != session {
                return Err(Refusal::new(409, PERMISSION_CHANGED));
            }
            state.set_hiring_permission(employee, &session, &selected)
        })?;
        let detail = object([
            ("sessionId", text(&session)),
            ("enabled", Value::Bool(selected.enabled)),
        ]);
        self.audit("employee_hiring_permission", Some(employee), Some(&detail));
        if self.employee_session(employee)? != session {
            return Err(Refusal::new(409, MOVED).into());
        }
        let source = if selected.enabled { "employee" } else { "none" };
        Ok(grant(employee, &session, selected.enabled, source))
    }
}

fn grant(employee: &str, session: &str, enabled: bool, source: &str) -> Value {
    object([
        ("employeeId", text(employee)),
        ("sessionId", text(session)),
        ("enabled", Value::Bool(enabled)),
        ("source", text(source)),
    ])
}

impl Office {
    pub(super) async fn office_experts(
        &self,
        route: Route,
        request: Request<Incoming>,
    ) -> Result<Reply, Problem> {
        let admitted = match self.admit_experts(&route, request.headers()).await {
            Ok(admitted) => admitted,
            Err(refused) => return Ok(refused),
        };
        let outcome = match admitted {
            Admitted::Owner(browser) => self.owner_experts(route, &browser, request).await?,
            Admitted::Agent(proof) => {
                let work = self.work(String::new());
                let read = self
                    .workers
                    .agent_read(*proof, move || work.run(route, None));
                match read.await {
                    Ok(outcome) => outcome,
                    Err(refused) => return Ok(admission::worker_refused(&refused)),
                }
            }
            Admitted::Reader => {
                let work = self.work(String::new());
                tokio::task::spawn_blocking(move || work.run(route, None))
                    .await
                    .map_err(|_| UNAVAILABLE)?
            }
        };
        match outcome {
            Ok(data) => Ok(success(&data)),
            Err(error) => failure(error),
        }
    }

    fn work(&self, admin: String) -> Work {
        Work {
            root: self.root.clone(),
            seed: seed_directory(),
            admin,
            now: owner_identity::now_ms(),
        }
    }

    async fn owner_experts(
        &self,
        route: Route,
        browser: &owner_identity::CurrentStatus,
        request: Request<Incoming>,
    ) -> Result<Result<Value, Error>, Problem> {
        let body = if route.has_body() {
            Some(console_body::required(request, MAX_BODY).await?)
        } else {
            None
        };
        let work = self.work(browser.account.identity.username.clone());
        if route.writes() {
            self.change_experts(work, browser, route, body).await
        } else {
            self.read_experts(work, browser, route).await
        }
    }

    /// A change holds the session registry, so the owner's session cannot end under it.
    async fn change_experts(
        &self,
        work: Work,
        browser: &owner_identity::CurrentStatus,
        route: Route,
        body: Option<Value>,
    ) -> Result<Result<Value, Error>, Problem> {
        let sessions = timeout(SESSION_LOCK_WAIT, self.sessions.clone().lock_owned())
            .await
            .map_err(|_| UNAVAILABLE)?;
        if !sessions.browser_is_live(&browser.ticket, work.now) {
            return Err(owner_identity::ReadRefusal::SignIn.into());
        }
        tokio::task::spawn_blocking(move || {
            let _sessions = sessions;
            work.run(route, body)
        })
        .await
        .map_err(|_| UNCONFIRMED)
    }

    /// A read is shown only if the owner's session is still live once it is done.
    async fn read_experts(
        &self,
        work: Work,
        browser: &owner_identity::CurrentStatus,
        route: Route,
    ) -> Result<Result<Value, Error>, Problem> {
        let outcome = tokio::task::spawn_blocking(move || work.run(route, None))
            .await
            .map_err(|_| UNAVAILABLE)?;
        let sessions = timeout(SESSION_LOCK_WAIT, self.sessions.lock())
            .await
            .map_err(|_| UNAVAILABLE)?;
        if !sessions.browser_is_live(&browser.ticket, owner_identity::now_ms()) {
            return Err(owner_identity::ReadRefusal::SignIn.into());
        }
        Ok(outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(method: Method, path: &str) -> Option<Route> {
        Route::at(&method, path)
    }

    #[test]
    fn only_the_ported_paths_are_taken() {
        assert!(matches!(
            route(Method::GET, "/api/experts"),
            Some(Route::List)
        ));
        assert!(
            matches!(route(Method::GET, "/api/experts/a_b-9"), Some(Route::Detail(id)) if id == "a_b-9")
        );
        assert!(
            matches!(route(Method::PUT, "/api/experts/a%20b"), Some(Route::Put(id)) if id == "a b")
        );
        assert!(matches!(
            route(Method::DELETE, "/api/experts/x"),
            Some(Route::Delete(_))
        ));
        assert!(matches!(
            route(Method::PUT, "/api/experts-settings"),
            Some(Route::Settings)
        ));
        assert!(matches!(
            route(Method::PATCH, "/api/experts-settings/hiring-limits"),
            Some(Route::Limits)
        ));
        let permission = "/api/company/employees/e1/hiring-permission";
        assert!(
            matches!(route(Method::GET, permission), Some(Route::Permission(id)) if id == "e1")
        );
        assert!(matches!(
            route(Method::PUT, permission),
            Some(Route::SetPermission(_))
        ));
        // Hiring, hire requests and retiring stay with the console.
        for (method, path) in [
            (Method::POST, "/api/experts/x/hire"),
            (Method::POST, "/api/experts/x/hire-requests"),
            (Method::POST, "/api/experts/x/retire"),
            (Method::GET, "/api/experts-hire-requests"),
            (Method::POST, "/api/experts-hire-requests/q/approve"),
            (Method::POST, "/api/experts"),
            (Method::GET, "/api/experts-settings"),
            (Method::GET, "/api/experts/"),
            (Method::GET, "/api/experts/a/b"),
            (Method::POST, permission),
            (Method::GET, "/api/company/employees//hiring-permission"),
            (Method::GET, "/api/company/employees/a/b/hiring-permission"),
        ] {
            assert!(route(method.clone(), path).is_none(), "{method} {path}");
        }
        // An id the console's router would hand its handler is handed to this one.
        assert!(
            matches!(route(Method::GET, "/api/experts/a%2Fb"), Some(Route::Detail(id)) if id == "a/b")
        );
        assert!(route(Method::GET, &format!("/api/experts/{}", "a".repeat(101))).is_some());
        assert!(route(Method::GET, &format!("/api/experts/{}", "a".repeat(1201))).is_none());
        assert!(route(Method::GET, "/api/experts/%zz").is_none());
    }
}
