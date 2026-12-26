use super::{Observation, Original};
use crate::plan_move::{Phase, flight::Mode, read_retry::read_retry_delay};
use std::future::Future;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Run(Mode),
    Backoff(u32),
    Read,
}

pub struct Attempt<T> {
    pub phase: Phase,
    pub error: Option<String>,
    pub retirement: Option<T>,
}

pub enum Reply<T> {
    Attempt(Attempt<T>),
    Waited,
    Journal(Observation),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Failure<E> {
    Effect(E),
    JournalChanged,
    UnexpectedReply,
}

/// Drive retries while the original running ticket is current. An expired or
/// withdrawn ticket never makes the next read or starts another attempt.
pub async fn retry_original<T, E, F>(
    original: &Original,
    mut mode: Mode,
    mut current: impl FnMut() -> bool,
    mut effect: impl FnMut(Action) -> F,
) -> Result<Option<T>, Failure<E>>
where
    F: Future<Output = Result<Reply<T>, E>>,
{
    let mut retry = 1;
    loop {
        if !current() {
            return Ok(None);
        }
        let Reply::Attempt(result) = effect(Action::Run(mode)).await.map_err(Failure::Effect)?
        else {
            return Err(Failure::UnexpectedReply);
        };
        let Some(delay) = read_retry_delay(result.phase, retry, result.error.as_deref()) else {
            return Ok(result.retirement);
        };
        let Some(observed) = retry_read(delay, &mut current, &mut effect).await? else {
            return Ok(result.retirement);
        };
        if observed.original != *original {
            return Err(Failure::JournalChanged);
        }
        if observed.phase != Phase::RecoveryRequired {
            return Ok(result.retirement);
        }
        mode = Mode::resume(observed.phase, observed.dispatch_issued);
        retry += 1;
    }
}

async fn retry_read<T, E, F>(
    delay: u32,
    current: &mut impl FnMut() -> bool,
    effect: &mut impl FnMut(Action) -> F,
) -> Result<Option<Observation>, Failure<E>>
where
    F: Future<Output = Result<Reply<T>, E>>,
{
    if !current() {
        return Ok(None);
    }
    if !matches!(
        effect(Action::Backoff(delay))
            .await
            .map_err(Failure::Effect)?,
        Reply::Waited
    ) {
        return Err(Failure::UnexpectedReply);
    }
    if !current() {
        return Ok(None);
    }
    match effect(Action::Read).await.map_err(Failure::Effect)? {
        Reply::Journal(observed) => Ok(Some(observed)),
        _ => Err(Failure::UnexpectedReply),
    }
}
