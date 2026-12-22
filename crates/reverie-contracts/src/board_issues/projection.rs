//! Stored Board fields shared by the public view and employee context.
use super::{
    BoardError, Object, Snapshot, Units, Value, as_object, number,
    owners::{Roster, raw_owner, roster_rows},
    stringify, text,
};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

const HOUR_MS: f64 = 3_600_000.0;

#[derive(Default)]
struct Pace {
    planned: usize,
    done: usize,
    overdue: usize,
    overdue_ms: f64,
    early: usize,
}

#[derive(Default)]
struct Milestone {
    pace: Pace,
    done: usize,
    total: usize,
}

#[derive(Default)]
struct PaceByKey {
    owners: HashMap<Units, Pace>,
    owner_order: Vec<Units>,
    milestones: HashMap<Units, Milestone>,
}

pub(crate) struct Projection {
    pub(crate) rev: u64,
    pub(crate) key: String,
    pub(crate) owners: Object,
    pub(crate) pace: Value,
    pub(crate) assignments: Object,
}

impl Snapshot {
    /// Apply the roster observed by the authenticated listener to this revision.
    pub fn projection(&self, roster: &str, now: f64) -> Result<String, BoardError> {
        let rows = roster_rows(roster).ok_or_else(BoardError::unavailable)?;
        let projection = self.projection_for(&rows, now)?;
        let mut result = Object::default();
        result.set(
            "stateKey",
            Value::String(projection.key.encode_utf16().collect()),
        );
        result.set("ownerIds", Value::Object(projection.owners));
        result.set("pace", projection.pace);
        result.set("assignments", Value::Object(projection.assignments));
        Ok(stringify(&Value::Object(result)))
    }

    pub(crate) fn projection_for(
        &self,
        rows: &[Value],
        now: f64,
    ) -> Result<Projection, BoardError> {
        if !now.is_finite() {
            return Err(BoardError::unavailable());
        }
        let roster = Roster::from_rows(rows).ok_or_else(BoardError::unavailable)?;
        let owners = roster
            .display(&self.cards)
            .ok_or_else(BoardError::unavailable)?;
        let index = self.assignment_index();
        let mut assignments = Object::default();
        let mut people = Vec::with_capacity(rows.len());
        for row in rows {
            let (Some(id), Some(name)) = (
                as_object(row).and_then(|row| text(row.get("id"))),
                as_object(row).and_then(|row| text(row.get("name"))),
            ) else {
                return Err(BoardError::unavailable());
            };
            assignments.insert(id.to_vec(), index.summary(id, &self.cards));
            people.push(Value::Array(vec![
                Value::String(id.to_vec()),
                Value::String(name.to_vec()),
            ]));
        }
        let pace = PaceByKey::collect(&self.cards, &owners, now);
        let digest = Sha256::digest(stringify(&Value::Array(people)).as_bytes());
        let key = format!("{}.{}", self.rev, &crate::digest::hex(&digest.into())[..16]);
        Ok(Projection {
            rev: self.rev,
            key,
            owners,
            pace: pace.output(&self.milestones),
            assignments,
        })
    }
}

impl PaceByKey {
    fn collect(cards: &[Value], owners: &Object, now: f64) -> Self {
        let mut report = Self::default();
        for card in cards.iter().filter_map(as_object) {
            report.observe(card, owners, now);
        }
        report
    }

    fn observe(&mut self, card: &Object, owners: &Object, now: f64) {
        let owner = text(card.get("id"))
            .and_then(|id| text(owners.get_units(id)))
            .or_else(|| raw_owner(card))
            .filter(|owner| !owner.is_empty() && own_key(owner));
        let status = text(card.get("status")).unwrap_or_default();
        let done = status.iter().copied().eq("done".encode_utf16());
        let excluded = status.iter().copied().eq("wontdo".encode_utf16());
        if let Some(owner) = owner {
            let pace = self.owners.entry(owner.to_vec()).or_insert_with(|| {
                self.owner_order.push(owner.to_vec());
                Pace::default()
            });
            if !excluded {
                pace.observe(card, done, now);
            }
        }
        if let Some(milestone) = text(card.get("milestoneId")).filter(|_| !excluded) {
            let row = self.milestones.entry(milestone.to_vec()).or_default();
            row.total += 1;
            row.done += usize::from(done);
            row.pace.observe(card, done, now);
        }
    }

    fn output(mut self, ids: &[Units]) -> Value {
        let mut owners = Object::default();
        for id in self.owner_order {
            if let Some(pace) = self.owners.remove(&id) {
                owners.insert(id, Value::Object(pace.fields()));
            }
        }
        let mut milestones = Object::default();
        for id in ids.iter().filter(|id| own_key(id)) {
            let blank = Milestone::default();
            let entry = self.milestones.get(id).unwrap_or(&blank);
            let mut row = entry.pace.fields();
            row.set("done", Value::Number(entry.done as f64));
            row.set("total", Value::Number(entry.total as f64));
            milestones.insert(id.clone(), Value::Object(row));
        }
        let mut result = Object::default();
        result.set("owners", Value::Object(owners));
        result.set("milestones", Value::Object(milestones));
        Value::Object(result)
    }
}

impl Pace {
    fn observe(&mut self, card: &Object, done: bool, now: f64) {
        let Some(end) = number(card.get("end")) else {
            return;
        };
        if done && number(card.get("doneAt")).is_some_and(|finished| finished < end) {
            self.early += 1;
        }
        if end > now {
            return;
        }
        self.planned += 1;
        if done {
            self.done += 1;
        } else {
            self.overdue += 1;
            self.overdue_ms += now - end;
        }
    }

    fn fields(&self) -> Object {
        let verdict = match (self.overdue, self.early) {
            (0, 0) => "on-track",
            (0, _) => "ahead",
            _ => "behind",
        };
        let mut data = Object::default();
        data.set("plannedToDate", Value::Number(self.planned as f64));
        data.set("doneOfPlanned", Value::Number(self.done as f64));
        data.set("overdue", Value::Number(self.overdue as f64));
        data.set(
            "overdueHours",
            Value::Number(((self.overdue_ms / HOUR_MS) * 10.0).round() / 10.0),
        );
        data.set("early", Value::Number(self.early as f64));
        data.set("verdict", Value::String(verdict.encode_utf16().collect()));
        data
    }
}

// The previous pace document was a JavaScript object whose prototype property
// was not serialized as a pace row. Keep that wire behavior on existing boards.
fn own_key(key: &[u16]) -> bool {
    !key.iter().copied().eq("__proto__".encode_utf16())
}
