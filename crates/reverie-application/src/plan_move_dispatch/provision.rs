//! Provision the original reserved laptop through the installed effects.
use super::{INVALID_REPLY, Refusal, Reply, Step, write_cursor};
use reverie_contracts::plan_move_transition::{Provisioning, TargetObservation, WorkPhase};
use serde::Serialize;
use std::future::Future;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProvisionEffect {
    Validate,
    PrepareStorage,
    PreparePool,
    ObservePool,
    Create,
    ObserveTarget,
    Start,
    ConfigureResources,
}

pub async fn prepare<E, F>(
    cursor: &str,
    mut effect: impl FnMut(Step) -> F,
) -> Result<(), Refusal<E>>
where
    F: Future<Output = Result<Reply, E>>,
{
    let mut target = Provisioning::open(cursor).map_err(Refusal::Evidence)?;
    installed(&mut target, ProvisionEffect::Validate, &mut effect).await?;
    installed(&mut target, ProvisionEffect::PrepareStorage, &mut effect).await?;
    prepare_pool(&mut target, &mut effect).await?;
    prepare_destination(&mut target, &mut effect).await?;
    prepare_resources(&mut target, &mut effect).await
}

async fn prepare_pool<E, F>(
    target: &mut Provisioning,
    effect: &mut impl FnMut(Step) -> F,
) -> Result<(), Refusal<E>>
where
    F: Future<Output = Result<Reply, E>>,
{
    if target.phase() < WorkPhase::PoolIssued {
        write_cursor(&target.issue_pool().map_err(Refusal::Evidence)?, effect).await?;
    }
    if target.phase() == WorkPhase::PoolIssued {
        installed(target, ProvisionEffect::PreparePool, effect).await?;
        let pool = installed(target, ProvisionEffect::ObservePool, effect)
            .await?
            .ok_or(Refusal::Evidence(INVALID_REPLY))?;
        write_cursor(
            &target.confirm_pool(&pool).map_err(Refusal::Evidence)?,
            effect,
        )
        .await?;
    }
    Ok(())
}

async fn prepare_destination<E, F>(
    target: &mut Provisioning,
    effect: &mut impl FnMut(Step) -> F,
) -> Result<(), Refusal<E>>
where
    F: Future<Output = Result<Reply, E>>,
{
    if target.phase() == WorkPhase::PoolReady {
        write_cursor(
            &target.issue_destination().map_err(Refusal::Evidence)?,
            effect,
        )
        .await?;
        installed(target, ProvisionEffect::Create, effect).await?;
    }
    let seen = observe_target(
        target,
        "The original destination CREATE is unconfirmed",
        effect,
    )
    .await?;
    if target.phase() == WorkPhase::DestinationIssued {
        write_cursor(
            &target
                .confirm_destination(&seen)
                .map_err(Refusal::Evidence)?,
            effect,
        )
        .await?;
    }
    if target.phase() == WorkPhase::DestinationReady {
        write_cursor(
            &target.issue_start(&seen).map_err(Refusal::Evidence)?,
            effect,
        )
        .await?;
        installed(target, ProvisionEffect::Start, effect).await?;
    }
    Ok(())
}

async fn prepare_resources<E, F>(
    target: &mut Provisioning,
    effect: &mut impl FnMut(Step) -> F,
) -> Result<(), Refusal<E>>
where
    F: Future<Output = Result<Reply, E>>,
{
    let seen = observe_target(target, "The original target START is unconfirmed", effect).await?;
    target.require_running(&seen).map_err(Refusal::Evidence)?;
    if target.phase() == WorkPhase::StartIssued {
        write_cursor(
            &target.confirm_running(&seen).map_err(Refusal::Evidence)?,
            effect,
        )
        .await?;
    }
    if target.phase() == WorkPhase::ContainerRunning {
        write_cursor(
            &target.issue_resources().map_err(Refusal::Evidence)?,
            effect,
        )
        .await?;
    }
    if target.phase() == WorkPhase::ResourcesIssued {
        installed(target, ProvisionEffect::ConfigureResources, effect).await?;
        let seen = observe_target(
            target,
            "The original resource helper is unconfirmed",
            effect,
        )
        .await?;
        return write_cursor(
            &target.confirm_resources(&seen).map_err(Refusal::Evidence)?,
            effect,
        )
        .await;
    }
    target.require_resources(&seen).map_err(Refusal::Evidence)
}

async fn observe_target<E, F>(
    target: &mut Provisioning,
    missing: &'static str,
    effect: &mut impl FnMut(Step) -> F,
) -> Result<TargetObservation, Refusal<E>>
where
    F: Future<Output = Result<Reply, E>>,
{
    let wire = installed(target, ProvisionEffect::ObserveTarget, effect)
        .await?
        .ok_or(Refusal::Evidence(INVALID_REPLY))?;
    target
        .observe_target(&wire, missing)
        .map_err(Refusal::Evidence)
}

async fn installed<E, F>(
    target: &mut Provisioning,
    action: ProvisionEffect,
    effect: &mut impl FnMut(Step) -> F,
) -> Result<Option<String>, Refusal<E>>
where
    F: Future<Output = Result<Reply, E>>,
{
    let Reply::Provisioned { cursor, observed } = effect(Step::Provision { effect: action })
        .await
        .map_err(Refusal::Effect)?
    else {
        return Err(Refusal::Evidence(INVALID_REPLY));
    };
    target.refresh_helpers(&cursor).map_err(Refusal::Evidence)?;
    Ok(observed)
}

#[cfg(test)]
mod tests;
