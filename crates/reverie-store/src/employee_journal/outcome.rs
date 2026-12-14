use super::{
    Error, draft, payload,
    write::{Approved, NewEntry, Refused, SaveRequest, annotation, savings_limit},
};
use reverie_contracts::js_json::{self, Value};
use rusqlite::{Connection, OptionalExtension, params};

type Admission<T> = Result<T, Refused>;
type Original = (i64, String, Option<String>);

pub(super) struct Append {
    key: String,
    revision: Option<i64>,
    supersedes: Vec<i64>,
    related: Vec<i64>,
    outcome: Option<Outcome>,
    original: Option<Original>,
}

#[derive(Clone, Copy)]
struct Outcome {
    entry: i64,
    status: &'static str,
}

impl Outcome {
    fn from_draft(approved: &Approved) -> Option<Self> {
        let source = annotation(&approved.draft, "outcomeOf").and_then(payload::object)?;
        let entry = source.get("entry").and_then(draft::positive_id)?;
        let status = source.get("status").and_then(payload::text)?;
        let status = match status.as_str() {
            "done" => "done",
            "dropped" => "dropped",
            "result" => "result",
            _ => return None,
        };
        Some(Self { entry, status })
    }
}

pub(super) fn prepare(
    db: &Connection,
    request: &SaveRequest,
    approved: &Approved,
) -> Result<Admission<Append>, Error> {
    let supersedes = links(approved, "supersedes");
    let related = links(approved, "related");
    let revision = match check_links(db, request, approved.turn.at, &supersedes, &related)? {
        Ok(revision) => revision,
        Err(error) => return Ok(Err(error)),
    };
    let key = revision.map_or_else(
        || request.turn_id.clone(),
        |id| format!("{}:{id}", request.turn_id),
    );
    let outcome = Outcome::from_draft(approved);
    let original = entry(request, &key).original(db)?;
    let append = Append {
        key,
        revision,
        supersedes,
        related,
        outcome,
        original,
    };
    if append.original.is_none()
        && let Err(error) = append.check_outcome(db, request, approved)?
    {
        return Ok(Err(error));
    }
    Ok(Ok(append))
}

fn check_links(
    db: &Connection,
    request: &SaveRequest,
    turn_at: f64,
    supersedes: &[i64],
    related: &[i64],
) -> Result<Admission<Option<i64>>, Error> {
    let mut revision = None;
    for &target in supersedes.iter().chain(related) {
        let Some(prior) = Prior::find(db, request, target)? else {
            return Ok(Err(link(format!(
                "linked entry {target} is not an entry of this journal"
            ))));
        };
        if supersedes == [target] && prior.turn_key.split(':').next() == Some(&request.turn_id) {
            revision = Some(target);
        }
        if prior.is_later(turn_at, request.now)? {
            return Ok(Err(link(format!(
                "linked entry {target} is about a later turn than this one"
            ))));
        }
    }
    Ok(Ok(revision))
}

impl Append {
    fn check_outcome(
        &self,
        db: &Connection,
        request: &SaveRequest,
        approved: &Approved,
    ) -> Result<Admission<()>, Error> {
        if request.project.is_some()
            && (self.outcome.is_some() || annotation(&approved.draft, "due").is_some())
        {
            return Ok(Err(scope_refusal(
                "promises and outcomes are kept in your own journal, not a project",
            )));
        }
        if let Some(outcome) = self.outcome
            && let Err(error) = self.check_target(db, request, approved.turn.at, outcome)?
        {
            return Ok(Err(error));
        }
        for &target in &self.supersedes {
            if let Err(error) = self.check_replaced(db, request, approved, target)? {
                return Ok(Err(error));
            }
        }
        Ok(Ok(()))
    }

