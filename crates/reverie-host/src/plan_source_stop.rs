//! Stop the original source only after its exact intent is durable.
mod installed;
pub use installed::{
    InstalledEffect, InstalledFailure, InstalledReply, observation_current, stop_installed,
};
use reverie_contracts::plan_move_transition::{CursorPublication, OriginalStop};
use reverie_core::{
    ids::ContainerId,
    plan_move::source::{Init, StopAction, StopIntent, original_init_current, stop_action},
};
use std::future::Future;

#[derive(Debug, PartialEq, Eq)]
enum Effect {
    Observe,
    RetainStorage,
    PublishIntent(Init),
    Stop(ContainerId),
    PublishClosure {
        original: Option<Init>,
        digest: String,
    },
}

fn stop_arguments(id: &ContainerId) -> Vec<String> {
    ["container", "stop", "--time", "5", id.as_str()]
        .map(str::to_owned)
        .to_vec()
}

enum Evidence {
    Running(Init),
    Stopped(String),
    Acknowledged,
}

#[derive(Debug, PartialEq, Eq)]
pub enum StopFailure<E> {
    Evidence(&'static str),
    Effect(E),
}

enum JournalEffect {
    Observe,
    RetainStorage,
    Publish(CursorPublication),
    Stop(Vec<String>),
}

/// Issue effects from one checked journal cursor. The caller still owns the
/// live authority fence and must acknowledge publication after its exact CAS.
async fn stop_journal<E, F>(
    mut original: OriginalStop,
    mut effect: impl FnMut(JournalEffect) -> F,
) -> Result<(), StopFailure<E>>
where
    F: Future<Output = Result<Evidence, E>>,
{
    let container = original.container().clone();
    let init = original.original().cloned();
    let intent = original.intent();
    stop(container, init, intent, |action| {
        let reply = journal_effect(&mut original, action).map(&mut effect);
        async move {
            let task = reply.map_err(StopFailure::Evidence)?;
            task.await.map_err(StopFailure::Effect)
        }
    })
    .await
    .map_err(|failure| match failure {
        StopFailure::Evidence(reason) => StopFailure::Evidence(reason),
        StopFailure::Effect(failure) => failure,
    })
}

fn journal_effect(
    original: &mut OriginalStop,
    action: Effect,
) -> Result<JournalEffect, &'static str> {
    match action {
        Effect::Observe => Ok(JournalEffect::Observe),
        Effect::RetainStorage => Ok(JournalEffect::RetainStorage),
        Effect::PublishIntent(init) => original.issue(&init).map(JournalEffect::Publish),
        Effect::PublishClosure {
            original: init,
            digest,
        } => original
            .close(init.as_ref(), &digest)
            .map(JournalEffect::Publish),
        Effect::Stop(container) => Ok(JournalEffect::Stop(stop_arguments(&container))),
    }
}

async fn stop<E, F>(
    container: ContainerId,
    original: Option<Init>,
    intent: StopIntent,
    mut effect: impl FnMut(Effect) -> F,
) -> Result<(), StopFailure<E>>
where
    F: Future<Output = Result<Evidence, E>>,
{
    let seen = observe(&mut effect).await?;
    let observed = match &seen {
        Evidence::Running(init) => Some(init),
        _ => None,
    };
    let decision =
        stop_action(intent, original.as_ref(), observed).map_err(StopFailure::Evidence)?;
    let closed = match decision {
        StopAction::AlreadyClosed => return Ok(()),
        StopAction::RecordObservedClosure => seen,
        StopAction::PrepareOriginalStop => issue(container, original.as_ref(), &mut effect).await?,
    };
    let Evidence::Stopped(digest) = closed else {
        return Err(StopFailure::Evidence(
            "The original source closure is unavailable",
        ));
    };
    acknowledged(effect(Effect::PublishClosure { original, digest }).await)
}

async fn issue<E, F>(
    container: ContainerId,
    original: Option<&Init>,
    effect: &mut impl FnMut(Effect) -> F,
) -> Result<Evidence, StopFailure<E>>
where
    F: Future<Output = Result<Evidence, E>>,
{
    // Preserve custody while the verified source still runs.
    acknowledged(effect(Effect::RetainStorage).await)?;
    let init = same_init(observe(effect).await?, original)
        .ok_or(StopFailure::Evidence("The source init incarnation changed"))?;
    acknowledged(effect(Effect::PublishIntent(init.clone())).await)?;
    same_init(observe(effect).await?, Some(&init)).ok_or(StopFailure::Evidence(
        "The source changed before its original STOP",
    ))?;
    acknowledged(effect(Effect::Stop(container)).await)?;
    let closed = observe(effect).await?;
    if matches!(closed, Evidence::Stopped(_)) {
        Ok(closed)
    } else {
        Err(StopFailure::Evidence("The original source is not closed"))
    }
}

fn same_init(observed: Evidence, original: Option<&Init>) -> Option<Init> {
    let Evidence::Running(init) = observed else {
        return None;
    };
    original_init_current(original, Some(&init)).then_some(init)
}

async fn observe<E, F>(effect: &mut impl FnMut(Effect) -> F) -> Result<Evidence, StopFailure<E>>
where
    F: Future<Output = Result<Evidence, E>>,
{
    match effect(Effect::Observe).await.map_err(StopFailure::Effect)? {
        Evidence::Acknowledged => Err(StopFailure::Evidence(
            "The original source observation is unavailable",
        )),
        seen => Ok(seen),
    }
}

fn acknowledged<E>(reply: Result<Evidence, E>) -> Result<(), StopFailure<E>> {
    match reply.map_err(StopFailure::Effect)? {
        Evidence::Acknowledged => Ok(()),
        _ => Err(StopFailure::Evidence(
            "The original source effect was not acknowledged",
        )),
    }
}

#[cfg(test)]
mod tests;
