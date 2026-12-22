mod view;

use super::{Error, Journal, draft, outcome, write::VisibleMessage};
use regex::Regex;
use reverie_contracts::js_json::Value;
use rusqlite::{Connection, OptionalExtension, Params, Row, params};
use serde::Deserialize;
use std::{collections::HashSet, sync::LazyLock};

const PAGE: i64 = 20;
const RECALL_POOL: usize = 20;
const RECALL_RESULTS: usize = 2;
const OUTCOMES_SHOWN: usize = 3;
const OPEN_PROMISES: usize = 3;
const ENTRY_COLUMNS: &str =
    "j.id, j.employee_id, j.room_id, j.turn_id, j.committed_ms, j.payload, j.project,
    EXISTS(SELECT 1 FROM journal_links l WHERE l.target_id = j.id AND l.kind = 'supersedes')";
const PRIVATE_ROOM: &str =
    "j.owner = ?1 AND j.employee_id = ?2 AND j.project IS NULL AND (?3 IS NULL OR j.room_id = ?3)";
const OPEN: &str = "j.owner = ?1 AND j.employee_id = ?2 AND j.project IS NULL
    AND EXISTS (SELECT 1 FROM json_each(json_extract(j.payload, '$.draft.tags')) WHERE value = 'promise')
    AND NOT EXISTS(SELECT 1 FROM journal_links l WHERE l.target_id = j.id AND l.kind = 'supersedes')
    AND j.id NOT IN (SELECT entry_id FROM journal_imports)
    AND NOT EXISTS (SELECT 1 FROM journal_outcomes o JOIN journal_entries c ON c.id = o.entry_id
      WHERE o.target_id = j.id AND o.status <> 'result' AND c.owner = j.owner AND c.employee_id = j.employee_id AND c.project IS NULL
        AND NOT EXISTS (SELECT 1 FROM journal_links s JOIN journal_entries r ON r.id = s.entry_id WHERE s.target_id = o.entry_id
          AND s.kind = 'supersedes' AND r.owner = j.owner AND r.employee_id = j.employee_id AND r.project IS NULL))";

static WORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[\p{L}\p{N}]+(?:['’][\p{L}\p{N}]+)*").expect("constant journal search token")
});

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ReadScope {
    pub(super) owner: String,
    pub(super) employee_id: String,
    pub(super) room_id: Option<String>,
    pub(super) project: Option<String>,
}

#[derive(Deserialize)]
pub struct ReadRequest {
    pub(super) scope: ReadScope,
    pub(super) now: i64,
    #[serde(flatten)]
    pub(super) query: ReadQuery,
}