    fn check_target(
        &self,
        db: &Connection,
        request: &SaveRequest,
        turn_at: f64,
        outcome: Outcome,
    ) -> Result<Admission<()>, Error> {
        let id = outcome.entry;
        let Some(target) = Prior::find(db, request, id)? else {
            return Ok(Err(link(format!(
                "outcome entry {id} is not an entry of this journal"
            ))));
        };
        if target.project.is_some() {
            return Ok(Err(scope_refusal(format!(
                "outcome entry {id} is a project entry"
            ))));
        }
        if target.is_later(turn_at, request.now)? {
            return Ok(Err(link(format!(
                "outcome entry {id} is about a later turn than this one"
            ))));
        }
        if let Err(error) = target.tags_check(outcome)? {
            return Ok(Err(error));
        }
        if let Some(replacement) = replacement(db, id)? {
            return Ok(Err(target_refusal(format!(
                "entry {id} is superseded by #{replacement}; record the outcome on the current entry"
            ))));
        }
        if outcome.status != "result"
            && let Some((close, status, _)) =
                effective_close(db, &request.owner, &request.employee_id, None, id)?
            && self.supersedes != [close]
        {
            return Ok(Err(conflict(format!(
                "entry {id} is already {status} (#{close}); change that with a correction that supersedes #{close}"
            ))));
        }
        Ok(Ok(()))
    }

    fn check_replaced(
        &self,
        db: &Connection,
        request: &SaveRequest,
        approved: &Approved,
        target: i64,
    ) -> Result<Admission<()>, Error> {
        let closes: Option<i64> = db
            .query_row(
                "SELECT target_id FROM journal_outcomes WHERE entry_id = ? AND status <> 'result'",
                [target],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(entry) = closes {
            if !self
                .outcome
                .is_some_and(|outcome| outcome.status != "result" && outcome.entry == entry)
            {
                return Ok(Err(conflict(format!(
                    "#{target} closes entry {entry}; only another close of that same entry replaces it"
                ))));
            }
            if annotation(&approved.draft, "reason").is_none() {
                return Ok(Err(Refused::new(
                    400,
                    "changing how a promise was closed needs a reason",
                    "JOURNAL_OUTCOME_CONFLICT",
                )));
            }
        }
        if let Some((close, status, _)) =
            effective_close(db, &request.owner, &request.employee_id, None, target)?
        {
            return Ok(Err(Refused::new(
                409,
                format!(
                    "entry {target} is a promise already {status} (#{close}); it is not corrected, save a new promise"
                ),
                "JOURNAL_OUTCOME_CLOSED",
            )));
        }
        Ok(Ok(()))
    }

    pub(super) fn commit(
        self,
        db: &Connection,
        request: &SaveRequest,
        encoded: &payload::EncodedPayload,
    ) -> Result<Admission<(i64, bool)>, Error> {
        let entry = entry(request, &self.key);
        if let Some((id, hash, project)) = self.original {
            return Ok(
                if hash == encoded.sha256 && project.as_deref() == entry.project {
                    Ok((id, true))
                } else {
                    Err(turn_conflict(
                        "this turn already has a different saved entry",
                    ))
                },
            );
        }
        if let Some(revision) = self.revision
            && !current_revision(db, &entry, revision)?
        {
            return Ok(Err(turn_conflict(
                "correct the current entry in the same room and journal",
            )));
        }
        if let Some(error) = savings_limit(db, &entry, false)? {
            return Ok(Err(error));
        }
        let id = entry.write(db, encoded)?;
        write_links(db, id, &self.supersedes, &self.related)?;
        if let Some(outcome) = self.outcome {
            db.execute(
                "INSERT INTO journal_outcomes(entry_id, target_id, status) VALUES (?, ?, ?)",
                params![id, outcome.entry, outcome.status],
            )?;
        }
        Ok(Ok((id, false)))
    }
}

fn current_revision(db: &Connection, entry: &NewEntry<'_>, id: i64) -> Result<bool, Error> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM journal_entries e WHERE e.id = ? AND e.owner = ? AND e.employee_id = ?
          AND e.room_id = ? AND e.project IS ? AND NOT EXISTS
          (SELECT 1 FROM journal_links WHERE target_id = e.id AND kind = 'supersedes'))",
        params![id, entry.owner, entry.employee_id, entry.room, entry.project],
        |row| row.get(0),
    )?)
}

fn write_links(db: &Connection, id: i64, supersedes: &[i64], related: &[i64]) -> Result<(), Error> {
    let mut statement =
        db.prepare("INSERT INTO journal_links(entry_id, target_id, kind) VALUES (?, ?, ?)")?;
    for (kind, targets) in [("supersedes", supersedes), ("related", related)] {
        for target in targets {
            statement.execute(params![id, target, kind])?;
        }
    }
    Ok(())
}

fn entry<'a>(request: &'a SaveRequest, key: &'a str) -> NewEntry<'a> {
    NewEntry {
        owner: &request.owner,
        employee_id: &request.employee_id,
        room: &request.room_id,
        key,
        now: request.now,
        project: request.project.as_deref(),
    }
}

