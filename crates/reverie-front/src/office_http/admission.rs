//! Whose request this is, decided as the console decides it for a route every caller may reach.
//!
//! The console's order: a laptop's machine credential, then the browser session, then a service
//! token, then a session named by `X-Reverie-Parent-Session`. The first credential presented
//! decides, and one that fails is never replaced by a weaker one. What the caller may then do on
//! the route is the shared rule of `reverie_core::office_access`, answered in the console's words.
use super::{
    Office, Problem, Reply,
    headers::{self, BrowserHeaders},
    response_with_body, rooms,
    worker::{AgentProof, AgentRefusal},
};
use crate::owner_identity;
use http_body_util::{BodyExt, Full};
use hyper::{HeaderMap, body::Bytes, header};
use reverie_core::office_access::{
    self as access, Action, Caller,
    principal::{self, Evidence, Principal, Source},
};
use reverie_store::{
    experts,
    owner_account::{office_identity::Role, verify_service},
};
use std::convert::Infallible;

const IDENTITY: &str = "x-reverie-worker-identity";
const PARENT: &str = "x-reverie-parent-session";
const SERVICE: &str = "x-reverie-service-token";
const RECONNECTING: &str = concat!(
    "Docker worker identity not ready: the office restarted and is still reconnecting to this laptop. ",
    "Nothing is wrong with the sign-in; try again in a minute."
);

/// What the request presented, before any credential is checked.
struct Presented<'a> {
    browser: BrowserHeaders<'a>,
    worker: bool,
    parent: Option<&'a str>,
    service: Option<&'a str>,
    own_origin: bool,
}

impl<'a> Presented<'a> {
    fn read(browser: BrowserHeaders<'a>, headers: &'a HeaderMap) -> Self {
        let text = |name: &'static str| headers.get(name).map(|value| value.to_str().unwrap_or(""));
        Self {
            browser,
            worker: headers.contains_key(IDENTITY),
            parent: text(PARENT),
            service: text(SERVICE),
            own_origin: headers::origin_is_host(headers),
        }
    }

    /// A header that says the caller acts as an agent or a service.
    fn mixed(&self) -> bool {
        self.parent.is_some() || self.service.is_some()
    }
}

pub(super) fn refusal(status: u16, code: &str, text: &str) -> Reply {
    rooms::refusal(status, code, text)
}

fn plain(status: u16, text: &'static str) -> Reply {
    let body = Full::new(Bytes::from_static(text.as_bytes()))
        .map_err(|never: Infallible| match never {})
        .boxed_unsync();
    response_with_body(status, "text/plain; charset=utf-8", body)
}

/// The console's reply to a laptop whose machine credential did not admit it. `busy` is what
/// the route says while another worker request holds the runtime.
pub(super) fn worker_refused(refused: &AgentRefusal, busy: &str) -> Reply {
    match refused {
        AgentRefusal::Denied => plain(403, "Docker worker identity refused"),
        AgentRefusal::Busy => retry_after(refusal(503, "OPERATION_FAILED", busy), "1"),
        AgentRefusal::Reconnecting => retry_after(plain(503, RECONNECTING), "5"),
    }
}

fn retry_after(mut reply: Reply, seconds: &'static str) -> Reply {
    reply.headers_mut().insert(
        header::RETRY_AFTER,
        header::HeaderValue::from_static(seconds),
    );
    reply
}

/// The console's independent password for agents and services. This Office cannot check it.
fn transport_password() -> bool {
    std::env::var_os("REVERIE_PASSWORD").is_some_and(|password| !password.is_empty())
}

pub(super) fn separate_workspaces() -> bool {
    matches!(
        std::env::var("REVERIE_MULTIUSER").as_deref(),
        Ok("1" | "true")
    )
}

fn unauthorized() -> Reply {
    let mut reply = plain(401, "Unauthorized");
    reply.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        header::HeaderValue::from_static("Basic realm=\"Reverie\""),
    );
    reply
}

/// The console's reply to an action that is not `Allow`.
fn refused(action: Action, password: bool) -> Reply {
    match action {
        Action::CrossOrigin => refusal(
            403,
            "FORBIDDEN",
            "Owner requests must come from this console",
        ),
        Action::Restricted => refusal(
            403,
            "PASSWORD_CHANGE_REQUIRED",
            "Change the one-time password first",
        ),
        Action::BoardService => refusal(
            403,
            "FORBIDDEN",
            "Only the verified owner or a permitted employee may update the board",
        ),
        Action::Unauthenticated if password => {
            refusal(401, "UNAUTHORIZED", "Owner sign-in required")
        }
        Action::Unauthenticated => refusal(401, "UNAUTHORIZED", "Sign in as the owner"),
        _ => refusal(403, "FORBIDDEN", "Only the owner may do this"),
    }
}