impl ReadRequest {
    /// The caller must admit the primary owner and resolve the employee first.
    pub fn primary_owner_page(employee_id: String, before: Option<u64>, now: i64) -> Self {
        Self {
            scope: ReadScope {
                owner: String::new(),
                employee_id,
                room_id: None,
                project: None,
            },
            query: ReadQuery::OwnerPage {
                before: before.map(|id| id as f64),
            },
            now,
        }
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(super) enum ReadQuery {
    Recall {
        query: String,
    },
    Map {
        query: Option<String>,
        before: Option<f64>,
    },
    OwnerPage {
        before: Option<f64>,
    },
    Receipt {
        turn_id: String,
    },
    Brief {
        limit: f64,
    },
    Highlights {
        limit: f64,
    },
}

impl Journal {
    pub fn read(
        &self,
        request: ReadRequest,
        mut observe: impl FnMut(&str, &str) -> Result<Option<VisibleMessage>, Error>,
    ) -> Result<String, Error> {
        let ReadRequest { scope, now, query } = request;
        scope.validate()?;
        let snapshot = self.db.unchecked_transaction()?;
        let store = Read {
            db: &snapshot,
            scope: &scope,
            now,
        };
        let response = match query {
            ReadQuery::Recall { query } => {
                validate_search(&query)?;
                store.recall_view(&query, &mut observe)
            }
            ReadQuery::Map { query, before } => {
                if let Some(query) = query.as_deref() {
                    validate_search(query)?;
                }
                store.map_view(query.as_deref(), cursor(before)?)
            }
            ReadQuery::OwnerPage { before } => store.owner_page(cursor(before)?),
            ReadQuery::Receipt { turn_id } => store.receipt_view(&turn_id),
            ReadQuery::Brief { limit } => store.brief_view(limit.clamp(0.0, 20.0) as u8),
            ReadQuery::Highlights { limit } => store.highlights(highlight_limit(limit)?),
        }?;
        snapshot.commit()?;
        Ok(response)
    }
}

fn highlight_limit(limit: f64) -> Result<u8, Error> {
    draft::positive_id(&Value::Number(limit))
        .filter(|limit| *limit <= 10)
        .map(|limit| limit as u8)
        .ok_or(Error::InvalidRead("limit must be 1 to 10"))
}

fn cursor(before: Option<f64>) -> Result<Option<i64>, Error> {
    before
        .map(|value| {
            draft::positive_id(&Value::Number(value))
                .ok_or(Error::InvalidRead("before must be an entry id"))
        })
        .transpose()
}

fn validate_search(query: &str) -> Result<(), Error> {
    let units: Vec<_> = query.encode_utf16().collect();
    if units.len() > 300 || reverie_core::chat_message::trim(&units).is_empty() {
        return Err(Error::InvalidRead("bounded query required"));
    }
    Ok(())
}

struct Read<'a> {
    db: &'a Connection,
    scope: &'a ReadScope,
    now: i64,
}

impl ReadScope {
    pub(super) fn employee(actor: &reverie_core::office_access::employee::Caller) -> Self {
        Self {
            owner: actor.owner().unwrap_or_default().to_owned(),
            employee_id: actor.employee().to_owned(),
            room_id: None,
            project: None,
        }
    }

    fn validate(&self) -> Result<(), Error> {
        if self
            .project
            .as_ref()
            .is_some_and(|project| !draft::name(&project.encode_utf16().collect::<Vec<_>>(), true))
        {
            return Err(Error::InvalidRead("project id"));
        }
        if self
            .room_id
            .as_ref()
            .is_some_and(|room| !draft::name(&room.encode_utf16().collect::<Vec<_>>(), false))
        {
            return Err(Error::InvalidRead("room id"));
        }
        Ok(())
    }

    fn for_search(&self) -> Search<'_> {
        match self.project.as_deref() {
            Some(project) => Search {
                column: "j.project",
                value: project,
                fts: "journal_project_fts",
            },
            None => Search {
                column: "j.employee_id",
                value: &self.employee_id,
                fts: "journal_fts",
            },
        }
    }

    fn allows(&self, entry: &Entry) -> bool {
        self.room_id
            .as_ref()
            .is_none_or(|room| room == &entry.room_id)
            && match &self.project {
                Some(project) => entry.project.as_ref() == Some(project),
                None => entry.employee_id == self.employee_id,
            }
    }
}

struct Search<'a> {
    column: &'static str,
    value: &'a str,
    fts: &'static str,
}

struct Entry {
    id: i64,
    employee_id: String,
    room_id: String,
    turn_id: String,
    committed_ms: i64,
    payload: String,
    project: Option<String>,
    superseded: bool,
}

struct ReceiptRecord {
    id: i64,
    room_id: String,
    committed_ms: i64,
    payload_hash: String,
    payload: String,
}

impl Entry {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            employee_id: row.get(1)?,
            room_id: row.get(2)?,
            turn_id: row.get(3)?,
            committed_ms: row.get(4)?,
            payload: row.get(5)?,
            project: row.get(6)?,
            superseded: row.get(7)?,
        })
    }
}

