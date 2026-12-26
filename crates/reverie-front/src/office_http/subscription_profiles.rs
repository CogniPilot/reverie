use super::{Office, Problem, Reply, headers::path_component, read_json, response};
use crate::{owner_identity, owner_sessions::SESSION_LOCK_WAIT};
use hyper::{Method, Request, body::Incoming};
use reverie_contracts::subscription_profiles_v1::{
    Modes, Mutation, PATH, Provider, Refusal, Request as ProfileRequest,
    Response as ProfileResponse,
};
use reverie_routes::subscription_profiles::{self as profiles, Read};
use reverie_store::owner_account::office_identity::Role;
use serde::Deserialize;
use tokio::time::timeout;

const UNAVAILABLE: Problem = Problem::new(503, "Subscription profiles are unavailable");
const UNCONFIRMED: Problem = Problem::new(
    503,
    "The account update could not be confirmed. Refresh the account list before trying again.",
);

pub(super) enum Route {
    List,
    Create,
    Rename(String),
}

impl Route {
    pub(super) fn at(method: &Method, path: &str) -> Option<Self> {
        match (method, path) {
            (&Method::GET, PATH) => Some(Self::List),
            (&Method::POST, PATH) => Some(Self::Create),
            (&Method::PATCH, path) => {
                path_component(path.strip_prefix(PATH)?.strip_prefix('/')?, 192)
                    .filter(|id| !id.is_empty() && !id.contains('/'))
                    .map(Self::Rename)
            }
            _ => None,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewProfile {
    label: String,
    provider: Provider,
    config_dir: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenameProfile {
    label: String,
}

enum Write {
    Create(NewProfile),
    Rename { id: String, label: String },
}

impl Write {
    fn apply(
        self,
        request: &ProfileRequest,
        administrator: &str,
    ) -> Result<ProfileResponse, Refusal> {
        match self {
            Self::Create(input) => profiles::apply_profile_change(
                request,
                Mutation::Add {
                    label: input.label.as_str().into(),
                    provider: input.provider,
                    config_dir: input.config_dir.as_deref().map(Into::into),
                },
            ),
            Self::Rename { id, label } => profiles::rename_installed_profile(
                request,
                id.as_str().into(),
                label.as_str().into(),
                administrator,
                owner_identity::now_ms(),
            ),
        }
    }
}

impl Office {
    pub(super) async fn office_subscription_profiles(
        &self,
        route: Route,
        request: Request<Incoming>,
    ) -> Result<Reply, Problem> {
        let proof = self.site.admit(request.headers())?;
        if !matches!(route, Route::List) && !proof.same_origin {
            return Err(Problem::ORIGIN);
        }
        let browser = self.subscription_profile_owner(proof.token).await?;
        match route {
            Route::List => self.list_subscription_profiles(browser).await,
            Route::Create => {
                let input = read_json(request).await?;
                self.write_subscription_profile(browser, Write::Create(input))
                    .await
            }
            Route::Rename(id) => {
                let RenameProfile { label } = read_json(request).await?;
                self.write_subscription_profile(browser, Write::Rename { id, label })
                    .await
            }
        }
    }

    pub(super) async fn subscription_profile_owner(
        &self,
        token: Option<&str>,
    ) -> Result<owner_identity::CurrentStatus, Problem> {
        let browser =
            owner_identity::mutation_status(&self.reader, &self.sessions, token, &[]).await?;
        if browser.scope != "owner"
            || browser.restricted
            || browser.account.identity.role != Role::Owner
        {
            return Err(Problem::new(
                403,
                "Account profiles require the signed-in owner",
            ));
        }
        Ok(browser)
    }

    async fn list_subscription_profiles(
        &self,
        browser: owner_identity::CurrentStatus,
    ) -> Result<Reply, Problem> {
        let result = self
            .reader
            .read_from(|root| {
                let request = profiles::installed_plan_request(root).ok_or(())?;
                installed_list(&request).map_err(|_| ())
            })
            .await
            .map_err(|_| UNAVAILABLE)?;
        let sessions = timeout(SESSION_LOCK_WAIT, self.sessions.lock())
            .await
            .map_err(|_| UNAVAILABLE)?;
        if !sessions.browser_is_live(&browser.ticket, owner_identity::now_ms()) {
            return Err(Problem::new(401, "Sign in first"));
        }
        Ok(response(result.status, result.body))
    }

    async fn write_subscription_profile(
        &self,
        browser: owner_identity::CurrentStatus,
        operation: Write,
    ) -> Result<Reply, Problem> {
        let request = self
            .reader
            .read_from(|root| profiles::installed_plan_request(root).ok_or(()))
            .await
            .map_err(|_| UNAVAILABLE)?;
        let sessions = timeout(SESSION_LOCK_WAIT, self.sessions.clone().lock_owned())
            .await
            .map_err(|_| UNAVAILABLE)?;
        if !sessions.browser_is_live(&browser.ticket, owner_identity::now_ms()) {
            return Err(Problem::new(401, "Sign in first"));
        }
        let result = tokio::task::spawn_blocking(move || {
            let _sessions = sessions;
            operation.apply(&request, &browser.account.identity.username)
        })
        .await
        .map_err(|_| UNCONFIRMED)?
        .map_err(|_| UNAVAILABLE)?;
        Ok(response(result.status, result.body))
    }
}

fn installed_list(request: &ProfileRequest) -> Result<ProfileResponse, Refusal> {
    match profiles::read(request)? {
        Read::Done(result) => Ok(result),
        Read::NeedModes(pending) => profiles::finish(
            pending,
            &Modes {
                anthropic: vec!["claude".into()],
                openai: vec!["codex".into(), "opencode".into()],
            },
        ),
    }
}
