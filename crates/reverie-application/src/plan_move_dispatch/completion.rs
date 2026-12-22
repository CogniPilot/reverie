//! Verify and hand off an already-issued replacement through the installed effects.
use super::{INVALID_REPLY, Refusal, Reply, Step, acknowledge, write_cursor};
use reverie_store::plan_move_journal::company::{Handoff, TargetCompletion};
use std::future::Future;

pub async fn verify<E, F>(cursor: &str, mut effect: impl FnMut(Step) -> F) -> Result<(), Refusal<E>>
where
    F: Future<Output = Result<Reply, E>>,
{
    let mut target = TargetCompletion::open(cursor).map_err(Refusal::Evidence)?;
    repair_ready(&target, &mut effect).await?;
    if target.pending_company_ack() {
        acknowledge(effect(Step::CheckAccount).await)?;
        acknowledge(effect(Step::ObserveOriginalViewer).await)?;
        write_cursor(
            &target.acknowledge_company().map_err(Refusal::Evidence)?,
            &mut effect,
        )
        .await?;
    }
    acknowledge(effect(Step::ObserveViewer).await)?;
    if !target.has_handoff() {
        acknowledge(effect(Step::RequireComposer).await)?;
    }
    acknowledge(effect(Step::CheckAccount).await)?;
    if !target.already_ready() {
        write_cursor(
            &target.record_ready().map_err(Refusal::Evidence)?,
            &mut effect,
        )
        .await?;
        confirm_ready(&target, effect(Step::CommitReady).await)?;
    }
    acknowledge(effect(Step::VerifyCanonicalAccount).await)?;
    acknowledge(effect(Step::RenewViewer).await)
}

async fn repair_ready<E, F>(
    target: &TargetCompletion,
    effect: &mut impl FnMut(Step) -> F,
) -> Result<(), Refusal<E>>
where
    F: Future<Output = Result<Reply, E>>,
{
    if !target.already_ready() {
        return Ok(());
    }
    let wire = company_target(effect(Step::ReadCompanyTarget).await)?;
    if target
        .needs_company_ready(wire.as_deref())
        .map_err(Refusal::Evidence)?
    {
        confirm_ready(target, effect(Step::CommitReady).await)?;
    }
    Ok(())
}

fn confirm_ready<E>(target: &TargetCompletion, reply: Result<Reply, E>) -> Result<(), Refusal<E>> {
    let wire = company_target(reply)?;
    target
        .require_company_ready(wire.as_deref())
        .map_err(Refusal::Evidence)
}

fn company_target<E>(reply: Result<Reply, E>) -> Result<Option<String>, Refusal<E>> {
    match reply.map_err(Refusal::Effect)? {
        Reply::CompanyTarget { wire } => Ok(wire),
        _ => Err(Refusal::Evidence(INVALID_REPLY)),
    }
}

pub async fn finalize<E, F>(
    cursor: &str,
    mut effect: impl FnMut(Step) -> F,
) -> Result<(), Refusal<E>>
where
    F: Future<Output = Result<Reply, E>>,
{
    let target = TargetCompletion::open(cursor).map_err(Refusal::Evidence)?;
    let handoff = match target.handoff().map_err(Refusal::Evidence)? {
        Handoff::Unissued(submission) => submission,
        Handoff::Issued => {
            return Err(Refusal::Evidence(
                "The original handoff outcome is unconfirmed; it will not be typed again",
            ));
        }
        Handoff::Submitted => return Ok(()),
    };
    acknowledge(effect(Step::PrepareHandoff).await)?;
    let (intent, handoff) = handoff.issue();
    write_cursor(&intent, &mut effect).await?;
    acknowledge(
        effect(Step::SubmitHandoff {
            prompt: handoff.prompt_wire(),
        })
        .await,
    )?;
    write_cursor(&handoff.submitted(), &mut effect).await
}

#[cfg(test)]
mod tests;