/// The console's reply to a person whose login reaches the channels only.
fn limited_refused(action: Action) -> Reply {
    match action {
        Action::MixedIdentity => refusal(
            403,
            "FORBIDDEN",
            "A human login cannot act as an agent or service",
        ),
        Action::CrossOrigin => refusal(403, "FORBIDDEN", "Requests must come from this console"),
        Action::Restricted => refusal(
            403,
            "PASSWORD_CHANGE_REQUIRED",
            "Change the one-time password first",
        ),
        _ => refusal(403, "FORBIDDEN", "This login has limited channel access"),
    }
}

/// What the shared rules make of `caller` on `route`.
pub(super) fn decide(route: access::Route<'static>, caller: Caller, own_origin: bool) -> Action {
    access::Request {
        route,
        caller,
        capability: false,
        same_origin: own_origin,
        upgrade: false,
        admin_grant: false,
        delegated_hire: false,
    }
    .admit()
    .action
}

/// What the shared rules make of a limited person's login on `route`.
pub(super) fn decide_limited(
    route: access::Route<'static>,
    restricted: bool,
    mixed: bool,
    own_origin: bool,
) -> Action {
    access::limited(route, restricted, mixed, own_origin, false)
}

/// The credentials that were checked, in the console's order of precedence.
#[derive(Default)]
struct Checked {
    agent: Option<Box<AgentProof>>,
    browser: Option<Box<owner_identity::CurrentStatus>>,
    service: bool,
    /// The saved session a named parent session resolved to. None: no session was named, or it
    /// was not reached.
    parent: Option<Option<String>>,
}

impl Checked {
    fn principal(&self) -> Principal {
        let evidence = |source| -> Result<Evidence, Infallible> {
            Ok(match source {
                Source::Worker if self.agent.is_some() => Evidence::Session("laptop".into()),
                Source::Browser => match &self.browser {
                    Some(browser) => Evidence::Browser {
                        limited: limited(browser),
                        restricted: browser.restricted,
                    },
                    None => Evidence::Absent,
                },
                Source::Service if self.service => Evidence::Service("service".into()),
                Source::Parent => match &self.parent {
                    Some(Some(_)) => Evidence::Session("session".into()),
                    Some(None) => Evidence::Refused,
                    None => Evidence::Absent,
                },
                _ => Evidence::Absent,
            })
        };
        principal::select(evidence).unwrap_or(Principal::Invalid)
    }
}

fn limited(browser: &owner_identity::CurrentStatus) -> bool {
    browser.scope != "owner" || browser.account.identity.role != Role::Owner
}

/// A route as the shared access rules name it: the method and the console's route pattern.
pub(super) const fn route(method: &'static str, matched: &'static str) -> access::Route<'static> {
    access::Route {
        method,
        matched: Some(matched),
        path: None,
        accepts_html: false,
    }
}

/// The words of a route the console keeps to the owner acting as the owner.
pub(super) struct OwnerOnly {
    /// The answer while the Office runs separate workspaces, which only the console serves.
    pub(super) separate: &'static str,
    /// The route's own refusal of a request that also names a parent session.
    pub(super) alone: &'static str,
    /// The answer to a laptop while another worker request holds the runtime.
    pub(super) busy: &'static str,
}

/// A caller the shared rules let through to the route, with the credential that decided.
pub(super) struct Admitted {
    /// A laptop's machine credential.
    pub(super) agent: Option<Box<AgentProof>>,
    /// The signed-in owner's browser session.
    pub(super) browser: Option<Box<owner_identity::CurrentStatus>>,
    /// The saved session `X-Reverie-Parent-Session` resolved to outside the laptop runtime.
    pub(super) named: Option<String>,
    /// `X-Reverie-Parent-Session` as the caller sent it.
    pub(super) parent: Option<String>,
    /// Whether an `X-Reverie-Service-Token` came with the request, verified or not.
    pub(super) service: bool,
}