impl Read<'_> {
    fn recall(&self, query: &str) -> Result<Vec<Entry>, Error> {
        let expression = expression(query);
        if expression.is_empty() {
            return Ok(Vec::new());
        }
        let Search { column, value, fts } = self.scope.for_search();
        let rows = collect(
            self.db,
            &format!(
                "SELECT {ENTRY_COLUMNS} FROM {fts} f JOIN journal_entries j ON j.id = f.rowid
              WHERE {fts} MATCH ?4 AND j.owner = ?1 AND {column} = ?2
                AND (?3 IS NULL OR j.room_id = ?3) ORDER BY rank, j.id DESC LIMIT {RECALL_POOL}"
            ),
            params![self.scope.owner, value, self.scope.room_id, expression],
            Entry::read,
        )?;
        let mut current = Vec::new();
        let mut seen = HashSet::new();
        for row in rows {
            self.current_record(row, &mut seen, &mut current)?;
        }
        self.include_outcomes(current)
    }

    fn include_outcomes(&self, entries: Vec<Entry>) -> Result<Vec<Entry>, Error> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for entry in entries {
            let outcome = if self.scope.project.is_none() && entry.project.is_none() {
                self.recall_outcome(entry.id)?
            } else {
                None
            };
            if seen.insert(entry.id) {
                out.push(entry);
            }
            if let Some(outcome) = outcome
                && seen.insert(outcome.id)
            {
                out.push(outcome);
            }
            if out.len() >= RECALL_RESULTS {
                break;
            }
        }
        out.truncate(RECALL_RESULTS);
        Ok(out)
    }

    fn current_record(
        &self,
        row: Entry,
        seen: &mut HashSet<i64>,
        out: &mut Vec<Entry>,
    ) -> Result<(), Error> {
        if let Some(current) = self.correction(row.id, false)?
            && seen.insert(current.id)
        {
            out.push(current);
        }
        if seen.insert(row.id) {
            out.push(row);
        }
        Ok(())
    }

    fn correction(&self, id: i64, private: bool) -> Result<Option<Entry>, Error> {
        let Search { column, value, .. } = self.scope.for_search();
        let scope = if private {
            PRIVATE_ROOM.to_owned()
        } else {
            format!("j.owner = ?1 AND {column} = ?2 AND (?3 IS NULL OR j.room_id = ?3)")
        };
        self.db.query_row(
            &format!("WITH RECURSIVE later(id) AS (
                SELECT l.entry_id FROM journal_links l JOIN journal_entries j ON j.id = l.entry_id
                  WHERE l.target_id = ?4 AND l.kind = 'supersedes' AND {scope}
                UNION
                SELECT l.entry_id FROM later JOIN journal_links l ON l.target_id = later.id AND l.kind = 'supersedes'
                  JOIN journal_entries j ON j.id = l.entry_id WHERE {scope})
              SELECT {ENTRY_COLUMNS} FROM later JOIN journal_entries j ON j.id = later.id ORDER BY j.id DESC LIMIT 1"),
            params![self.scope.owner, value, self.scope.room_id, id],
            Entry::read,
        ).optional().map_err(Error::from)
    }

    fn recall_outcome(&self, target: i64) -> Result<Option<Entry>, Error> {
        let params = params![
            self.scope.owner,
            self.scope.employee_id,
            self.scope.room_id,
            target
        ];
        let row = if let Some((entry_id, _, _)) = self.effective_close(target)? {
            self.entry(entry_id)?
        } else {
            self.db.query_row(
                &format!("SELECT {ENTRY_COLUMNS} FROM journal_outcomes o JOIN journal_entries j ON j.id = o.entry_id
                  WHERE o.target_id = ?4 AND o.status = 'result' AND {PRIVATE_ROOM} ORDER BY o.entry_id DESC LIMIT 1"),
                params, Entry::read,
            ).optional()?
        };
        let Some(row) = row else {
            return Ok(None);
        };
        // The legacy outcome view walks only private corrections in this room scope.
        let current = self.correction(row.id, true)?;
        Ok(current.or(Some(row)))
    }

    fn entry(&self, id: i64) -> Result<Option<Entry>, Error> {
        let record = self
            .db
            .query_row(
                &format!(
                    "SELECT {ENTRY_COLUMNS} FROM journal_entries j WHERE j.id = ? AND j.owner = ?"
                ),
                params![id, self.scope.owner],
                Entry::read,
            )
            .optional()?;
        Ok(record.filter(|entry| self.scope.allows(entry)))
    }

    fn page(&self, query: Option<&str>, before: Option<i64>) -> Result<Vec<Entry>, Error> {
        let Search { column, value, fts } = self.scope.for_search();
        let expression = query.map(expression);
        if expression.as_ref().is_some_and(String::is_empty) {
            return Ok(Vec::new());
        }
        let fts_filter = if expression.is_some() {
            format!(" AND j.id IN (SELECT rowid FROM {fts} WHERE {fts} MATCH ?5)")
        } else {
            " AND ?5 IS NULL".into()
        };
        let before_filter = if before.is_some() {
            "j.id < ?4"
        } else {
            "?4 IS NULL"
        };
        collect(
            self.db,
            &format!(
                "SELECT {ENTRY_COLUMNS} FROM journal_entries j WHERE j.owner = ?1 AND {column} = ?2
              AND (?3 IS NULL OR j.room_id = ?3) AND {before_filter}{fts_filter}
              ORDER BY j.id DESC LIMIT ?6"
            ),
            params![
                self.scope.owner,
                value,
                self.scope.room_id,
                before,
                expression,
                PAGE + 1
            ],
            Entry::read,
        )
    }

    fn receipt(&self, turn: &str) -> Result<(Vec<ReceiptRecord>, Vec<Attempt>), Error> {
        if !super::draft::name(&turn.encode_utf16().collect::<Vec<_>>(), false) {
            return Err(Error::InvalidRead("turn message id required"));
        }
        let entries = collect(
            self.db,
            "SELECT id, room_id, committed_ms, payload_hash, payload FROM journal_entries
             WHERE owner = ?1 AND employee_id = ?2 AND (turn_id = ?3 OR turn_id GLOB ?4)
             ORDER BY id DESC LIMIT 11",
            params![
                self.scope.owner,
                self.scope.employee_id,
                turn,
                format!("{turn}:*")
            ],
            |row| {
                Ok(ReceiptRecord {
                    id: row.get(0)?,
                    room_id: row.get(1)?,
                    committed_ms: row.get(2)?,
                    payload_hash: row.get(3)?,
                    payload: row.get(4)?,
                })
            },
        )?;
        let attempts = collect(self.db,
            "SELECT at_ms, outcome, gates, entry_id FROM journal_attempts WHERE owner = ? AND employee_id = ? AND turn_id = ?
             ORDER BY id DESC LIMIT 10",
            params![self.scope.owner, self.scope.employee_id, turn],
            |row| Ok(Attempt {
                at_ms: row.get(0)?, outcome: row.get(1)?, gates: row.get(2)?, entry_id: row.get(3)?,
            }),
        )?;
        Ok((entries, attempts))
    }

    fn outcomes(&self, id: i64, promise: bool) -> Result<OutcomeData, Error> {
        let scope = params![
            self.scope.owner,
            self.scope.employee_id,
            self.scope.room_id,
            id
        ];
        let source = format!(
            "FROM journal_outcomes o JOIN journal_entries j ON j.id = o.entry_id WHERE o.target_id = ?4 AND {PRIVATE_ROOM}"
        );
        let total = self
            .db
            .query_row(&format!("SELECT COUNT(*) {source}"), scope, |row| {
                row.get(0)
            })?;
        let recent = collect(
            self.db,
            &format!(
                "SELECT o.entry_id, o.status, j.committed_ms {source} ORDER BY o.entry_id DESC LIMIT {OUTCOMES_SHOWN}"
            ),
            scope,
            outcome_row,
        )?;
        let close = if promise {
            self.effective_close(id)?
        } else {
            None
        };
        let superseded = self.has_scoped_correction(id)?;
        Ok(OutcomeData {
            recent,
            total,
            close,
            superseded,
        })
    }

    fn has_scoped_correction(&self, id: i64) -> Result<bool, Error> {
        Ok(self.db.query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM journal_links l JOIN journal_entries j ON j.id = l.entry_id
              WHERE l.target_id = ?4 AND l.kind = 'supersedes' AND {PRIVATE_ROOM})"),
            params![self.scope.owner, self.scope.employee_id, self.scope.room_id, id],
            |row| row.get(0),
        )?)
    }

    fn effective_close(&self, id: i64) -> Result<Option<(i64, String, i64)>, Error> {
        outcome::effective_close(
            self.db,
            &self.scope.owner,
            &self.scope.employee_id,
            self.scope.room_id.as_deref(),
            id,
        )
    }

    fn superseded_by(&self, id: i64) -> Result<Vec<i64>, Error> {
        collect(
            self.db,
            "SELECT entry_id FROM journal_links WHERE target_id = ? AND kind = 'supersedes' ORDER BY entry_id",
            [id],
            |row| row.get(0),
        )
    }

    fn brief_rows(&self, limit: u8) -> Result<Vec<(Entry, bool)>, Error> {
        collect(self.db,
            &format!("WITH recent AS (
               SELECT id FROM journal_entries j WHERE j.owner = ?1 AND j.employee_id = ?2
                 AND NOT EXISTS (SELECT 1 FROM journal_links l WHERE l.target_id = j.id AND l.kind = 'supersedes')
                 AND j.id NOT IN (SELECT entry_id FROM journal_imports)
               ORDER BY j.id DESC LIMIT 200)
             SELECT {ENTRY_COLUMNS}, EXISTS(SELECT 1 FROM journal_entries j WHERE {OPEN} AND j.id = recent.id) AS open_promise
               FROM recent JOIN journal_entries j ON j.id = recent.id
               ORDER BY CASE json_extract(j.payload, '$.draft.annotations.importance')
                 WHEN 'keystone' THEN 3 WHEN 'important' THEN 2 WHEN 'notable' THEN 1 ELSE 0 END DESC, j.id DESC LIMIT ?3"),
            params![self.scope.owner, self.scope.employee_id, limit], |row| Ok((Entry::read(row)?, row.get("open_promise")?)),
        )
    }

    fn brief_summary(&self) -> Result<BriefSummary, Error> {
        let scope = params![self.scope.owner, self.scope.employee_id];
        let total: i64 = self.db.query_row(
            "SELECT COUNT(*) FROM journal_entries WHERE owner = ? AND employee_id = ?",
            scope,
            |row| row.get(0),
        )?;
        let open_total: i64 = self.db.query_row(
            &format!("SELECT COUNT(*) FROM journal_entries j WHERE {OPEN}"),
            scope,
            |row| row.get(0),
        )?;
        let due = "json_extract(j.payload, '$.draft.annotations.due')";
        let open = collect(
            self.db,
            &format!(
                "SELECT {ENTRY_COLUMNS} FROM journal_entries j WHERE {OPEN}
              ORDER BY {due} IS NULL, {due}, j.id LIMIT {OPEN_PROMISES}"
            ),
            scope,
            Entry::read,
        )?;
        Ok(BriefSummary {
            total,
            open,
            open_total,
        })
    }
}

fn outcome_row(row: &Row<'_>) -> rusqlite::Result<(i64, String, i64)> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
}

struct Attempt {
    at_ms: i64,
    outcome: String,
    gates: String,
    entry_id: Option<i64>,
}

struct BriefSummary {
    total: i64,
    open: Vec<Entry>,
    open_total: i64,
}

type OutcomeRow = (i64, String, i64);

struct OutcomeData {
    recent: Vec<OutcomeRow>,
    total: i64,
    close: Option<OutcomeRow>,
    superseded: bool,
}

fn collect<T>(
    db: &Connection,
    sql: &str,
    params: impl Params,
    map: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>, Error> {
    let mut statement = db.prepare(sql)?;
    let rows = statement.query_map(params, map)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn expression(query: &str) -> String {
    WORD.find_iter(query)
        .flat_map(|word| {
            let word = word.as_str();
            let compound = word.contains(['\'', '’']);
            word.split(['\'', '’'])
                .filter(move |part| !compound || part.encode_utf16().count() > 1)
        })
        .take(12)
        .map(|token| format!("\"{token}\""))
        .collect::<Vec<_>>()
        .join(" OR ")
}
