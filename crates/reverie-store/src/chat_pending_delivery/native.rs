//! Stage native destination receipts before publishing the source message.
use super::{Error, LIMIT, NATIVE_POST, Receipt, State, Store, open::check_open_file};
use rusqlite::{Connection, TransactionBehavior, params};
use std::{io, path::Path, time::Duration};

pub(super) fn filter_committed(file: &Path, receipts: &mut Vec<Receipt>) -> Result<(), Error> {
    if receipts
        .iter()
        .any(|receipt| receipt.id.starts_with(NATIVE_POST))
    {
        let root = file
            .parent()
            .ok_or(Error::Refused("Invalid chat delivery path"))?;
        crate::chat_database::office_rooms::retain_committed_deliveries(root, receipts)
            .map_err(io::Error::other)?;
    }
    Ok(())
}

impl Store {
    pub(super) fn filter_native(&self, receipts: &mut Vec<Receipt>) -> Result<(), Error> {
        filter_committed(&self.path, receipts)?;
        check_open_file(&self.path, self.identity, &self.db)
    }

    /// The caller holds the chat write reservation. A receipt becomes visible
    /// only when the source message transaction is committed.
    pub(crate) fn stage_native(
        &mut self,
        chat: &Connection,
        receipts: &[Receipt],
    ) -> Result<(), Error> {
        if receipts.is_empty() {
            return Ok(());
        }
        if receipts
            .iter()
            .any(|receipt| receipt.state != State::Queued || !receipt.id.starts_with(NATIVE_POST))
        {
            return Err(Error::Refused("Invalid native chat delivery receipt"));
        }
        self.db.busy_timeout(Duration::from_millis(250))?;
        let ledger = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_open_file(&self.path, self.identity, &ledger)?;
        let count = |db: &Connection| {
            db.query_row("SELECT count(*) FROM pending", [], |row| {
                row.get::<_, i64>(0)
            })
        };
        let requested = i64::try_from(receipts.len())
            .map_err(|_| Error::Refused("Too many chat recipients"))?;
        if count(&ledger)?.saturating_add(requested) > LIMIT {
            reap_unpublished(chat, &ledger)?;
            if count(&ledger)?.saturating_add(requested) > LIMIT {
                return Err(Error::Refused("Pending delivery limit reached"));
            }
        }
        {
            let mut insert =
                ledger.prepare_cached("INSERT INTO pending VALUES (?1,?2,?3,?4,?5,?6,'queued')")?;
            for receipt in receipts {
                insert.execute(params![
                    receipt.id,
                    receipt.session_id,
                    receipt.room_id,
                    receipt.message_id,
                    receipt.passive,
                    receipt.at
                ])?;
            }
        }
        check_open_file(&self.path, self.identity, &ledger)?;
        Ok(ledger.commit()?)
    }

    /// The Office has confirmed that the source message transaction rolled back.
    pub(crate) fn discard_native(&mut self, ids: &[String]) -> Result<(), Error> {
        let ledger = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_open_file(&self.path, self.identity, &ledger)?;
        {
            let mut remove =
                ledger.prepare_cached("DELETE FROM pending WHERE id = ?1 AND state = 'queued'")?;
            for id in ids.iter().filter(|id| id.starts_with(NATIVE_POST)) {
                remove.execute([id])?;
            }
        }
        check_open_file(&self.path, self.identity, &ledger)?;
        Ok(ledger.commit()?)
    }
}

fn reap_unpublished(chat: &Connection, ledger: &Connection) -> Result<(), Error> {
    let mut candidates = ledger.prepare_cached(
        "SELECT id, roomId, messageId FROM pending WHERE id GLOB ?1 AND state = 'queued'",
    )?;
    let mut rows = candidates.query([format!("{NATIVE_POST}*")])?;
    let mut source =
        chat.prepare_cached("SELECT 1 FROM messages WHERE room_id = ?1 AND id = ?2")?;
    let mut uncommitted = Vec::new();
    while let Some(row) = rows.next()? {
        let room: String = row.get(1)?;
        let message: String = row.get(2)?;
        if !source.exists(params![room, message])? {
            uncommitted.push(row.get::<_, String>(0)?);
        }
    }
    let mut remove =
        ledger.prepare_cached("DELETE FROM pending WHERE id = ?1 AND state = 'queued'")?;
    for id in uncommitted {
        remove.execute([id])?;
    }
    Ok(())
}
