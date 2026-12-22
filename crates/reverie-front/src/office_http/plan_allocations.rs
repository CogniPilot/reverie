//! The primary owner's Plans allocation view.
use super::{Office, Problem, Reply, serialize_success};
use crate::{owner_identity::now_ms, owner_sessions::SESSION_LOCK_WAIT};
use hyper::Method;
use reverie_contracts::{
    js_json,
    subscription_profiles_v1::{ALLOCATIONS_PATH, PlanAccount},
};
use reverie_core::plan_allocations::group;
use reverie_routes::subscription_profiles::{
    installed_plan_request, observe_plan_accounts, observe_plan_bindings,
};
use reverie_store::{
    owner_account::office_identity::{PlanEmployee, primary_plan_employees},
    plan_allocations::{SavedSession, primary_sessions},
};
use serde::Serialize;
use serde_json::value::RawValue;
use std::path::Path;
use tokio::time::timeout;

const UNAVAILABLE: Problem = Problem::new(503, "Plan allocations are unavailable");

pub(super) fn is_read(method: &Method, path: &str) -> bool {
    *method == Method::GET && path == ALLOCATIONS_PATH
}

impl Office {
    pub(super) async fn plan_allocations(&self, token: Option<&str>) -> Result<Reply, Problem> {
        let browser = self.subscription_profile_owner(token).await?;
        let data = self.reader.read_from(read).await.map_err(|_| UNAVAILABLE)?;
        let sessions = timeout(SESSION_LOCK_WAIT, self.sessions.lock())
            .await
            .map_err(|_| UNAVAILABLE)?;
        if !sessions.browser_is_live(&browser.ticket, now_ms()) {
            return Err(Problem::new(401, "Sign in first"));
        }
        drop(sessions);
        serialize_success(data)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Allocations {
    generated_at: u64,
    accounts: Vec<Allocation>,
    employees: Vec<PlanEmployee>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Allocation {
    id: Box<RawValue>,
    session_ids: Vec<String>,
}

fn read(root: &Path) -> Result<Allocations, ()> {
    let accounts = bound_accounts(root)?
        .into_iter()
        .map(|(account, sessions)| {
            allocation(account, sessions.into_iter().map(|row| row.id).collect())
        })
        .collect::<Result<_, _>>()?;
    Ok(Allocations {
        generated_at: now_ms(),
        accounts,
        employees: primary_plan_employees(root).map_err(|_| ())?,
    })
}

pub(super) fn bound_accounts(root: &Path) -> Result<Vec<(PlanAccount, Vec<SavedSession>)>, ()> {
    let request = installed_plan_request(root).ok_or(())?;
    let catalogue = observe_plan_accounts(&request, &request.home)
        .map_err(|_| ())?
        .ok_or(())?;
    let sessions = primary_sessions(root).map_err(|_| ())?;
    let selections = sessions
        .iter()
        .map(|session| session.selection.clone())
        .collect::<Vec<_>>();
    let bindings = observe_plan_bindings(&request, &catalogue, &selections);
    let sessions = group(catalogue.len(), bindings.into_iter().zip(sessions)).ok_or(())?;
    Ok(catalogue.into_iter().zip(sessions).collect())
}

fn allocation(account: PlanAccount, session_ids: Vec<String>) -> Result<Allocation, ()> {
    let mut encoded = String::new();
    js_json::quote(&mut encoded, account.profile.id.units());
    Ok(Allocation {
        id: RawValue::from_string(encoded).map_err(|_| ())?,
        session_ids,
    })
}