impl Office {
    /// Admit the caller of `route` by the shared rules, or give the console's refusal.
    /// `separate` is the route's answer while the Office runs separate workspaces, which only
    /// the console serves.
    pub(super) async fn admit_caller(
        &self,
        route: access::Route<'static>,
        headers: &HeaderMap,
        separate: impl FnOnce() -> Reply,
        busy: &str,
    ) -> Result<Admitted, Reply> {
        let browser = self.site.observe(headers).map_err(Problem::reply)?;
        if separate_workspaces() {
            return Err(separate());
        }
        let presented = Presented::read(browser, headers);
        let password = transport_password();
        let checked = self.check(&presented, headers, password, busy).await?;
        if let Some(browser) = checked
            .browser
            .as_deref()
            .filter(|browser| limited(browser))
        {
            let action = decide_limited(
                route,
                browser.restricted,
                presented.mixed(),
                presented.own_origin,
            );
            return Err(limited_refused(action));
        }
        let caller = checked.principal().kind();
        let action = decide(route, caller, presented.own_origin);
        if action != Action::Allow {
            return Err(refused(action, password));
        }
        Ok(Admitted {
            agent: checked.agent,
            browser: checked.browser,
            named: checked.parent.flatten(),
            parent: presented.parent.map(str::to_owned),
            service: presented.service.is_some(),
        })
    }

    /// Admit the signed-in owner acting as the owner on a route the shared rules keep to the
    /// owner, or give the console's refusal. The console's handlers on such a route also refuse
    /// the owner's browser when the request names a parent session, in the route's own words.
    pub(super) async fn admit_owner(
        &self,
        route: access::Route<'static>,
        headers: &HeaderMap,
        words: &OwnerOnly,
    ) -> Result<Box<owner_identity::CurrentStatus>, Reply> {
        let separate = || refusal(409, "CONFLICT", words.separate);
        let admitted = self
            .admit_caller(route, headers, separate, words.busy)
            .await?;
        match admitted.browser {
            Some(browser) if admitted.agent.is_none() && admitted.parent.is_none() => Ok(browser),
            _ => Err(refusal(403, "FORBIDDEN", words.alone)),
        }
    }

    /// Check each presented credential in the console's order, stopping at the first one found.
    async fn check(
        &self,
        presented: &Presented<'_>,
        headers: &HeaderMap,
        password: bool,
        busy: &str,
    ) -> Result<Checked, Reply> {
        let mut checked = Checked::default();
        if presented.worker {
            let proof = self.workers.agent_proof(headers, self.site.scheme()).await;
            let proof = proof.map_err(|refused| worker_refused(&refused, busy))?;
            checked.agent = Some(Box::new(proof));
            return Ok(checked);
        }
        if presented.parent.is_some() && self.workers.boxed() {
            return Err(plain(403, "Docker worker identity required"));
        }
        if password && presented.mixed() {
            return Err(unauthorized());
        }
        checked.browser = self.browser(presented.browser.token).await?;
        if checked.browser.is_some() {
            return Ok(checked);
        }
        if let Some(token) = presented.service {
            checked.service = self.service(token).await?;
            if checked.service {
                return Ok(checked);
            }
        }
        if let Some(hint) = presented.parent {
            checked.parent = Some(self.named_session(hint).await);
        }
        Ok(checked)
    }

    /// The live browser session of the cookie, if there is one.
    async fn browser(
        &self,
        token: Option<&str>,
    ) -> Result<Option<Box<owner_identity::CurrentStatus>>, Reply> {
        if token.is_none() {
            return Ok(None);
        }
        match owner_identity::mutation_status(&self.reader, &self.sessions, token, &[]).await {
            Ok(browser) => Ok(Some(Box::new(browser))),
            Err(owner_identity::ReadRefusal::SignIn) => Ok(None),
            Err(refused) => Err(Problem::from(refused).reply()),
        }
    }

    /// Whether the token is a service of the current owner account.
    async fn service(&self, token: &str) -> Result<bool, Reply> {
        let token = zeroize::Zeroizing::new(token.to_owned());
        self.reader
            .read_from(move |root| {
                verify_service(&root.join("owner-auth.json"), &token)
                    .map(|service| service.is_some())
                    .map_err(|_| ())
            })
            .await
            .map_err(|()| refusal(503, "INTERNAL_ERROR", "Service authentication unavailable"))
    }

    /// The one saved session of the primary owner's company that the hint names.
    pub(super) async fn named_session(&self, hint: &str) -> Option<String> {
        let hint = hint.to_owned();
        self.reader
            .read_from(move |root| {
                experts::saved_sessions(root)
                    .map(|saved| saved.resolve(&hint))
                    .map_err(|_| ())
            })
            .await
            .unwrap_or(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_credential_found_decides_the_caller() {
        let named = |parent| Checked {
            parent,
            ..Checked::default()
        };
        assert!(matches!(named(None).principal(), Principal::Anonymous));
        assert!(matches!(
            named(Some(Some("s".into()))).principal(),
            Principal::Agent(_)
        ));
        assert!(matches!(named(Some(None)).principal(), Principal::Invalid));
        let service = Checked {
            service: true,
            parent: Some(None),
            ..Checked::default()
        };
        assert!(matches!(service.principal(), Principal::Service(_)));
    }
}
