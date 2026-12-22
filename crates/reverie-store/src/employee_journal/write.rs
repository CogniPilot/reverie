use super::{Error, Journal, citation, draft, payload};
use reverie_contracts::{
    journal_intent,
    js_json::{self, Object, Value},
};
use reverie_core::journal_source::Verdict;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

const HOUR: i64 = 3_600_000;
const ATTEMPT_LIMIT: i64 = 120;
const SAVE_LIMIT: i64 = 30;
const PROJECT_LIMIT: i64 = 20;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveRequest {
    pub owner: String,
    pub employee_id: String,
    pub now: i64,
    pub room_id: String,
    pub turn_id: String,
    pub project: Option<String>,
    pub draft: Box<RawValue>,
}

/// Current chat observations supplied by the authenticated caller's room reader.
pub struct VisibleMessage {
    pub room_id: String,
    pub id: String,
    pub at: f64,
    pub text: Vec<u16>,
    pub from_self: bool,
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum SaveReply {
    Committed(Committed),
    Refused(Refused),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Committed {
    status: &'static str,
    entry_id: i64,
    turn_id: String,
    replayed: bool,
    payload_sha256: String,
    gates: Vec<Gate>,
    sources: Vec<Box<RawValue>>,
}

#[derive(Serialize)]
pub struct Refused {
    status: u16,
    pub(super) message: String,
    code: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    gates: Option<Vec<Gate>>,
}

impl Refused {
    pub(super) fn new(status: u16, message: impl Into<String>, code: &'static str) -> Self {
        Self {
            status,
            message: message.into(),
            code,
            gates: None,
        }
    }

    pub(super) fn invalid(message: impl Into<String>) -> Self {
        Self::new(400, message, "JOURNAL_INVALID")
    }

    pub fn agent_reply(&self) -> Result<super::AgentReply, Error> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Failure<'a> {
            success: bool,
            error: &'a str,
            error_code: &'static str,
            #[serde(skip_serializing_if = "Option::is_none")]
            gates: Option<&'a [Gate]>,
        }
        let body = serde_json::to_string(&Failure {
            success: false,
            error: &self.message,
            error_code: self.code,
            gates: self.gates.as_deref(),
        })?;
        Ok(super::AgentReply {
            status: self.status,
            body,
        })
    }
}

#[derive(Serialize)]
struct Gate {
    gate: &'static str,
    outcome: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
}

struct Progress {
    gates: Vec<Gate>,
    step: usize,
}

impl Progress {
    fn new() -> Self {
        let gates = [
            "fields",
            "turn_readable",
            "read_only",
            "reason",
            "source_window",
            "source_quote",
            "links",
            "commit",
        ]
        .map(|gate| Gate {
            gate,
            outcome: "not_evaluated",
            detail: None,
        });
        Self {
            gates: Vec::from(gates),
            step: 0,
        }
    }

    fn pass(&mut self) {
        self.gates[self.step].outcome = "pass";
        self.step += 1;
    }

    fn fail(
        mut self,
        db: &Connection,
        request: &SaveRequest,
        mut refused: Refused,
    ) -> Result<SaveReply, Error> {
        self.gates[self.step].outcome = "fail";
        self.gates[self.step].detail = Some(refused.message.clone());
        record(db, request, "refused", &self.gates, None)?;
        refused.gates = Some(self.gates);
        Ok(SaveReply::Refused(refused))
    }
}

type Admission<T> = Result<T, Refused>;

pub(super) struct Approved {
    pub(super) draft: Object,
    pub(super) turn: VisibleMessage,
    sources: Vec<Box<RawValue>>,
}

impl Journal {
    pub fn save(
        &self,
        request: SaveRequest,
        read: impl FnMut(&str, &str) -> Result<Option<VisibleMessage>, Error>,
    ) -> Result<SaveReply, Error> {
        self.save_guarded(request, read, || true)
    }

