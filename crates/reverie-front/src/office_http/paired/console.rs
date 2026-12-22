//! The console's request policy for the sign-in and account routes the paired front answers.
//!
//! The console ran this policy in a hook before its handlers: a limited login's route list
//! first, then the caller's admission by route scope while owner sign-in is enforced. Agents,
//! services and laptops reach the public sign-in routes and are refused the account ones, in
//! the console's words and with its error codes. A request the policy admits goes on to the
//! account handlers, which apply the console handlers' own rules.
//!
//! The policy asks only whether an agent, service or laptop credential travels with the
//! request. It does not verify one: on these routes a verified and a refused credential get
//! the same answer.
use super::super::{
    Office, Problem, Reply,
    account_routes::{Caller, Route, policy_refusal},
    headers::ConsoleFacts,
};
use hyper::{Request, body::Incoming};
use reverie_core::office_access::{self, Action};
use reverie_store::owner_account::{Policy, office_identity::Role, status};
use std::net::IpAddr;
use zeroize::Zeroizing;

const FORBIDDEN: &str = "FORBIDDEN";
const PASSWORD_CHANGE: &str = "PASSWORD_CHANGE_REQUIRED";
const ONE_TIME: &str = "Change the one-time password first";

/// The browser session a request carries, as the policy sees it.
struct Browser {
    limited: bool,
    restricted: bool,
}

impl Office {
    pub(super) fn has_console_input_cookie(&self, headers: &hyper::HeaderMap) -> bool {
        if std::env::var_os("REVERIE_PASSWORD").is_some_and(|password| !password.is_empty()) {
            return false;
        }
        self.site
            .console_facts(&hyper::Method::GET, headers)
            .is_ok_and(|facts| {
                facts.token.is_some_and(|token| !token.is_empty())
                    && !facts.cross_site
                    && !facts.authorization
                    && !facts.parent
                    && !facts.service
                    && !facts.worker
            })
    }

    pub(super) async fn console_account(
        &self,
        route: Route,
        request: Request<Incoming>,
        peer: IpAddr,
    ) -> Reply {
        let facts = match self.site.console_facts(request.method(), request.headers()) {
            Ok(facts) => facts,
            Err(problem) => return problem.reply(),
        };
        if let Err(refusal) = self.console_policy(&route, &facts).await {
            return refusal;
        }
        // The console's identity read asked only about an agent's or a service's credential
        // and the browser's own cross-site report. Its account routes asked about every other
        // credential and any foreign origin.
        let (mixed, cross_site) = if matches!(route, Route::Me) {
            (facts.parent || facts.service, facts.fetched_cross_site)
        } else {
            (
                facts.authorization || facts.parent || facts.service || facts.worker,
                facts.cross_site,
            )
        };
        let caller = Caller {
            token: facts.token.map(|token| Zeroizing::new(token.to_owned())),
            device: facts.device.map(str::to_owned),
            same_origin: facts.same_origin,
            cross_site,
            mixed,
            cookies: self.site.cookies(request.headers()),
            source: Some(peer),
        };
        self.account(route, caller, request)
            .await
            .unwrap_or_else(Problem::reply)
    }

    async fn console_policy(&self, route: &Route, facts: &ConsoleFacts<'_>) -> Result<(), Reply> {
        let browser = self.console_browser(facts.token).await?;
        let access = office_access::Route {
            method: route.method(),
            matched: Some(route.pattern()),
            path: None,
            accepts_html: false,
        };
        // A limited login keeps its route list whatever the owner policy is.
        if let Some(Browser {
            limited: true,
            restricted,
        }) = browser
        {
            let agent = facts.parent || facts.service;
            let action =
                office_access::limited(access, restricted, agent, facts.same_origin, facts.upgrade);
            return limited_refusal(action).map_or(Ok(()), Err);
        }
        let action = office_access::Request {
            route: access,
            caller: caller_kind(facts, browser.as_ref()),
            capability: false,
            same_origin: facts.same_origin,
            upgrade: facts.websocket,
            admin_grant: false,
            delegated_hire: false,
        }
        .admit()
        .action;
        let Some(refusal) = owner_refusal(action) else {
            return Ok(());
        };
        // A laptop credential is held to the enforced policy even while the owner policy is not.
        if facts.worker || self.owner_policy().await == Policy::Enforce {
            return Err(refusal);
        }
        Ok(())
    }

    async fn console_browser(&self, token: Option<&str>) -> Result<Option<Browser>, Reply> {
        if token.is_none() {
            return Ok(None);
        }
        match self.current_browser(token).await {
            Ok(current) => Ok(Some(Browser {
                limited: current.account.identity.role == Role::Limited,
                restricted: current.restricted,
            })),
            Err(problem) if problem.status == 401 => Ok(None),
            Err(problem) => Err(problem.reply()),
        }
    }

    /// The owner policy in force. An account that cannot be read keeps sign-in enforced.
    async fn owner_policy(&self) -> Policy {
        let pristine = self.reader.pristine_policy();
        self.reader
            .read_from(move |root| {
                status::primary(root, pristine)
                    .map(|public| public.policy)
                    .map_err(|_| ())
            })
            .await
            .unwrap_or(Policy::Enforce)
    }
}

/// Who the console's policy took the caller for. It asked the laptop credential first, then
/// the browser session, the service token and the agent's session header.
fn caller_kind(facts: &ConsoleFacts<'_>, browser: Option<&Browser>) -> office_access::Caller {
    use office_access::Caller;
    match browser {
        _ if facts.worker => Caller::Agent,
        Some(Browser {
            restricted: true, ..
        }) => Caller::RestrictedOwner,
        Some(_) => Caller::Owner,
        None if facts.service => Caller::Service,
        None if facts.parent => Caller::Agent,
        None => Caller::Anonymous,
    }
}

fn limited_refusal(action: Action) -> Option<Reply> {
    let (error, code) = match action {
        Action::Allow => return None,
        Action::MixedIdentity => ("A human login cannot act as an agent or service", FORBIDDEN),
        Action::CrossOrigin => ("Requests must come from this console", FORBIDDEN),
        Action::Restricted => (ONE_TIME, PASSWORD_CHANGE),
        _ => ("This login has limited channel access", FORBIDDEN),
    };
    Some(policy_refusal(403, error, code))
}

fn owner_refusal(action: Action) -> Option<Reply> {
    let (status, error, code) = match action {
        Action::CrossOrigin => (403, "Owner requests must come from this console", FORBIDDEN),
        Action::Restricted => (403, ONE_TIME, PASSWORD_CHANGE),
        Action::Unauthenticated => (401, "Sign in as the owner", "UNAUTHORIZED"),
        Action::OwnerOnly => (403, "Only the owner may do this", FORBIDDEN),
        // No page, board or routine route is an account route.
        _ => return None,
    };
    Some(policy_refusal(status, error, code))
}

#[cfg(test)]
mod tests;
