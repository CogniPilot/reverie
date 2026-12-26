//! Bind the room batch to its retirement ledger update across process restarts.
use super::{Error, Journal, JournalOutcome, JournalPlan, Store, SyncResult, WindowInput, empty};
use crate::{
    StoreError, StoreFault,
    chat_archive::Week,
    chat_database::recover_archive,
    chat_retired::{Draft, with_lock},
    error::need,
};
use std::{io, path::Path};

pub struct Retirement<'a> {
    pub file: &'a Path,
    pub expected: Option<&'a str>,
    pub wire: &'a str,
}

impl Store {
    pub fn commit_room_retirement(
        &mut self,
        input: WindowInput<'_>,
        journal: Journal<'_>,
        retirement: Retirement<'_>,
    ) -> Result<SyncResult, Error> {
        let (batch, rooms) = self.window.diff(&input, Some(&journal))?;
        if empty(&batch) {
            return Err(Error::Refused(
                "Room retirement has no roster changes".into(),
            ));
        }
        let plan = JournalPlan {
            at: journal.at,
            default_week: journal.default_week,
            rooms,
        };
        let attempted = with_lock(retirement.file, |mut ledger| {
            let draft = ledger.stage(&self.source, retirement.expected, retirement.wire)?;
            let outcome = self
                .commit_named(journal.archive, &batch, &plan, draft.txn().into())
                .map_err(store_error)?;
            let mut result = self.finish_window(outcome, batch, input);
            match result.outcome {
                JournalOutcome::Committed => {
                    result.retirement_pending = ledger.finish(draft).is_err()
                }
                JournalOutcome::Rejected { .. } => {
                    // Settlement can still discard it from a fresh negative
                    // database receipt if cleanup itself is interrupted.
                    let _ = ledger.discard(&draft);
                }
                JournalOutcome::Held { .. } => result.retirement_pending = true,
            }
            Ok(result)
        });
        match attempted {
            Ok(result) => Ok(result),
            Err(error) if error.is_uncertain() => Ok(SyncResult {
                outcome: JournalOutcome::Held {
                    reason: "The room retirement transaction is unconfirmed".into(),
                },
                trimmed: Vec::new(),
                retirement_pending: true,
            }),
            Err(error) => Err(Error::Io(io::Error::other(error))),
        }
    }

    /// A positive receipt permits completing the retained ledger write. A
    /// negative receipt is authoritative only in the original database after
    /// its archive has recorded the missed commit as void.
    pub fn recover_room_retirement(
        &self,
        file: &Path,
        journal: Journal<'_>,
    ) -> Result<Option<String>, Error> {
        with_lock(file, |mut ledger| {
            let Some(draft) = ledger.load(&self.source)? else {
                return ledger.current();
            };
            if self.committed_receipt(draft.txn()).map_err(store_error)? {
                return ledger.finish(draft).map(Some);
            }
            self.confirm_missing_retirement(&draft, journal)?;
            ledger.discard(&draft)?;
            ledger.current()
        })
        .map_err(|error| Error::Io(io::Error::other(error)))
    }

    fn confirm_missing_retirement(
        &self,
        draft: &Draft,
        journal: Journal<'_>,
    ) -> crate::error::Result<()> {
        need(draft.original_database(&self.source), StoreFault::Changed)?;
        let week = Week::parse(&journal.default_week).map_err(StoreError::io)?;
        recover_archive(&self.source, journal.archive, &week, journal.at).map_err(store_error)?;
        need(
            !self.committed_receipt(draft.txn()).map_err(store_error)?,
            StoreFault::Changed,
        )
    }
}

fn store_error(error: Error) -> StoreError {
    StoreError::io(io::Error::other(error))
}
