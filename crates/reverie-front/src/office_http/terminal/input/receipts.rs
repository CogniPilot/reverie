//! The delivery task retains the input flight from reservation through settlement.
use super::{BUSY, HELD, NOT_ISSUED, Problem};
use crate::owner_identity::{READ_TIMEOUT, Reader};
use reverie_store::{
    StoreError,
    terminal_receipts::{self, Admission, InputOwner, Reservation, SettledEffect},
};
use std::{path::Path, sync::Arc};
use tokio::time::Instant;

pub(super) async fn reserve(
    reader: &Reader,
    owner: &Arc<InputOwner>,
    id: &str,
    write: impl FnOnce(&Path, &str) -> Result<Admission, StoreError> + Send + 'static,
) -> Result<Admission, Problem> {
    let deadline = Instant::now() + READ_TIMEOUT;
    let lease = owner.clone();
    let lookup = id.to_owned();
    let admission = reader
        .commit_to(Some(deadline), move |root| {
            lease.check(root).map_err(|_| ())?;
            write(root, &lookup).map_err(|_| ())
        })
        .await
        .map_err(|_| BUSY)?;
    // Only our new reservation can be closed here. No staging or typing
    // has been attempted. An earlier pending or uncertain effect stays held.
    if Instant::now() >= deadline
        && let Admission::Reserved(reservation) = admission
    {
        settle(
            reader,
            owner,
            id.to_owned(),
            reservation,
            SettledEffect::Refused,
        )
        .await?;
        return Err(NOT_ISSUED);
    }
    Ok(admission)
}

pub(super) async fn settle(
    reader: &Reader,
    owner: &Arc<InputOwner>,
    id: String,
    reservation: Reservation,
    effect: SettledEffect,
) -> Result<(), Problem> {
    let lease = owner.clone();
    reader
        .commit_to(None, move |root| {
            lease.check(root).map_err(|_| ())?;
            terminal_receipts::settle_effect(root, &id, &reservation, effect).map_err(|_| ())
        })
        .await
        .map_err(|_| HELD)
}

#[cfg(test)]
mod tests;
