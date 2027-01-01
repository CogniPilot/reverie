//! A recovery reservation takes the same flight and document lock as input.

use super::{Edit, INVALID, InputOwner, Result, decode, document, prepare};
use crate::{
    StoreFault,
    boxed_recovery::{Attempt, Journal, OriginalProvider},
    error::need,
    owner_stop::OwnerStopJournal,
};
use reverie_core::ids::ProfileSessionId;
use std::time::Duration;

impl InputOwner {
    /// Publish a boxed provider hold only when input has no live flight or
    /// durable pending receipt. The caller still needs independent effect authority.
    pub fn reserve_boxed_recovery(
        &self,
        session: &ProfileSessionId,
        original: &OriginalProvider,
        completed: Option<&Attempt>,
    ) -> Result<Attempt> {
        let flight = self.flights.begin(session.as_str()).ok_or(INVALID)?;
        let root = self.flight_root(&flight)?;
        let leaf = format!("{session}.json");
        document(&leaf, &format!(".terminal-input-{leaf}.lock")).update_from(
            prepare(root)?,
            Duration::ZERO,
            |snapshot| {
                need(
                    decode(snapshot.existing())?.pending.is_none()
                        && !OwnerStopJournal::new(root.join("owner-stops"))
                            .pending(session.as_str()),
                    StoreFault::Changed,
                )?;
                let journal = Journal::new(root, session);
                let attempt = match completed {
                    Some(prior) => journal.reserve_after(original, prior),
                    None => journal.reserve(original),
                }?;
                Ok(Edit::Confirm(attempt))
            },
        )
    }
}
