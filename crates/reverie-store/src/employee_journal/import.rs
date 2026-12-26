use super::{
    Error, Journal, draft, payload,
    write::{NewEntry, Refused, savings_limit},
};
use chrono::{DateTime, SecondsFormat};
use reverie_contracts::js_json::{self, Object, Value};
use rusqlite::{Connection, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};

const IMPORT_MAX: i64 = 2000;
const IMPORT_BATCH: usize = 50;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportRequest {
    owner: String,
    employee_id: String,
    now: i64,
    items: Box<RawValue>,
}

impl ImportRequest {
    pub(super) fn new(owner: &str, employee_id: &str, now: i64, items: Box<RawValue>) -> Self {
        Self {
            owner: owner.to_owned(),
            employee_id: employee_id.to_owned(),
            now,
            items,
        }
    }
}

pub(super) fn valid_batch(wire: &str) -> bool {
    serde_json::from_str::<Vec<Box<RawValue>>>(wire)
        .is_ok_and(|items| (1..=IMPORT_BATCH).contains(&items.len()))
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum ImportReply {
    Imported { results: Vec<ImportOutcome> },
    Refused(Refused),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportOutcome {
    legacy_id: f64,
    scope: Box<RawValue>,
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    entry_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

impl Journal {
    pub fn import_legacy(&self, request: ImportRequest) -> Result<ImportReply, Error> {
        self.import_guarded(request, || true)
    }

    pub(super) fn import_guarded(
        &self,
        request: ImportRequest,
        current: impl FnOnce() -> bool,
    ) -> Result<ImportReply, Error> {
        let items = js_json::parse(request.items.get(), 128);
        let valid = items
            .as_ref()
            .ok()
            .and_then(|value| draft::bounded_array(value, IMPORT_BATCH));
        let Some(items) = valid else {
            return Ok(ImportReply::Refused(Refused::invalid(
                "one to 50 import items required",
            )));
        };
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let cutover = tx.query_row(
            "SELECT COALESCE(MIN(at_ms), ?) FROM journal_imports WHERE owner = ? AND employee_id = ?",
            params![request.now, request.owner, request.employee_id],
            |row| row.get(0),
        )?;
        let mut results = Vec::with_capacity(items.len());
        for raw in items {
            results.push(import_one(&tx, &request, cutover, raw)?);
        }
        if !current() {
            return Err(Error::AuthorityChanged);
        }
        tx.commit()?;
        Ok(ImportReply::Imported { results })
    }
}

fn import_one(
    db: &Connection,
    request: &ImportRequest,
    cutover: i64,
    raw: &Value,
) -> Result<ImportOutcome, Error> {
    let parsed = match Item::parse(raw, request.now) {
        Ok(parsed) => parsed,
        Err(error) => return refused(raw, error),
    };
    let key = parsed
        .project
        .clone()
        .unwrap_or_else(|| format!("private:{}", request.employee_id));
    if already_imported(db, request, &parsed, &key)? {
        return outcome(&parsed, "duplicate", None);
    }
    let scope = parsed.project.as_ref().map_or_else(
        || "private".to_owned(),
        |project| format!("project:{project}"),
    );
    let encoded = match parsed.encode(&scope)? {
        Ok(encoded) => encoded,
        Err(error) => return refused(raw, error),
    };
    let bulk = parsed.at < cutover;
    let key_hash = format!(
        "{:x}",
        Sha256::digest(format!(
            "{}\n{key}\n{}\n{}\n{}",
            request.owner, parsed.table, parsed.id, parsed.at
        ))
    );
    let turn = format!("import-{}", &key_hash[..32]);
    let entry = NewEntry {
        owner: &request.owner,
        employee_id: &request.employee_id,
        room: "legacy-import",
        key: &turn,
        now: request.now,
        project: parsed.project.as_deref(),
    };
    if bulk && bulk_exhausted(db, &entry)? {
        return refused(raw, "import allowance used up");
    }
    if let Some(error) = savings_limit(db, &entry, bulk)? {
        return refused(raw, error.message);
    }
    let id = entry.write(db, &encoded)?;
    db.execute(
        "INSERT INTO journal_imports(owner, scope, legacy_table, legacy_id, legacy_ms, employee_id, entry_id, at_ms, bulk)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        params![request.owner, key, parsed.table, parsed.id, parsed.at, request.employee_id, id, request.now, bulk],
    )?;
    outcome(&parsed, "imported", Some(id))
}

fn already_imported(
    db: &Connection,
    request: &ImportRequest,
    item: &Item<'_>,
    key: &str,
) -> Result<bool, Error> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM journal_imports WHERE owner = ? AND scope = ? AND legacy_table = ?
          AND legacy_id = ? AND legacy_ms = ?)",
        params![request.owner, key, item.table, item.id, item.at],
        |row| row.get(0),
    )?)
}

fn bulk_exhausted(db: &Connection, entry: &NewEntry<'_>) -> Result<bool, Error> {
    let count: i64 = db.query_row(
        "SELECT COUNT(*) FROM journal_imports WHERE owner = ? AND employee_id = ? AND bulk = 1",
        params![entry.owner, entry.employee_id],
        |row| row.get(0),
    )?;
    Ok(count >= IMPORT_MAX)
}

const IMPORT_FIELDS: &[&str] = &[
    "createdAt",
    "importance",
    "kind",
    "legacyId",
    "scope",
    "text",
];

