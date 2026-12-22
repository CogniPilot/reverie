//! One recovery prompt body may enter the selected composer. The mux retains
//! its own admission check and determines the outcome of submitting the body.
use crate::session_waits::confirmed_text;
use std::future::Future;

const COMPOSER_OBSERVATIONS: usize = 60;
const SUBMISSION_POLLS: usize = 75;
const INTERVAL_MS: u32 = 1000;

pub struct Composer {
    pub contents: Vec<u16>,
    pub working: bool,
    pub dialog_open: bool,
}

impl Composer {
    pub fn ready(&self, marker: &[u16]) -> bool {
        !self.working
            && !self.dialog_open
            && !marker.is_empty()
            && confirmed_text(&self.contents)
                .is_some_and(|visible| visible.windows(marker.len()).any(|window| window == marker))
    }
}

pub enum Effect {
    ObserveComposer,
    Submit(Vec<u16>),
    ObserveSubmission { check_admission: bool },
    Sleep(u32),
}

pub enum Evidence {
    Unavailable,
    Composer(Composer),
    Accepted,
    Refused,
    Pending,
    Submitted,
    Unconfirmed,
    Elapsed,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Failure<DriverError> {
    Driver(DriverError),
    Canceled,
    ComposerNotReady,
    WriteRefused,
    SubmissionUnconfirmed,
    WrongEvidence,
}

pub async fn deliver<DriverError, Reply>(
    prompt: &[u16],
    wait_for_marker: Option<&[u16]>,
    mut effect: impl FnMut(Effect) -> Reply,
) -> Result<(), Failure<DriverError>>
where
    Reply: Future<Output = Result<Evidence, DriverError>>,
{
    if let Some(marker) = wait_for_marker {
        wait_for_composer(marker, &mut effect).await?;
    }
    match effect(Effect::Submit(submission_text(prompt)))
        .await
        .map_err(Failure::Driver)?
    {
        Evidence::Accepted => confirm(&mut effect).await,
        Evidence::Unavailable => Err(Failure::Canceled),
        Evidence::Refused => Err(Failure::WriteRefused),
        _ => Err(Failure::WrongEvidence),
    }
}

async fn wait_for_composer<DriverError, Reply>(
    marker: &[u16],
    effect: &mut impl FnMut(Effect) -> Reply,
) -> Result<(), Failure<DriverError>>
where
    Reply: Future<Output = Result<Evidence, DriverError>>,
{
    for _ in 0..COMPOSER_OBSERVATIONS {
        match effect(Effect::ObserveComposer)
            .await
            .map_err(Failure::Driver)?
        {
            Evidence::Composer(composer) if composer.ready(marker) => return Ok(()),
            Evidence::Composer(_) => sleep(effect).await?,
            Evidence::Unavailable => return Err(Failure::Canceled),
            _ => return Err(Failure::WrongEvidence),
        }
    }
    Err(Failure::ComposerNotReady)
}

async fn confirm<DriverError, Reply>(
    effect: &mut impl FnMut(Effect) -> Reply,
) -> Result<(), Failure<DriverError>>
where
    Reply: Future<Output = Result<Evidence, DriverError>>,
{
    for _ in 0..SUBMISSION_POLLS {
        if observe(effect, true).await? {
            return Ok(());
        }
        sleep(effect).await?;
    }
    if observe(effect, false).await? {
        return Ok(());
    }
    Err(Failure::SubmissionUnconfirmed)
}

async fn observe<DriverError, Reply>(
    effect: &mut impl FnMut(Effect) -> Reply,
    check_admission: bool,
) -> Result<bool, Failure<DriverError>>
where
    Reply: Future<Output = Result<Evidence, DriverError>>,
{
    match effect(Effect::ObserveSubmission { check_admission })
        .await
        .map_err(Failure::Driver)?
    {
        Evidence::Submitted => Ok(true),
        Evidence::Pending => Ok(false),
        Evidence::Unconfirmed => Err(Failure::SubmissionUnconfirmed),
        Evidence::Unavailable => Err(Failure::Canceled),
        _ => Err(Failure::WrongEvidence),
    }
}

async fn sleep<DriverError, Reply>(
    effect: &mut impl FnMut(Effect) -> Reply,
) -> Result<(), Failure<DriverError>>
where
    Reply: Future<Output = Result<Evidence, DriverError>>,
{
    match effect(Effect::Sleep(INTERVAL_MS))
        .await
        .map_err(Failure::Driver)?
    {
        Evidence::Elapsed => Ok(()),
        _ => Err(Failure::WrongEvidence),
    }
}

/// The exact one-line body and final Enter requested from the terminal writer.
pub fn submission_text(prompt: &[u16]) -> Vec<u16> {
    let mut text = Vec::with_capacity(prompt.len() + 1);
    let mut previous_break = false;
    for &unit in prompt {
        let line_break = matches!(unit, 10 | 13);
        if !line_break || !previous_break {
            text.push(if line_break { 32 } else { unit });
        }
        previous_break = line_break;
    }
    text.push(13);
    text
}

#[cfg(test)]
mod tests;
