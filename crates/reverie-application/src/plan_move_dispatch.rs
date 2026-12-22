//! Issue one provider launch after the original journal and company acknowledge it.
pub mod completion;
pub mod identity;
pub mod identity_helper;
pub mod provision;

use reverie_contracts::plan_move_transition::{CursorPublication, DispatchPreparation};
use serde::{Deserialize, Serialize};
use std::future::Future;

const INVALID_REPLY: &str = "The installed plan dispatch effect returned an invalid receipt";

#[derive(Serialize)]
#[serde(tag = "action", rename_all = "kebab-case")]
pub enum Step {
    Observe,
    WriteCursor { before: String, after: String },
    ValidateCompany,
    CommitSession,
    ReplaceRooms,
    CommitCompany,
    Launch { work: String },
    ReadCompanyTarget,
    CheckAccount,
    ObserveOriginalViewer,
    ObserveViewer,
    RequireComposer,
    CommitReady,
    VerifyCanonicalAccount,
    RenewViewer,
    PrepareHandoff,
    SubmitHandoff { prompt: String },
    Provision { effect: provision::ProvisionEffect },
    InstallIdentity { effect: identity::IdentityEffect },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Reply {
    Observation {
        wire: String,
    },
    Committed {
        wire: String,
    },
    CompanyTarget {
        wire: Option<String>,
    },
    Provisioned {
        cursor: String,
        observed: Option<String>,
    },
    Acknowledged,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal<E> {
    Evidence(&'static str),
    Effect(E),
}

pub async fn dispatch<E, F>(
    cursor: &str,
    mut effect: impl FnMut(Step) -> F,
) -> Result<(), Refusal<E>>
where
    F: Future<Output = Result<Reply, E>>,
{
    let preparation = DispatchPreparation::parse(cursor).map_err(Refusal::Evidence)?;
    let Reply::Observation { wire } = effect(Step::Observe).await.map_err(Refusal::Effect)? else {
        return Err(Refusal::Evidence(INVALID_REPLY));
    };
    let issued = preparation.issue(&wire).map_err(Refusal::Evidence)?;
    write_cursor(issued.publication(), &mut effect).await?;
    acknowledge(effect(Step::ValidateCompany).await)?;
    write_cursor(&issued.company_intent(), &mut effect).await?;
    acknowledge(effect(Step::CommitSession).await)?;
    acknowledge(effect(Step::ReplaceRooms).await)?;
    acknowledge(effect(Step::CommitCompany).await)?;
    write_cursor(&issued.company_publication(), &mut effect).await?;
    let work = issued.launch_work().map_err(Refusal::Evidence)?;
    acknowledge(effect(Step::Launch { work }).await)
}

async fn write_cursor<E, F>(
    change: &CursorPublication,
    effect: &mut impl FnMut(Step) -> F,
) -> Result<(), Refusal<E>>
where
    F: Future<Output = Result<Reply, E>>,
{
    let reply = effect(Step::WriteCursor {
        before: change.before.clone(),
        after: change.after.clone(),
    })
    .await;
    let Reply::Committed { wire } = reply.map_err(Refusal::Effect)? else {
        return Err(Refusal::Evidence(INVALID_REPLY));
    };
    change
        .require_dispatch_ack(&wire)
        .map_err(Refusal::Evidence)
}

fn acknowledge<E>(reply: Result<Reply, E>) -> Result<(), Refusal<E>> {
    match reply.map_err(Refusal::Effect)? {
        Reply::Acknowledged => Ok(()),
        _ => Err(Refusal::Evidence(INVALID_REPLY)),
    }
}

#[cfg(test)]
mod tests;
