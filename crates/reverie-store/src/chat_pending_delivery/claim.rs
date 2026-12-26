//! Compare-and-set the exact delivery batch before any pane input.
use super::{Error, NATIVE_POST, Receipt, Store, open::check_open_file};
use crate::chat_database::office_rooms::{LockedChat, committed_deliveries};
use reverie_core::chat_delivery::{MAX_WAKE_RECEIPTS, wake_prompt};
use rusqlite::{Connection, ErrorCode, OptionalExtension, TransactionBehavior, params};
use std::{collections::HashSet, io, path::Path, time::Duration};

#[derive(Debug, PartialEq, Eq)]
pub enum WakeClaim {
    Ready(String),
    Stale(Vec<String>),
}

impl Store {
    /// The committed ledger supplies the exact prompt and moves its receipts to uncertain.
    /// Contention defers the whole batch without issuing a prompt.
    pub fn claim(&mut self, session: &str, ids: &[String]) -> Result<Option<WakeClaim>, Error> {
        if ids.is_empty() {
            return Ok(Some(WakeClaim::Ready(wake_prompt(std::iter::empty()))));
        }
        if session.is_empty()
            || ids.len() > MAX_WAKE_RECEIPTS
            || ids.iter().collect::<HashSet<_>>().len() != ids.len()
        {
            return Err(Error::Refused("Invalid pending delivery batch"));
        }
        let timeout: u32 = self
            .db
            .pragma_query_value(None, "busy_timeout", |row| row.get(0))?;
        self.db.busy_timeout(Duration::ZERO)?;
        let result = self.claim_batch(session, ids);
        self.db
            .busy_timeout(Duration::from_millis(u64::from(timeout)))?;
        match result {
            Err(Error::Sqlite(error)) if contention(&error) => Ok(None),
            result => result.map(Some),
        }
    }

    fn claim_batch(&mut self, session: &str, ids: &[String]) -> Result<WakeClaim, Error> {
        // Native posting and exact reads take the chat reservation first too.
        let source = lock_sources(&self.path, ids)?;
        let ledger = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_open_file(&self.path, self.identity, &ledger)?;
        let (receipts, missing) = select_receipts(&ledger, source.as_ref(), session, ids)?;
        if !missing.is_empty() {
            return Ok(WakeClaim::Stale(missing));
        }
        let prompt = wake_prompt(
            receipts
                .iter()
                .map(|receipt| (receipt.room_id.as_str(), receipt.message_id.as_str())),
        );
        record_uncertainty(&ledger, session, ids)?;
        if let Some(chat) = source.as_ref() {
            chat.current().map_err(io::Error::other)?;
        }
        check_open_file(&self.path, self.identity, &ledger)?;
        ledger.commit()?;
        Ok(WakeClaim::Ready(prompt))
    }
}

fn lock_sources(path: &Path, ids: &[String]) -> Result<Option<LockedChat>, Error> {
    if !ids.iter().any(|id| id.starts_with(NATIVE_POST)) {
        return Ok(None);
    }
    let root = path
        .parent()
        .ok_or(Error::Refused("Invalid chat delivery path"))?;
    LockedChat::at(root, Duration::ZERO).map_err(|error| match error {
        crate::chat_database::Error::Sqlite(error) => error.into(),
        other => io::Error::other(other).into(),
    })
}

fn contention(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
    )
}

fn select_receipts(
    ledger: &Connection,
    source: Option<&LockedChat>,
    session: &str,
    ids: &[String],
) -> Result<(Vec<Receipt>, Vec<String>), Error> {
    let mut select = ledger.prepare_cached(
        "SELECT id, sessionId, roomId, messageId, passive, at, state FROM pending
         WHERE id = ?1 AND sessionId = ?2 AND state = 'queued'",
    )?;
    let mut receipts = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(receipt) = select
            .query_row(params![id, session], Receipt::read)
            .optional()?
        {
            receipts.push(receipt);
        }
    }
    let visible = source
        .map(|chat| committed_deliveries(&chat.db, &receipts))
        .transpose()
        .map_err(io::Error::other)?
        .unwrap_or_default();
    let eligible: HashSet<_> = receipts
        .iter()
        .filter(|row| !row.id.starts_with(NATIVE_POST) || visible.contains(&row.id))
        .map(|row| row.id.as_str())
        .collect();
    let missing = ids
        .iter()
        .filter(|id| !eligible.contains(id.as_str()))
        .cloned()
        .collect();
    Ok((receipts, missing))
}

fn record_uncertainty(ledger: &Connection, session: &str, ids: &[String]) -> Result<(), Error> {
    let mut update = ledger.prepare_cached(
        "UPDATE pending SET state = 'uncertain'
         WHERE id = ?1 AND sessionId = ?2 AND state = 'queued'",
    )?;
    for id in ids {
        if update.execute(params![id, session])? != 1 {
            return Err(Error::Refused("Pending delivery changed while claiming it"));
        }
    }
    Ok(())
}