    pub(super) fn save_guarded(
        &self,
        request: SaveRequest,
        read: impl FnMut(&str, &str) -> Result<Option<VisibleMessage>, Error>,
        current: impl FnOnce() -> bool,
    ) -> Result<SaveReply, Error> {
        if let Err(error) = validate_request(&request) {
            return Ok(SaveReply::Refused(error));
        }
        if attempt_limit(&self.db, &request)? {
            return Ok(SaveReply::Refused(rate(
                "journal attempt limit reached for this hour; nothing was recorded",
            )));
        }
        let mut progress = Progress::new();
        let approved = observe(&request, &mut progress, read)?;
        // The chat callback has finished. Hold one write lock across the final
        // counter, link, replay and outcome observations and all their effects.
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let reply = if attempt_limit(&tx, &request)? {
            return Ok(SaveReply::Refused(rate(
                "journal attempt limit reached for this hour; nothing was recorded",
            )));
        } else {
            finish(&tx, &request, approved, progress)?
        };
        if !current() {
            return Err(Error::AuthorityChanged);
        }
        tx.commit()?;
        Ok(reply)
    }
}

fn validate_request(request: &SaveRequest) -> Admission<()> {
    let valid_name =
        |name: &str, project| draft::name(&name.encode_utf16().collect::<Vec<_>>(), project);
    if !valid_name(&request.room_id, false) || !valid_name(&request.turn_id, false) {
        return Err(Refused::invalid("room and turn message ids required"));
    }
    if request
        .project
        .as_deref()
        .is_some_and(|project| !valid_name(project, true))
    {
        return Err(Refused::invalid("project id"));
    }
    Ok(())
}

fn observe(
    request: &SaveRequest,
    progress: &mut Progress,
    mut read: impl FnMut(&str, &str) -> Result<Option<VisibleMessage>, Error>,
) -> Result<Admission<Approved>, Error> {
    let draft = match draft::validate_draft(request.draft.get()) {
        Ok(draft) => draft,
        Err(error) => return Ok(Err(Refused::invalid(error))),
    };
    progress.pass();
    let turn = read(&request.room_id, &request.turn_id)?;
    let has_reason = annotation(&draft, "reason").is_some();
    let turn = match observe_turn(turn, has_reason, progress) {
        Ok(turn) => turn,
        Err(error) => return Ok(Err(error)),
    };
    match review(&draft, turn.at, progress, read)? {
        Ok(sources) => Ok(Ok(Approved {
            draft,
            turn,
            sources,
        })),
        Err(error) => Ok(Err(error)),
    }
}

fn observe_turn(
    turn: Option<VisibleMessage>,
    has_reason: bool,
    progress: &mut Progress,
) -> Admission<VisibleMessage> {
    let unreadable = || {
        Refused::new(
            403,
            "turn message is not readable by this employee",
            "JOURNAL_TURN_UNREADABLE",
        )
    };
    let turn = turn.ok_or_else(unreadable)?;
    let (gate, _) = journal_intent::evaluate(Some(&turn.text), turn.from_self, has_reason);
    if matches!(gate, journal_intent::Gate::AuthoredByCaller) {
        return Err(Refused::new(
            403,
            "turn must be a message from someone else, not this employee",
            "JOURNAL_TURN_SELF",
        ));
    }
    progress.pass();
    if matches!(gate, journal_intent::Gate::ReadOnly) {
        return Err(Refused::new(
            403,
            "turn message is read-only; no journal write",
            "JOURNAL_READ_ONLY",
        ));
    }
    progress.pass();
    if !matches!(gate, journal_intent::Gate::Allowed) {
        return Err(Refused::new(
            403,
            "save_needs_reason_this_turn",
            "JOURNAL_NEEDS_REASON",
        ));
    }
    progress.pass();
    Ok(turn)
}