struct Item<'a> {
    id: i64,
    at: i64,
    table: &'static str,
    kind: String,
    tag: &'static str,
    project: Option<String>,
    scope: &'a Value,
    text: &'a Value,
    importance: &'a Value,
}

impl<'a> Item<'a> {
    fn parse(raw: &'a Value, now: i64) -> Result<Self, &'static str> {
        let item = payload::object(raw)
            .filter(|object| object.len() == IMPORT_FIELDS.len())
            .ok_or("import item fields")?;
        let [
            Some(at),
            Some(importance),
            Some(kind),
            Some(id),
            Some(scope),
            Some(text),
        ] = [
            "createdAt",
            "importance",
            "kind",
            "legacyId",
            "scope",
            "text",
        ]
        .map(|field| item.get(field))
        else {
            return Err("import item fields");
        };
        let scope_text = payload::text(scope).ok_or("scope is private or a project id")?;
        let project = if scope_text == "private" {
            None
        } else if draft::units(scope).is_some_and(|units| draft::name(units, true)) {
            Some(scope_text)
        } else {
            return Err("scope is private or a project id");
        };
        let at = draft::positive_id(at)
            .filter(|at| *at <= now)
            .ok_or("original id and time")?;
        let id = draft::positive_id(id).ok_or("original id and time")?;
        let kind = payload::text(kind).ok_or("kind and importance")?;
        let (table, tag) = match kind.as_str() {
            "reflection" => ("memory", "lesson"),
            "episode" => ("memory", "personal-reflection"),
            "belief" => ("belief", "identity"),
            _ => return Err("kind and importance"),
        };
        if !matches!(
            payload::text(importance).as_deref(),
            Some("important" | "keystone")
        ) {
            return Err("kind and importance");
        }
        Ok(Self {
            id,
            at,
            table,
            kind,
            tag,
            project,
            scope,
            text,
            importance,
        })
    }

    fn encode(&self, scope: &str) -> Result<Result<payload::EncodedPayload, &'static str>, Error> {
        let time = DateTime::from_timestamp_millis(self.at)
            .ok_or(Error::InvalidStoredPayload)?
            .to_rfc3339_opts(SecondsFormat::Millis, true);
        let mut draft = self.draft(scope, &time);
        if let Err(error) = draft::validate(&draft) {
            return Ok(Err(error));
        }
        payload::set(
            &mut draft,
            "annotations",
            payload::fields([
                ("importance", self.importance.clone()),
                ("provenance", payload::string("imported")),
            ]),
        );
        let record = payload::fields([
            ("draft", Value::Object(draft)),
            (
                "imported",
                payload::fields([
                    ("scope", payload::string(scope)),
                    ("legacyId", Value::Number(self.id as f64)),
                    ("createdAt", payload::string(&time)),
                    ("kind", payload::string(&self.kind)),
                ]),
            ),
        ]);
        Ok(Ok(
            payload::encode_value(&record).ok_or(Error::InvalidStoredPayload)?
        ))
    }

    fn draft(&self, scope: &str, time: &str) -> Object {
        let reference = format!(
            "old {scope} {} #{} ({}, {time})",
            self.table, self.id, self.kind
        );
        let mut draft = Object::default();
        payload::set(&mut draft, "text", self.text.clone());
        payload::set(
            &mut draft,
            "tags",
            Value::Array(vec![payload::string(self.tag)]),
        );
        payload::set(
            &mut draft,
            "sources",
            Value::Array(vec![payload::fields([(
                "ref",
                payload::string(&reference),
            )])]),
        );
        payload::set(
            &mut draft,
            "annotations",
            payload::fields([("importance", self.importance.clone())]),
        );
        draft
    }
}

fn outcome(
    item: &Item<'_>,
    status: &'static str,
    entry_id: Option<i64>,
) -> Result<ImportOutcome, Error> {
    Ok(ImportOutcome {
        legacy_id: item.id as f64,
        scope: payload::raw(item.scope)?,
        status,
        entry_id,
        reason: None,
    })
}

fn refused(raw: &Value, reason: impl Into<String>) -> Result<ImportOutcome, Error> {
    let item = payload::object(raw);
    let scope = item
        .and_then(|item| item.get("scope"))
        .filter(|value| !matches!(value, Value::Null));
    let id = item.and_then(|item| item.get("legacyId"));
    let legacy_id = match id {
        Some(Value::Bool(true)) => 1.0,
        Some(Value::Number(number)) => *number,
        Some(value) => String::from_utf16_lossy(&js_string(value))
            .trim()
            .parse()
            .unwrap_or(0.0),
        None => 0.0,
    };
    let scope = scope.map_or_else(Vec::new, js_string);
    Ok(ImportOutcome {
        legacy_id,
        scope: payload::raw(&Value::String(scope))?,
        status: "refused",
        entry_id: None,
        reason: Some(reason.into()),
    })
}

fn js_string(value: &Value) -> Vec<u16> {
    match value {
        Value::String(value) => value.clone(),
        Value::Object(_) => "[object Object]".encode_utf16().collect(),
        Value::Array(items) => {
            let mut text = Vec::new();
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    text.push(u16::from(b','));
                }
                if !matches!(item, Value::Null) {
                    text.extend(js_string(item));
                }
            }
            text
        }
        _ => {
            let mut text = String::new();
            js_json::stringify(value, &mut text);
            text.encode_utf16().collect()
        }
    }
}
