//! The registry of terminal sessions and the document it saves as `mux-sessions.json`.
//!
//! The console's manager kept this registry as JavaScript objects and saved it with
//! `JSON.stringify(rows, null, 2)`. Live installations hold that file, and `reverie-mux` and
//! the standalone Office read it, so the bytes must not change with the writer. A [`Record`]
//! therefore keeps what a JavaScript object keeps: its own properties in creation order,
//! including a property that is present and undefined. Such a property is not written, and
//! it holds its place for a value assigned later, exactly as the manager's rows did.
//!
//! Every session also has a [`Registration`]: its id and a generation of its own, which
//! advances whenever the pane behind the id is replaced and never goes back while this owner
//! lives. A change names the registration its caller read and is refused when the session
//! has moved on.
use reverie_contracts::{
    js_json::{self, Object, Value},
    terminal_lane_v1::{Mutation, Refusal, Registration, SessionId},
};
use reverie_core::revision::Generation;
use std::collections::HashMap;

/// One session's saved properties, in the order a JavaScript object would list them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Record(Vec<(Vec<u16>, Option<Value>)>);

fn units(key: &str) -> Vec<u16> {
    key.encode_utf16().collect()
}

impl Record {
    /// A record read from JSON: every property is defined.
    pub fn from_object(object: Object) -> Self {
        Self(
            object
                .into_entries()
                .into_iter()
                .map(|(key, value)| (key, Some(value)))
                .collect(),
        )
    }

    /// Assign a property, as `record[key] = value` does: an existing property keeps its
    /// place and a new one is added last. `None` is `undefined`.
    pub fn set(&mut self, key: &str, value: Option<Value>) -> &mut Self {
        let key = units(key);
        match self.0.iter_mut().find(|(name, _)| *name == key) {
            Some(property) => property.1 = value,
            None => self.0.push((key, value)),
        }
        self
    }

    /// Remove a property, as `delete record[key]` does: assigned again, it is added last.
    pub fn delete(&mut self, key: &str) -> &mut Self {
        let key = units(key);
        self.0.retain(|(name, _)| *name != key);
        self
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        let key = units(key);
        self.0
            .iter()
            .find(|(name, _)| *name == key)
            .and_then(|(_, value)| value.as_ref())
    }

    /// The text of a string property.
    pub fn text(&self, key: &str) -> Option<String> {
        match self.get(key)? {
            Value::String(text) => String::from_utf16(text).ok(),
            _ => None,
        }
    }

    /// What `JSON.stringify` writes of the record: its defined properties.
    pub fn to_object(&self) -> Object {
        let mut object = Object::default();
        for (key, value) in &self.0 {
            if let Some(value) = value {
                object.insert(key.clone(), value.clone());
            }
        }
        object
    }

    fn session_id(&self) -> Option<SessionId> {
        SessionId::parse(&self.text("sessionId")?)
    }
}

/// One registered session.
#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub registration: Registration,
    /// The generation at which this record was registered. A respawn advances the
    /// registration and keeps this.
    pub born: Generation,
    pub record: Record,
}

enum Row {
    Session(Session),
    /// A saved row this owner cannot address: it has no sound session id. It is kept and
    /// written back unchanged, because saved data outlives the code that reads it.
    Kept(Record),
}

impl Row {
    fn record(&self) -> &Record {
        match self {
            Self::Session(session) => &session.record,
            Self::Kept(record) => record,
        }
    }
}

#[derive(PartialEq)]
enum Phase {
    Reserved,
    Published,
    /// The row was registered or removed by someone else while the claim was held.
    Revoked,
}

struct Claim {
    serial: u64,
    phase: Phase,
}

/// The sessions in registration order, as the manager's `Map` listed them.
#[derive(Default)]
pub struct Sessions {
    rows: Vec<Row>,
    /// The newest generation of every id this owner has registered, also after its removal.
    generations: HashMap<SessionId, Generation>,
    /// The one create or respawn that may be running for a session id.
    claims: HashMap<SessionId, Claim>,
    serial: u64,
}

