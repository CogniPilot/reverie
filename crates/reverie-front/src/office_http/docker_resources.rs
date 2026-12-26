//! The owner's box-wide Docker resource decisions: the employees' group CPU ceiling and the CPUs
//! kept free of every laptop, in the console's envelopes and refusal codes.
//!
//! Only a signed-in human owner reads or decides; a worker, parent-session or service-token
//! header never implies that permission. This Office has no pool controller yet, so it observes
//! no pool and writes no ceiling: a ceiling decision is recorded and stays pending until the
//! office that runs the pool controller applies it.
use super::{Office, Problem, Reply, json_reply, read_json_body, response, worker::ResourceBox};
use crate::owner_identity;
use hyper::{HeaderMap, Method, Request, body::Body, body::Incoming};
use reverie_contracts::js_json::{self, Value};
use reverie_owner_sessions::{BrowserTicket, OfficeSessions};
use reverie_store::{
    docker_owner_decisions::{
        CeilingInput, CpuReservation, Failure, HOST_CPU_ROOT, PoolCpuCeiling, ReservationInput,
        Unconnected, read_host_cpu_topology,
    },
    owner_account::office_identity::Role,
};
use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::Mutex;

#[cfg(test)]
mod tests;

const CEILING: &str = "/api/company/docker-resources/cpu-ceiling";
const CEILING_APPLY: &str = "/api/company/docker-resources/cpu-ceiling/apply";
const RESERVATION: &str = "/api/company/docker-resources/cpu-reservation";
const RUNTIME_CHANGED: &str = "DOCKER_CONTINUATION_RUNTIME_CHANGED";
const NOT_BOXED: Problem = Problem::new(404, "Office route is unavailable");
const BAD_BODY: Problem = Problem::new(400, "Invalid Office JSON request");
const MACHINE_HEADERS: [&str; 3] = [
    "x-reverie-parent-session",
    "x-reverie-worker-identity",
    "x-reverie-service-token",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Route {
    CeilingStatus,
    CeilingDecide,
    CeilingApply,
    ReservationStatus,
    ReservationDecide,
}

impl Route {
    pub(super) fn at(method: &Method, path: &str) -> Option<Self> {
        match (method, path) {
            (&Method::GET, CEILING) => Some(Self::CeilingStatus),
            (&Method::PUT, CEILING) => Some(Self::CeilingDecide),
            (&Method::POST, CEILING_APPLY) => Some(Self::CeilingApply),
            (&Method::GET, RESERVATION) => Some(Self::ReservationStatus),
            (&Method::PUT, RESERVATION) => Some(Self::ReservationDecide),
            _ => None,
        }
    }

    /// Prefixes the refusals that carry no code of their own.
    fn prefix(self) -> &'static str {
        match self {
            Self::CeilingStatus | Self::CeilingDecide | Self::CeilingApply => {
                "DOCKER_POOL_CPU_CEILING"
            }
            Self::ReservationStatus | Self::ReservationDecide => "DOCKER_CPU_RESERVATION",
        }
    }

    fn writes(self) -> bool {
        !matches!(self, Self::CeilingStatus | Self::ReservationStatus)
    }

    /// What the owner asks for, or `None` when the body is not the console's strict schema.
    fn request(self, body: Option<&Value>) -> Option<Decision> {
        match self {
            Self::CeilingStatus => Some(Decision::CeilingStatus),
            Self::ReservationStatus => Some(Decision::ReservationStatus),
            Self::CeilingApply => match body {
                None => Some(Decision::CeilingApply),
                Some(Value::Object(fields)) if fields.is_empty() => Some(Decision::CeilingApply),
                Some(_) => None,
            },
            Self::CeilingDecide => CeilingInput::parse(body?).map(Decision::CeilingDecide),
            Self::ReservationDecide => {
                ReservationInput::parse(body?).map(Decision::ReservationDecide)
            }
        }
    }
}

enum Decision {
    CeilingStatus,
    CeilingDecide(CeilingInput),
    CeilingApply,
    ReservationStatus,
    ReservationDecide(ReservationInput),
}

/// The console's refusal: a stable code and nothing else.
#[derive(Serialize)]
struct Refusal<'a> {
    success: bool,
    error: Code<'a>,
}

#[derive(Serialize)]
struct Code<'a> {
    code: &'a str,
}

fn refusal(status: u16, code: &str) -> Reply {
    let error = Code { code };
    json_reply(
        status,
        &Refusal {
            success: false,
            error,
        },
    )
}

fn refused(route: Route) -> Reply {
    refusal(403, &format!("{}_REFUSED", route.prefix()))
}

fn invalid(route: Route) -> Reply {
    refusal(400, &format!("{}_INVALID_INPUT", route.prefix()))
}

fn unconfirmed(route: Route) -> Reply {
    refusal(409, &format!("{}_UNCONFIRMED", route.prefix()))
}