fn review(
    draft: &Object,
    turn_at: f64,
    progress: &mut Progress,
    mut read: impl FnMut(&str, &str) -> Result<Option<VisibleMessage>, Error>,
) -> Result<Admission<Vec<Box<RawValue>>>, Error> {
    let sources = draft
        .get("sources")
        .and_then(payload::array)
        .ok_or(Error::InvalidStoredPayload)?;
    let mut checks = Vec::with_capacity(sources.len());
    let mut late = None;
    let mut mismatch = None;
    let mut read: Option<&mut citation::Observer<'_>> = Some(&mut read);
    for source in sources {
        let check = citation::check(source, &mut read, Some(turn_at))?;
        let id = &check.id;
        let verdict = check.verdict;
        if verdict.window_failure() && late.is_none() {
            late = Some(Refused::new(
                403,
                format!("source {id}: {}", verdict.detail()),
                "JOURNAL_SOURCE_WINDOW",
            ));
        }
        if verdict == Verdict::Mismatch && mismatch.is_none() {
            mismatch = Some(Refused::new(
                400,
                format!("source {id}: quote is not an exact substring of the message"),
                "JOURNAL_SOURCE_QUOTE",
            ));
        }
        checks.push(check.render(false)?);
    }
    if let Some(error) = late {
        return Ok(Err(error));
    }
    progress.pass();
    if let Some(error) = mismatch {
        return Ok(Err(error));
    }
    progress.pass();
    Ok(Ok(checks))
}

fn field(object: &Object, name: &str) -> Result<String, Error> {
    object
        .get(name)
        .and_then(payload::text)
        .ok_or(Error::InvalidStoredPayload)
}

pub(super) fn annotation<'a>(draft: &'a Object, name: &str) -> Option<&'a Value> {
    draft
        .get("annotations")
        .and_then(payload::object)?
        .get(name)
}

fn finish(
    db: &Connection,
    request: &SaveRequest,
    approved: Admission<Approved>,
    mut progress: Progress,
) -> Result<SaveReply, Error> {
    let approved = match approved {
        Ok(approved) => approved,
        Err(error) => return progress.fail(db, request, error),
    };
    let append = match super::outcome::prepare(db, request, &approved)? {
        Ok(append) => append,
        Err(error) => return progress.fail(db, request, error),
    };
    progress.pass();
    let turn = payload::fields([
        ("roomId", payload::string(&approved.turn.room_id)),
        ("id", payload::string(&approved.turn.id)),
        ("at", Value::Number(approved.turn.at)),
    ]);
    let document = payload::fields([
        ("draft", Value::Object(approved.draft)),
        ("turn", turn),
        (
            "classification",
            payload::string("source-linked agent account; interpretation is not verified fact"),
        ),
    ]);
    let encoded = payload::encode_value(&document).ok_or(Error::InvalidStoredPayload)?;
    let (entry_id, replayed) = match append.commit(db, request, &encoded)? {
        Ok(receipt) => receipt,
        Err(error) => return progress.fail(db, request, error),
    };
    progress.pass();
    record(
        db,
        request,
        if replayed { "replayed" } else { "committed" },
        &progress.gates,
        Some(entry_id),
    )?;
    Ok(SaveReply::Committed(Committed {
        status: "committed",
        entry_id,
        turn_id: request.turn_id.clone(),
        replayed,
        payload_sha256: encoded.sha256,
        gates: progress.gates,
        sources: approved.sources,
    }))
}

fn record(
    db: &Connection,
    request: &SaveRequest,
    outcome: &str,
    gates: &[Gate],
    entry_id: Option<i64>,
) -> Result<(), Error> {
    db.execute(
        "INSERT INTO journal_attempts(owner, employee_id, turn_id, at_ms, outcome, gates, entry_id)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
        params![
            request.owner,
            request.employee_id,
            request.turn_id,
            request.now,
            outcome,
            serde_json::to_string(gates)?,
            entry_id
        ],
    )?;
    Ok(())
}

