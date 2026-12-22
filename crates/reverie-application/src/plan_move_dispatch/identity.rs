//! Install or re-observe the reserved target before the paid launch.
use super::{INVALID_REPLY, Refusal, Reply, Step, write_cursor};
use reverie_contracts::plan_move_transition::{IdentityInstallation, WorkPhase};
use serde::Serialize;
use std::future::Future;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum IdentityEffect {
    Install,
    ReadPrepared,
    ReadRetained,
    CloseReader,
    CheckAccount,
}

pub async fn install<E, F>(
    cursor: &str,
    mut effect: impl FnMut(Step) -> F,
) -> Result<(), Refusal<E>>
where
    F: Future<Output = Result<Reply, E>>,
{
    let mut target = IdentityInstallation::open(cursor).map_err(Refusal::Evidence)?;
    let retained = target.phase() == WorkPhase::IdentityReady
        && target.reader_closed().map_err(Refusal::Evidence)?;
    let read = if retained {
        IdentityEffect::ReadRetained
    } else {
        IdentityEffect::ReadPrepared
    };

    if target.phase() == WorkPhase::ResourcesReady {
        write_cursor(&target.issue().map_err(Refusal::Evidence)?, &mut effect).await?;
    }
    if target.phase() == WorkPhase::IdentityIssued {
        let (cursor, receipt) = installed(IdentityEffect::Install, &mut effect).await?;
        let receipt = receipt.as_deref().ok_or(Refusal::Evidence(INVALID_REPLY))?;
        write_cursor(
            &target
                .install_receipt(&cursor, receipt)
                .map_err(Refusal::Evidence)?,
            &mut effect,
        )
        .await?;
    } else {
        confirm(&target, read, &mut effect).await?;
    }
    if !retained {
        let (cursor, _) = installed(IdentityEffect::CloseReader, &mut effect).await?;
        target
            .accept_reader_close(&cursor)
            .map_err(Refusal::Evidence)?;
    }
    let (cursor, _) = installed(IdentityEffect::CheckAccount, &mut effect).await?;
    target.require_current(&cursor).map_err(Refusal::Evidence)?;
    confirm(&target, read, &mut effect).await
}

async fn confirm<E, F>(
    target: &IdentityInstallation,
    action: IdentityEffect,
    effect: &mut impl FnMut(Step) -> F,
) -> Result<(), Refusal<E>>
where
    F: Future<Output = Result<Reply, E>>,
{
    let (cursor, receipt) = installed(action, effect).await?;
    let receipt = receipt.as_deref().ok_or(Refusal::Evidence(INVALID_REPLY))?;
    target
        .confirm_observation(&cursor, receipt)
        .map_err(Refusal::Evidence)
}

async fn installed<E, F>(
    action: IdentityEffect,
    effect: &mut impl FnMut(Step) -> F,
) -> Result<(String, Option<String>), Refusal<E>>
where
    F: Future<Output = Result<Reply, E>>,
{
    let reply = effect(Step::InstallIdentity { effect: action })
        .await
        .map_err(Refusal::Effect)?;
    match reply {
        Reply::Provisioned { cursor, observed } => Ok((cursor, observed)),
        _ => Err(Refusal::Evidence(INVALID_REPLY)),
    }
}

#[cfg(test)]
mod tests;
