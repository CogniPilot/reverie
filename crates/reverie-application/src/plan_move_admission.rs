//! Prepare and publish the exact plan move before granting a running flight.
use reverie_contracts::plan_move_status::MoveIntent;
use reverie_core::plan_move::activity::{Driver, Lease};
use serde::{Deserialize, Serialize};
use std::{
    future::Future,
    time::{SystemTime, UNIX_EPOCH},
};

const LIMIT: u32 = 100;
const CHANGED: &str = "The prepared move changed before launch";
const BAD_REPLY: &str = "The installed plan move preparation returned an invalid receipt";

#[derive(Serialize)]
#[serde(
    tag = "action",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum Step {
    Source,
    Archive,
    Reserve { request_digest: String },
    Publish { record: String },
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Reply {
    Source {
        snapshot: String,
        stock_replacement: bool,
    },
    Archived {
        count: u32,
    },
    Reserved {
        seed: String,
        epoch: String,
    },
    Published,
}

#[derive(Debug)]
pub enum Failure<E> {
    Refused(&'static str),
    Effect(E),
}

pub async fn prepare<E, F>(
    lease: &Lease,
    intent: &MoveIntent,
    owner: Option<&[u16]>,
    mut effect: impl FnMut(Step) -> F,
) -> Result<Lease, Failure<E>>
where
    F: Future<Output = Result<Reply, E>>,
{
    let (id, employee) = intent.scope().ok_or(Failure::Refused(CHANGED))?;
    let driver = lease
        .prepare(&id, &employee)
        .ok_or(Failure::Refused(CHANGED))?;
    let Reply::Source {
        snapshot,
        stock_replacement,
    } = run(&driver, &mut effect, Step::Source).await?
    else {
        return Err(Failure::Refused(BAD_REPLY));
    };
    let source = intent
        .prepare_source(&snapshot, stock_replacement)
        .map_err(Failure::Refused)?;
    let Reply::Archived { count } = run(&driver, &mut effect, Step::Archive).await? else {
        return Err(Failure::Refused(BAD_REPLY));
    };
    if count >= LIMIT {
        return Err(Failure::Refused(
            "The move registry is full with retained plan history",
        ));
    }
    let at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Failure::Refused("The move clock is unavailable"))?
        .as_millis() as f64;
    let waiting = intent
        .waiting(owner, &source.name, at)
        .ok_or(Failure::Refused("Invalid plan move reservation"))?;
    let record = if source.boxed {
        reserve(&driver, intent, waiting, &mut effect).await?
    } else {
        waiting
    };
    let Reply::Published = run(&driver, &mut effect, Step::Publish { record }).await? else {
        return Err(Failure::Refused(BAD_REPLY));
    };
    lease.start().ok_or(Failure::Refused(CHANGED))
}

async fn reserve<E, F>(
    driver: &Driver<'_>,
    intent: &MoveIntent,
    waiting: String,
    effect: &mut impl FnMut(Step) -> F,
) -> Result<String, Failure<E>>
where
    F: Future<Output = Result<Reply, E>>,
{
    if let Some(reason) = intent.boxed_reservation_refusal() {
        return Err(Failure::Refused(reason));
    }
    let step = Step::Reserve {
        request_digest: intent.digest().to_owned(),
    };
    let Reply::Reserved { seed, epoch } = run(driver, effect, step).await? else {
        return Err(Failure::Refused(BAD_REPLY));
    };
    intent
        .reservation(&waiting, &seed, &epoch)
        .ok_or(Failure::Refused(
            "The Docker reservation changed the approved move",
        ))
}

async fn run<E, F>(
    driver: &Driver<'_>,
    effect: &mut impl FnMut(Step) -> F,
    step: Step,
) -> Result<Reply, Failure<E>>
where
    F: Future<Output = Result<Reply, E>>,
{
    if !driver.current() {
        return Err(Failure::Refused(CHANGED));
    }
    let reply = effect(step).await.map_err(Failure::Effect)?;
    driver
        .current()
        .then_some(reply)
        .ok_or(Failure::Refused(CHANGED))
}

#[cfg(test)]
mod tests;