impl Sessions {
    /// The registry as it was saved. Every session starts at its first generation.
    pub fn restore(saved: impl IntoIterator<Item = Object>) -> Self {
        let mut sessions = Self::default();
        for object in saved {
            let record = Record::from_object(object);
            if sessions.register(record.clone()).is_none() {
                sessions.rows.push(Row::Kept(record));
            }
        }
        sessions
    }

    fn next(&mut self, id: &SessionId) -> Generation {
        let first = Generation::try_new(1).expect("one is a generation");
        let next = match self.generations.get(id) {
            // The counter's range outlasts any process; at its end it stops advancing.
            Some(current) => current.checked_next().unwrap_or(*current),
            None => first,
        };
        self.generations.insert(id.clone(), next);
        next
    }

    fn position(&self, id: &SessionId) -> Option<usize> {
        self.rows.iter().position(
            |row| matches!(row, Row::Session(session) if session.registration.session_id == *id),
        )
    }

    fn revoke(&mut self, id: &SessionId) {
        if let Some(claim) = self.claims.get_mut(id) {
            claim.phase = Phase::Revoked;
        }
    }

    /// Register a session under the id its record carries, as `sessions.set(id, row)` did:
    /// a session already registered under that id is replaced where it stands, and a new one
    /// is added last. A claim held on that id is revoked. `None` when the record has no sound
    /// session id.
    pub fn register(&mut self, record: Record) -> Option<Registration> {
        let session_id = record.session_id()?;
        self.revoke(&session_id);
        Some(self.insert(session_id, record))
    }

    fn insert(&mut self, session_id: SessionId, record: Record) -> Registration {
        let generation = self.next(&session_id);
        let registration = Registration {
            generation,
            session_id,
        };
        let row = Row::Session(Session {
            registration: registration.clone(),
            born: generation,
            record,
        });
        match self.position(&registration.session_id) {
            Some(position) => self.rows[position] = row,
            None => self.rows.push(row),
        }
        registration
    }

    pub fn get(&self, id: &SessionId) -> Option<&Session> {
        self.position(id)
            .and_then(|position| match &self.rows[position] {
                Row::Session(session) => Some(session),
                Row::Kept(_) => None,
            })
    }

    pub fn iter(&self) -> impl Iterator<Item = &Session> {
        self.rows.iter().filter_map(|row| match row {
            Row::Session(session) => Some(session),
            Row::Kept(_) => None,
        })
    }

    fn admitted(&mut self, registration: &Registration) -> Result<(usize, &mut Session), Refusal> {
        let position = self.position(&registration.session_id);
        match position.map(|position| (position, &mut self.rows[position])) {
            Some((position, Row::Session(session))) if session.registration == *registration => {
                Ok((position, session))
            }
            _ => Err(Refusal::REPLACED),
        }
    }

    /// Change the properties of the session `registration` names. The pane stays the same,
    /// so the registration does too. A change that would give the record another session id
    /// is refused and leaves the record as it was.
    pub fn change(
        &mut self,
        registration: &Registration,
        change: impl FnOnce(&mut Record),
    ) -> Result<(), Refusal> {
        let (_, session) = self.admitted(registration)?;
        let mut changed = session.record.clone();
        change(&mut changed);
        if changed.session_id().as_ref() != Some(&registration.session_id) {
            return Err(Refusal::INVALID);
        }
        session.record = changed;
        Ok(())
    }

    /// Record that the pane behind the session was replaced, with `change` applied to its
    /// record. The session's generation advances: nothing prepared against the old pane is
    /// admitted any more.
    pub fn replace_pane(
        &mut self,
        registration: &Registration,
        change: impl FnOnce(&mut Record),
    ) -> Result<Registration, Refusal> {
        self.change(registration, change)?;
        let generation = self.next(&registration.session_id);
        let (_, session) = self.admitted(registration)?;
        session.registration.generation = generation;
        Ok(session.registration.clone())
    }

