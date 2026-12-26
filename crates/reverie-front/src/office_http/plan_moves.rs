//! Primary owner reads of the installed plan move journal.
mod abandonment;
mod preview;
use super::{BrowserHeaders, Office, Problem, Reply, serialize_success};
use crate::{owner_identity, owner_sessions::SESSION_LOCK_WAIT};
pub(super) use abandonment::abandon_id;
use hyper::Method;
pub(super) use preview::is_preview;
use reverie_contracts::plan_move_status::{PREFIX, RECENT, SUFFIX, valid_id};
use reverie_store::{owner_account::office_identity::Role, plan_move_journal::status};
use serde_json::value::RawValue;
use tokio::time::timeout;

const UNAVAILABLE: Problem = Problem::new(503, "Plan move status is unavailable");
const MISSING: Problem = Problem::new(404, "Unknown move");

pub(super) enum Route<'a> {
    Recent,
    Status(&'a str),
}

impl<'a> Route<'a> {
    pub(super) fn at(method: &Method, path: &'a str) -> Option<Self> {
        if *method != Method::POST {
            return None;
        }
        if path == RECENT {
            return Some(Self::Recent);
        }
        let id = path.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
        (!id.contains('/')).then_some(Self::Status(id))
    }

    fn id(&self) -> Result<Option<String>, Problem> {
        let Self::Status(id) = self else {
            return Ok(None);
        };
        super::headers::path_component(id, 300)
            .filter(|id| valid_id(id))
            .map(Some)
            .ok_or(MISSING)
    }
}

impl Office {
    pub(super) async fn plan_move_status(
        &self,
        route: Route<'_>,
        proof: BrowserHeaders<'_>,
    ) -> Result<Reply, Problem> {
        let browser = self.plan_move_owner(proof).await?;
        let id = route.id()?;
        let stopped = self.input_owner.clone();
        let activity = self.plan_activity.clone();
        let boxed = self.workers.plan_box().is_some();
        let data = self
            .reader
            .read_from(move |root| {
                status::primary_owner(root, &stopped, id.as_deref(), &activity, boxed)
                    .map_err(|_| ())
            })
            .await
            .map_err(|_| UNAVAILABLE)?;
        let sessions = timeout(SESSION_LOCK_WAIT, self.sessions.lock())
            .await
            .map_err(|_| UNAVAILABLE)?;
        if !sessions.browser_is_live(&browser.ticket, owner_identity::now_ms()) {
            return Err(Problem::new(401, "Sign in first"));
        }
        drop(sessions);
        serialize_success(RawValue::from_string(data.ok_or(MISSING)?).map_err(|_| UNAVAILABLE)?)
    }

    async fn plan_move_owner(
        &self,
        proof: BrowserHeaders<'_>,
    ) -> Result<owner_identity::CurrentStatus, Problem> {
        if !proof.same_origin {
            return Err(Problem::ORIGIN);
        }
        let browser =
            owner_identity::mutation_status(&self.reader, &self.sessions, proof.token, &[]).await?;
        if browser.scope != "owner"
            || browser.restricted
            || browser.account.identity.role != Role::Owner
        {
            return Err(Problem::new(
                403,
                "Plan moves require the signed-in owner browser",
            ));
        }
        if matches!(
            std::env::var("REVERIE_MULTIUSER").as_deref(),
            Ok("1" | "true")
        ) {
            return Err(Problem::new(
                409,
                "Use the company console for plan moves in separate-workspace mode",
            ));
        }
        Ok(browser)
    }
}
