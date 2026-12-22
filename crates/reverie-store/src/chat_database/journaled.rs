use super::{Batch, Error, Source, Store, check_current, connect, observed_txns};
use crate::{
    chat_archive::{Archive, Week, Writer},
    chat_journal::unvoided_transactions,
    private_fs::random_uuid,
};
use indexmap::IndexMap;
use reverie_contracts::js_json;
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::{collections::HashMap, io};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct JournalPlan {
    pub(super) at: f64,
    pub(super) default_week: String,
    pub(super) rooms: Vec<JournalRoom>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct JournalRoom {
    pub(super) id: String,
    pub(super) week: String,
    pub(super) name: Vec<u16>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum JournalOutcome {
    Committed,
    Rejected { reason: String },
    Held { reason: String },
}

impl Store {
    /// Coordinate archive appends and the installed SQLite transaction under
    /// the same directory exclusion used by gzip publication.
    pub(super) fn commit_journaled(
        &mut self,
        archive: &Archive,
        batch: &Batch,
        plan: &JournalPlan,
    ) -> Result<JournalOutcome, Error> {
        self.commit_journaled_checked(archive, batch, plan, || Ok(()), |_, ()| Ok(()))
    }

    pub(super) fn commit_journaled_checked<G>(
        &mut self,
        archive: &Archive,
        batch: &Batch,
        plan: &JournalPlan,
        admit: impl FnOnce() -> Result<G, Error>,
        check: impl FnOnce(&Connection, &G) -> Result<(), Error>,
    ) -> Result<JournalOutcome, Error> {
        let txn = random_uuid().map_err(io::Error::other)?;
        self.commit_with_receipt(archive, batch, plan, txn, admit, check)
    }

    pub(super) fn commit_named(
        &mut self,
        archive: &Archive,
        batch: &Batch,
        plan: &JournalPlan,
        txn: String,
    ) -> Result<JournalOutcome, Error> {
        self.commit_with_receipt(archive, batch, plan, txn, || Ok(()), |_, ()| Ok(()))
    }

    fn commit_with_receipt<G>(
        &mut self,
        archive: &Archive,
        batch: &Batch,
        plan: &JournalPlan,
        txn: String,
        admit: impl FnOnce() -> Result<G, Error>,
        check: impl FnOnce(&Connection, &G) -> Result<(), Error>,
    ) -> Result<JournalOutcome, Error> {
        let journal = JournalWrite::new(batch, plan, &txn)?;
        if journal.entries.is_empty() {
            return Ok(JournalOutcome::Committed);
        }
        let mut writer = match archive.writer() {
            Ok(writer) => writer,
            Err(error) => return Ok(rejected(format!("chat archive append failed: {error}"))),
        };
        if archive.recovery_pending() {
            return Ok(JournalOutcome::Held {
                reason: "The chat archive has an unresolved transaction".to_owned(),
            });
        }
        let guard = admit()?;

        if let Err(error) = journal.append(&mut writer) {
            let reason = format!("chat archive append failed: {error}");
            return Ok(if writer.may_have_written() {
                journal.void(&mut writer, reason)
            } else {
                rejected(reason)
            });
        }
        let Err(error) = self.write_checked(
            batch,
            super::WriteMode::Live,
            std::slice::from_ref(&txn),
            |db| check(db, &guard),
        ) else {
            return Ok(JournalOutcome::Committed);
        };
        let reason = format!("chat database commit failed: {error}");
        match self.committed_receipt(&txn) {
            Ok(true) => Ok(JournalOutcome::Committed),
            Ok(false) => Ok(journal.void(&mut writer, reason)),
            Err(error) => Ok(journal.hold(&writer, reason, error)),
        }
    }

    pub(super) fn committed_receipt(&self, id: &str) -> Result<bool, Error> {
        if !self.db.is_autocommit() {
            return Err(Error::Limit(
                "SQLite has not confirmed the failed transaction is closed",
            ));
        }
        check_current(&self.path, &self.source, &self.db)?;
        let exists = self
            .db
            .prepare_cached("SELECT 1 FROM txns WHERE id = ?")?
            .exists([id])?;
        check_current(&self.path, &self.source, &self.db)?;
        Ok(exists)
    }
}

/// Reconcile active journals before live writes or packing resume.
pub fn recover_archive(
    source: &Source,
    archive: &Archive,
    week: &Week,
    at: f64,
) -> Result<Vec<String>, Error> {
    let mut writer = archive.existing_writer()?;
    let flush = archive.recovery_pending();
    if let Some(writer) = &writer {
        writer.hold_for_recovery();
    }
    let (reader, selected) = connect(&source.path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    if selected != *source {
        return Err(Error::Replaced);
    }
    let Some(writer) = writer.as_mut() else {
        return Ok(Vec::new());
    };
    let ids = unvoided_transactions(writer.plain_files()?)?;
    let missing = observed_txns(&reader, &ids, false)?;
    check_current(&source.path, source, &reader)?;
    if !missing.is_empty() {
        let time = journal_time(at)?;
        let lines = missing
            .iter()
            .map(|id| void_line(id, &time))
            .collect::<Vec<_>>();
        writer.append(week, &lines)?;
    }
    check_current(&source.path, source, &reader)?;
    writer.finish_recovery(flush)?;
    Ok(missing)
}

struct JournalWrite<'a> {
    txn: &'a str,
    fallback: Week,
    entries: IndexMap<Week, Vec<String>>,
    void: String,
}

impl<'a> JournalWrite<'a> {
    fn new(batch: &Batch, plan: &JournalPlan, txn: &'a str) -> Result<Self, Error> {
        let fallback = Week::parse(&plan.default_week)?;
        let rooms = resolve_rooms(&plan.rooms)?;
        let header = LineHeader::new(txn, plan.at)?;
        let mut entries: IndexMap<Week, Vec<String>> = IndexMap::new();
        for room in &batch.rooms {
            let (week, _) = destination(&rooms, &room.id)?;
            entries.entry(week.clone()).or_default().push(header.line(
                Some("room"),
                &room.id,
                None,
                Some(("data", &room.data)),
            )?);
        }
        for message in &batch.messages {
            let (week, name) = destination(&rooms, &message.room_id)?;
            entries.entry(week.clone()).or_default().push(header.line(
                None,
                &message.room_id,
                Some(name),
                Some(("message", &message.data)),
            )?);
        }
        for id in &batch.deleted_rooms {
            entries
                .entry(fallback.clone())
                .or_default()
                .push(header.line(Some("room-deleted"), id, None, None)?);
        }
        let void = void_line(txn, &header.at);
        Ok(Self {
            txn,
            fallback,
            entries,
            void,
        })
    }

    fn append(&self, writer: &mut Writer<'_>) -> io::Result<()> {
        for (week, lines) in &self.entries {
            writer.append(week, lines)?;
        }
        Ok(())
    }

    fn void(self, writer: &mut Writer<'_>, reason: String) -> JournalOutcome {
        match writer.append(&self.fallback, std::slice::from_ref(&self.void)) {
            Ok(()) => rejected(reason),
            Err(error) => self.hold(writer, reason, error),
        }
    }

    fn hold(
        &self,
        writer: &Writer<'_>,
        reason: String,
        error: impl std::fmt::Display,
    ) -> JournalOutcome {
        writer.hold_for_recovery();
        JournalOutcome::Held {
            reason: format!(
                "archive transaction {} remains unresolved after {reason}: {error}",
                self.txn
            ),
        }
    }
}

fn rejected(reason: String) -> JournalOutcome {
    JournalOutcome::Rejected { reason }
}

fn resolve_rooms(rooms: &[JournalRoom]) -> Result<HashMap<&str, (Week, &[u16])>, Error> {
    let mut result = HashMap::new();
    for room in rooms {
        let week = Week::parse(&room.week)?;
        if result
            .insert(room.id.as_str(), (week, room.name.as_slice()))
            .is_some()
        {
            return Err(Error::Limit("Chat journal room destination is duplicated"));
        }
    }
    Ok(result)
}

fn destination<'a>(
    rooms: &'a HashMap<&str, (Week, &[u16])>,
    id: &str,
) -> Result<&'a (Week, &'a [u16]), Error> {
    rooms
        .get(id)
        .ok_or(Error::Limit("Chat journal room destination is missing"))
}