    /// Remove the session `registration` names. Its id keeps its generation: registered
    /// again, it continues from there. A claim held on the id is revoked.
    pub fn remove(&mut self, registration: &Registration) -> Result<Record, Refusal> {
        let (position, _) = self.admitted(registration)?;
        self.revoke(&registration.session_id);
        match self.rows.remove(position) {
            Row::Session(session) => Ok(session.record),
            Row::Kept(record) => Ok(record),
        }
    }

    /// Claim `id` for one create or respawn. `None` while another claim holds it, whatever
    /// became of that claim: only its holder gives it back.
    pub fn begin(&mut self, id: SessionId) -> Option<Mutation> {
        if self.claims.contains_key(&id) {
            return None;
        }
        self.serial = self.serial.checked_add(1)?;
        let claim = Claim {
            serial: self.serial,
            phase: Phase::Reserved,
        };
        self.claims.insert(id.clone(), claim);
        Some(Mutation {
            session_id: id,
            serial: self.serial,
        })
    }

    fn claim(&mut self, mutation: &Mutation) -> Option<&mut Claim> {
        self.claims
            .get_mut(&mutation.session_id)
            .filter(|claim| claim.serial == mutation.serial)
    }

    /// Whether a claim is held on `id`, good or revoked.
    pub fn mutating(&self, id: &SessionId) -> bool {
        self.claims.contains_key(id)
    }

    pub fn has_mutations(&self) -> bool {
        !self.claims.is_empty()
    }

    /// The claims that are still good, for the published state.
    pub fn owned(&self) -> Vec<Mutation> {
        let mut owned: Vec<_> = self
            .claims
            .iter()
            .filter(|(_, claim)| claim.phase != Phase::Revoked)
            .map(|(id, claim)| Mutation {
                session_id: id.clone(),
                serial: claim.serial,
            })
            .collect();
        owned.sort_by_key(|mutation| mutation.serial);
        owned
    }

    /// Spend the claim: it publishes once, and only while nobody revoked it.
    fn publish(&mut self, mutation: &Mutation) -> Result<(), Refusal> {
        match self.claim(mutation) {
            Some(claim) if claim.phase == Phase::Reserved => {
                claim.phase = Phase::Published;
                Ok(())
            }
            _ => Err(Refusal::REPLACED),
        }
    }

    /// Register the row a claimed create produced, replacing any row of that id.
    pub fn created(
        &mut self,
        mutation: &Mutation,
        record: Record,
    ) -> Result<Registration, Refusal> {
        if record.session_id().as_ref() != Some(&mutation.session_id) {
            return Err(Refusal::INVALID);
        }
        self.publish(mutation)?;
        Ok(self.insert(mutation.session_id.clone(), record))
    }

    /// Record the pane a claimed respawn started: the row stays, its `pid` and its
    /// registration move on.
    pub fn respawned(&mut self, mutation: &Mutation, pid: i32) -> Result<Registration, Refusal> {
        let registration = self
            .get(&mutation.session_id)
            .map(|session| session.registration.clone())
            .ok_or(Refusal::REPLACED)?;
        self.publish(mutation)?;
        self.replace_pane(&registration, |record| {
            record.set("pid", Some(Value::Number(f64::from(pid))));
        })
    }

    /// Give the claim back. A claim that is not this one is left alone.
    pub fn release(&mut self, mutation: &Mutation) {
        if self.claim(mutation).is_some() {
            self.claims.remove(&mutation.session_id);
        }
    }

    /// Give back whatever claim is held on `id`.
    pub fn abandon(&mut self, id: &SessionId) {
        self.claims.remove(id);
    }

    /// The saved document: byte for byte what `JSON.stringify(rows, null, 2)` gave for the
    /// same rows.
    pub fn document(&self) -> String {
        let rows = self
            .rows
            .iter()
            .map(|row| Value::Object(row.record().to_object()))
            .collect();
        let mut document = String::new();
        js_json::stringify_indented(&Value::Array(rows), &mut document);
        document
    }
}

#[cfg(test)]
mod tests;