fn attempt_limit(db: &Connection, request: &SaveRequest) -> Result<bool, Error> {
    let count: i64 = db.query_row(
        "SELECT COUNT(*) FROM journal_attempts WHERE owner = ? AND employee_id = ? AND at_ms > ?",
        params![
            request.owner,
            request.employee_id,
            request.now.saturating_sub(HOUR)
        ],
        |row| row.get(0),
    )?;
    Ok(count >= ATTEMPT_LIMIT)
}

pub(super) fn savings_limit(
    db: &Connection,
    entry: &NewEntry<'_>,
    bulk: bool,
) -> Result<Option<Refused>, Error> {
    if !bulk && count_saves(db, entry, false)? >= SAVE_LIMIT {
        return Ok(Some(rate("journal save limit reached for this hour")));
    }
    if entry.project.is_some() && count_saves(db, entry, true)? >= PROJECT_LIMIT {
        return Ok(Some(rate("project journal save limit reached for today")));
    }
    Ok(None)
}

fn count_saves(db: &Connection, entry: &NewEntry<'_>, project: bool) -> Result<i64, Error> {
    let (condition, period) = if project {
        ("project IS NOT NULL", 24 * HOUR)
    } else {
        (
            "id NOT IN (SELECT entry_id FROM journal_imports WHERE bulk = 1)",
            HOUR,
        )
    };
    Ok(db.query_row(
        &format!(
            "SELECT COUNT(*) FROM journal_entries WHERE owner = ? AND employee_id = ?
          AND committed_ms > ? AND {condition}"
        ),
        params![
            entry.owner,
            entry.employee_id,
            entry.now.saturating_sub(period)
        ],
        |row| row.get(0),
    )?)
}

pub(super) struct NewEntry<'a> {
    pub owner: &'a str,
    pub employee_id: &'a str,
    pub room: &'a str,
    pub key: &'a str,
    pub now: i64,
    pub project: Option<&'a str>,
}

impl NewEntry<'_> {
    pub(super) fn write(
        &self,
        db: &Connection,
        encoded: &payload::EncodedPayload,
    ) -> Result<i64, Error> {
        let id = db.query_row(
            "INSERT INTO journal_entries(owner, employee_id, room_id, turn_id, committed_ms, payload_hash, payload, project)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
            params![self.owner, self.employee_id, self.room, self.key, self.now, encoded.sha256, encoded.text, self.project],
            |row| row.get(0),
        )?;
        db.execute(
            "INSERT INTO journal_fts(rowid, text) VALUES (?, ?)",
            params![id, encoded.private_index],
        )?;
        if self.project.is_some() {
            db.execute(
                "INSERT INTO journal_project_fts(rowid, text) VALUES (?, ?)",
                params![id, encoded.project_index],
            )?;
        }
        Ok(id)
    }

    pub(super) fn original(
        &self,
        db: &Connection,
    ) -> Result<Option<(i64, String, Option<String>)>, Error> {
        Ok(db.query_row(
            "SELECT id, payload_hash, project FROM journal_entries WHERE owner = ? AND employee_id = ? AND turn_id = ?",
            params![self.owner, self.employee_id, self.key],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).optional()?)
    }
}

fn rate(message: &'static str) -> Refused {
    Refused::new(429, message, "JOURNAL_RATE_LIMITED")
}

pub fn decode_observation(wire: &str) -> Result<VisibleMessage, Error> {
    let value = js_json::parse(wire, 16).map_err(|_| Error::InvalidObservation)?;
    let message = payload::object(&value).ok_or(Error::InvalidObservation)?;
    let at = match message.get("at") {
        Some(Value::Number(at)) if at.is_finite() => *at,
        _ => return Err(Error::InvalidObservation),
    };
    let text = message
        .get("text")
        .and_then(draft::units)
        .ok_or(Error::InvalidObservation)?;
    Ok(VisibleMessage {
        room_id: field(message, "roomId")?,
        id: field(message, "id")?,
        at,
        text: text.to_vec(),
        from_self: matches!(message.get("fromSelf"), Some(Value::Bool(true))),
    })
}