fn links(approved: &Approved, kind: &str) -> Vec<i64> {
    annotation(&approved.draft, kind)
        .and_then(payload::array)
        .unwrap_or_default()
        .iter()
        .filter_map(draft::positive_id)
        .collect()
}

struct Prior {
    turn_key: String,
    committed: i64,
    payload: Value,
    project: Option<String>,
}

impl Prior {
    fn find(db: &Connection, request: &SaveRequest, id: i64) -> Result<Option<Self>, Error> {
        let row: Option<(String, i64, String, Option<String>)> = db
            .query_row(
                "SELECT turn_id, committed_ms, payload, project FROM journal_entries
             WHERE id = ? AND owner = ? AND employee_id = ?",
                params![id, request.owner, request.employee_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        row.map(|(turn_key, committed, payload, project)| {
            let payload = js_json::parse(&payload, 16).map_err(|_| Error::InvalidStoredPayload)?;
            Ok(Self {
                turn_key,
                committed,
                payload,
                project,
            })
        })
        .transpose()
    }

    fn is_later(&self, turn_at: f64, now: i64) -> Result<bool, Error> {
        let Some(Value::Number(at)) = payload::object(&self.payload)
            .and_then(|value| value.get("turn"))
            .and_then(payload::object)
            .and_then(|value| value.get("at"))
        else {
            return Err(Error::InvalidStoredPayload);
        };
        Ok(*at > turn_at || self.committed > now)
    }

    fn tags_check(&self, outcome: Outcome) -> Result<Admission<()>, Error> {
        let tags = payload::object(&self.payload)
            .and_then(|value| value.get("draft"))
            .and_then(payload::object)
            .and_then(|value| value.get("tags"))
            .and_then(payload::array)
            .ok_or(Error::InvalidStoredPayload)?;
        let Outcome { entry, status } = outcome;
        if draft::has(tags, "promise") || (status == "result" && draft::has(tags, "decision")) {
            return Ok(Ok(()));
        }
        let message = if status == "result" {
            format!("a result is recorded on a decision or promise; entry {entry} is neither")
        } else {
            format!("{status} closes a promise; entry {entry} is not one")
        };
        Ok(Err(target_refusal(message)))
    }
}

fn replacement(db: &Connection, entry: i64) -> Result<Option<i64>, Error> {
    Ok(db.query_row(
        "SELECT entry_id FROM journal_links WHERE target_id = ? AND kind = 'supersedes' ORDER BY entry_id DESC LIMIT 1",
        [entry],
        |row| row.get(0),
    ).optional()?)
}

pub(super) fn effective_close(
    db: &Connection,
    owner: &str,
    employee: &str,
    room: Option<&str>,
    target: i64,
) -> Result<Option<(i64, String, i64)>, Error> {
    Ok(db.query_row(
        "SELECT o.entry_id, o.status, j.committed_ms FROM journal_outcomes o JOIN journal_entries j ON j.id = o.entry_id
         WHERE o.target_id = ?4 AND o.status <> 'result'
           AND j.owner = ?1 AND j.employee_id = ?2 AND j.project IS NULL AND (?3 IS NULL OR j.room_id = ?3)
           AND NOT EXISTS (
             SELECT 1 FROM journal_links l JOIN journal_entries r ON r.id = l.entry_id
             WHERE l.target_id = o.entry_id AND l.kind = 'supersedes' AND r.owner = ?1
               AND r.employee_id = ?2 AND r.project IS NULL AND (?3 IS NULL OR r.room_id = ?3)
           )
         ORDER BY o.entry_id DESC LIMIT 1",
        params![owner, employee, room, target],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).optional()?)
}

fn link(message: impl Into<String>) -> Refused {
    Refused::new(400, message, "JOURNAL_LINK")
}

fn scope_refusal(message: impl Into<String>) -> Refused {
    Refused::new(400, message, "JOURNAL_OUTCOME_SCOPE")
}

fn target_refusal(message: impl Into<String>) -> Refused {
    Refused::new(400, message, "JOURNAL_OUTCOME_TARGET")
}

fn conflict(message: impl Into<String>) -> Refused {
    Refused::new(409, message, "JOURNAL_OUTCOME_CONFLICT")
}

fn turn_conflict(message: &'static str) -> Refused {
    Refused::new(409, message, "JOURNAL_TURN_CONFLICT")
}