/// The console's envelope: the data, or a stable refusal code.
fn envelope(route: Route, outcome: Result<Value, Failure>) -> Reply {
    match outcome {
        Ok(data) => {
            let mut body = String::from(r#"{"success":true,"data":"#);
            js_json::stringify(&data, &mut body);
            body.push('}');
            response(200, body)
        }
        Err(Failure::Refused(code)) => refusal(409, &code),
        Err(Failure::Invalid) => invalid(route),
        Err(Failure::Forbidden) => refused(route),
        Err(Failure::Unconfirmed) => unconfirmed(route),
    }
}

fn machine_call(headers: &HeaderMap) -> bool {
    MACHINE_HEADERS
        .iter()
        .any(|name| headers.contains_key(*name))
}

/// One admitted request against the data directory of one box.
struct Work {
    root: PathBuf,
    box_id: String,
    /// Where the kernel publishes the host CPU topology.
    cpus: PathBuf,
    /// Whether the boxed runtime that named the box still holds.
    runtime: Box<dyn Fn() -> bool + Send>,
    /// Whether the owner's sign-in still holds.
    authority: Box<dyn Fn() -> bool + Send>,
}

impl Work {
    fn run(&self, decision: &Decision) -> Result<Value, Failure> {
        let runtime = || {
            if (self.runtime)() {
                Ok(())
            } else {
                Err(Failure::Refused(RUNTIME_CHANGED.to_owned()))
            }
        };
        let authority = || {
            if (self.authority)() {
                Ok(())
            } else {
                Err(Failure::Forbidden)
            }
        };
        let topology = || read_host_cpu_topology(&self.cpus);
        let ceiling = PoolCpuCeiling::new(&self.root, &self.box_id, &Unconnected, &runtime)
            .ok_or(Failure::Unconfirmed)?;
        let reservation = CpuReservation::new(&self.root, &self.box_id, &runtime, &topology)
            .ok_or(Failure::Unconfirmed)?;
        // A boxed Office has one owner, so a decision names no owner of its own.
        match decision {
            Decision::CeilingStatus => ceiling.status(&authority),
            Decision::CeilingDecide(input) => ceiling.decide(input, None, &authority),
            Decision::CeilingApply => ceiling.apply(&authority),
            Decision::ReservationStatus => reservation.status(&authority),
            Decision::ReservationDecide(input) => reservation.approve(input, None, &authority),
        }
    }
}

/// The owner's sign-in, asked again around every step of the work.
fn signed_in(
    sessions: Arc<Mutex<OfficeSessions>>,
    ticket: BrowserTicket,
) -> Box<dyn Fn() -> bool + Send> {
    Box::new(move || {
        sessions
            .blocking_lock()
            .browser_is_live(&ticket, owner_identity::now_ms())
    })
}

fn current(boxed: ResourceBox, box_id: String) -> Box<dyn Fn() -> bool + Send> {
    Box::new(move || boxed.id().as_deref() == Some(box_id.as_str()))
}

async fn body(request: Request<Incoming>) -> Result<Option<Value>, Problem> {
    if request.body().is_end_stream() {
        return Ok(None);
    }
    let bytes = read_json_body(request, super::MAX_BODY).await?;
    let text = std::str::from_utf8(&bytes).map_err(|_| BAD_BODY)?;
    js_json::parse(text, 16).map(Some).map_err(|_| BAD_BODY)
}

impl Office {
    pub(super) async fn office_docker_resources(
        &self,
        route: Route,
        request: Request<Incoming>,
    ) -> Result<Reply, Problem> {
        if machine_call(request.headers()) {
            return Ok(refused(route));
        }
        let proof = self.site.admit(request.headers())?;
        let same_origin = proof.same_origin;
        let browser =
            owner_identity::mutation_status(&self.reader, &self.sessions, proof.token, &[]).await?;
        if browser.restricted {
            return Err(owner_identity::ReadRefusal::Restricted.into());
        }
        let Some(boxed) = self.workers.resource_box() else {
            return Err(NOT_BOXED);
        };
        let owner = browser.scope == "owner" && browser.account.identity.role == Role::Owner;
        let admitted = Admitted {
            box_id: boxed.id(),
            permitted: owner && (same_origin || !route.writes()),
        };
        // The console checks the empty body of an application before it looks at the caller,
        // and the caller of a decision before it reads the body.
        let decision = if route == Route::CeilingApply {
            let decision = route.request(body(request).await?.as_ref());
            match (decision, admitted.refusal(route)) {
                (None, _) => return Ok(invalid(route)),
                (Some(_), Some(refusal)) => return Ok(refusal),
                (Some(decision), None) => decision,
            }
        } else {
            if let Some(refusal) = admitted.refusal(route) {
                return Ok(refusal);
            }
            let body = if route.writes() {
                body(request).await?
            } else {
                None
            };
            let Some(decision) = route.request(body.as_ref()) else {
                return Ok(invalid(route));
            };
            decision
        };
        let Some(box_id) = admitted.box_id else {
            return Ok(unconfirmed(route));
        };
        let work = Work {
            root: self.root.clone(),
            cpus: Path::new(HOST_CPU_ROOT).to_owned(),
            runtime: current(boxed, box_id.clone()),
            authority: signed_in(self.sessions.clone(), browser.ticket),
            box_id,
        };
        let outcome = tokio::task::spawn_blocking(move || work.run(&decision))
            .await
            .unwrap_or(Err(Failure::Unconfirmed));
        Ok(envelope(route, outcome))
    }
}

/// What the request showed before any of its work.
struct Admitted {
    /// The box, while the boxed runtime is current.
    box_id: Option<String>,
    /// A human owner, from this Office's own page when the request changes anything.
    permitted: bool,
}

impl Admitted {
    /// A runtime that no longer holds is reported before the caller is weighed, as the console
    /// guards its sign-in checks.
    fn refusal(&self, route: Route) -> Option<Reply> {
        if self.box_id.is_none() {
            Some(unconfirmed(route))
        } else if !self.permitted {
            Some(refused(route))
        } else {
            None
        }
    }
}
