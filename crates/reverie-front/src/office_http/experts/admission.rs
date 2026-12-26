//! Who may call the expert routes, decided as the console decides it.
//!
//! The credentials are checked in the console's order by the shared admission. The route rules
//! are the shared ones of `reverie_core::office_access`: reading templates is open to the owner,
//! agents and services, and every change is the owner's alone, from this console's own origin.
use super::Route;
use crate::{
    office_http::{Office, Reply, admission, worker::AgentProof, worker::AgentRefusal},
    owner_identity,
};
use hyper::HeaderMap;
use reverie_core::office_access as access;
use reverie_store::experts;

/// A caller the console's rules let through to the handler.
pub(super) enum Admitted {
    /// The signed-in owner's browser.
    Owner(Box<owner_identity::CurrentStatus>),
    /// An agent in a laptop, by its machine credential. It reads templates only.
    Agent(Box<AgentProof>),
    /// A named host service, or outside the laptop runtime a session the caller named. It reads
    /// templates only.
    Reader,
}

/// The console's reply to a laptop whose machine credential did not admit it.
pub(super) fn worker_refused(refused: &AgentRefusal) -> Reply {
    admission::worker_refused(refused, experts::UNAVAILABLE)
}

/// The route as the shared access rules name it.
fn access_route(route: &Route) -> access::Route<'static> {
    let (method, matched) = match route {
        Route::List => ("GET", "/api/experts"),
        Route::Detail(_) => ("GET", "/api/experts/:id"),
        Route::Put(_) => ("PUT", "/api/experts/:id"),
        Route::Delete(_) => ("DELETE", "/api/experts/:id"),
        Route::Settings => ("PUT", "/api/experts-settings"),
        Route::Limits => ("PATCH", "/api/experts-settings/hiring-limits"),
        Route::Permission(_) => ("GET", "/api/company/employees/:id/hiring-permission"),
        Route::SetPermission(_) => ("PUT", "/api/company/employees/:id/hiring-permission"),
    };
    access::Route {
        method,
        matched: Some(matched),
        path: None,
        accepts_html: false,
    }
}

impl Office {
    /// Admit the caller of an expert route, or give the console's refusal.
    pub(super) async fn admit_experts(
        &self,
        route: &Route,
        headers: &HeaderMap,
    ) -> Result<Admitted, Reply> {
        let separate = || {
            admission::refusal(
                409,
                "CONFLICT",
                "Expert templates are unavailable in separate-workspace mode",
            )
        };
        let admitted = self
            .admit_caller(access_route(route), headers, separate, experts::UNAVAILABLE)
            .await?;
        // The handlers keep every change, and the permission read, to a request the owner made
        // as the owner: one that also names a parent session is refused in the route's words.
        if route.owner_only().is_some() && admitted.parent.is_some() {
            return Err(super::forbidden(route));
        }
        match (admitted.agent, admitted.browser) {
            (Some(proof), _) => Ok(Admitted::Agent(proof)),
            (None, Some(browser)) => Ok(Admitted::Owner(browser)),
            (None, None) => Ok(Admitted::Reader),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reverie_core::office_access::{Action, Caller};

    fn decide(route: &Route, caller: Caller, own_origin: bool) -> Action {
        admission::decide(access_route(route), caller, own_origin)
    }

    fn decide_limited(route: &Route, restricted: bool, mixed: bool, own_origin: bool) -> Action {
        admission::decide_limited(access_route(route), restricted, mixed, own_origin)
    }

    fn routes() -> Vec<Route> {
        let id = || "x".to_owned();
        vec![
            Route::List,
            Route::Detail(id()),
            Route::Put(id()),
            Route::Delete(id()),
            Route::Settings,
            Route::Limits,
            Route::Permission(id()),
            Route::SetPermission(id()),
        ]
    }

    /// What an agent or a service may do on the route: read the templates, and nothing else.
    fn reader_outcome(route: &Route) -> Action {
        if matches!(route, Route::List | Route::Detail(_)) {
            Action::Allow
        } else {
            Action::OwnerOnly
        }
    }
    #[test]
    fn agents_and_services_read_templates_and_change_nothing() {
        for route in routes() {
            for caller in [Caller::Agent, Caller::Service] {
                let action = decide(&route, caller, false);
                assert!(action == reader_outcome(&route));
            }
        }
    }

    #[test]
    fn the_owner_reads_anywhere_and_changes_only_from_this_console() {
        for route in routes() {
            assert!(decide(&route, Caller::Owner, true) == Action::Allow);
            let elsewhere = decide(&route, Caller::Owner, false);
            if route.writes() {
                assert!(elsewhere == Action::CrossOrigin);
            } else {
                assert!(elsewhere == Action::Allow);
            }
        }
    }

    #[test]
    fn nobody_else_is_let_through() {
        for route in routes() {
            assert!(decide(&route, Caller::Anonymous, true) == Action::Unauthenticated);
            assert!(decide(&route, Caller::Invalid, true) == Action::OwnerOnly);
            assert!(decide(&route, Caller::Limited, true) == Action::OwnerOnly);
            assert!(decide(&route, Caller::RestrictedOwner, true) == Action::Restricted);
        }
    }

    #[test]
    fn an_invited_person_is_refused_on_every_route_as_the_console_refuses() {
        for route in routes() {
            assert!(decide_limited(&route, false, true, true) == Action::MixedIdentity);
            assert!(decide_limited(&route, false, false, true) == Action::Limited);
            assert!(decide_limited(&route, true, false, true) == Action::Restricted);
            let elsewhere = decide_limited(&route, false, false, false);
            if route.writes() {
                assert!(elsewhere == Action::CrossOrigin);
            } else {
                assert!(elsewhere == Action::Limited);
            }
        }
    }
}