struct LineHeader {
    txn: String,
    at: String,
}

impl LineHeader {
    fn new(txn: &str, at: f64) -> Result<Self, Error> {
        Ok(Self {
            txn: format!("\"txn\":{}", quote(txn)),
            at: journal_time(at)?,
        })
    }

    fn line(
        &self,
        kind: Option<&str>,
        room: &str,
        name: Option<&[u16]>,
        data: Option<(&str, &str)>,
    ) -> Result<String, Error> {
        let mut line = String::from("{");
        if let Some(kind) = kind {
            line.push_str("\"kind\":");
            line.push_str(&quote(kind));
            line.push(',');
        }
        line.push_str(&self.txn);
        line.push_str(",\"roomId\":");
        line.push_str(&quote(room));
        if let Some(name) = name {
            line.push_str(",\"room\":");
            js_json::quote(&mut line, name);
        }
        line.push_str(",\"archivedAt\":");
        line.push_str(&self.at);
        if let Some((field, data)) = data {
            if data.contains(['\n', '\r']) {
                return Err(Error::Limit("Chat journal payload spans multiple lines"));
            }
            let _: &RawValue = serde_json::from_str(data)?;
            line.push(',');
            line.push_str(&quote(field));
            line.push(':');
            line.push_str(data);
        }
        line.push('}');
        Ok(line)
    }
}

fn journal_time(at: f64) -> Result<String, Error> {
    if !at.is_finite() {
        return Err(Error::Limit("Chat journal timestamp is not finite"));
    }
    let mut time = String::new();
    js_json::number(at, &mut time);
    Ok(time)
}

fn void_line(txn: &str, time: &str) -> String {
    format!(
        "{{\"kind\":\"void\",\"txn\":{},\"archivedAt\":{time}}}",
        quote(txn)
    )
}

fn quote(text: &str) -> String {
    let mut output = String::new();
    js_json::quote(&mut output, &text.encode_utf16().collect::<Vec<_>>());
    output
}
