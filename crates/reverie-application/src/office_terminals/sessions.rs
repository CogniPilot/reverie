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
use reverie_host::tmux_launch::RespawnPane;
use std::collections::HashMap;

mod local_hooks;

pub(super) use local_hooks::FIELD as LOCAL_HOOKS;
/// Saved launch receipt for the terminal owner. Exclude it from public inventories.
pub const DOCKER_PANE: &str = "dockerPaneKey";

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

    /// A compatibility update cannot mint or transfer a launch receipt.
    pub(super) fn replace_console_fields(&mut self, mut replacement: Self) {
        self.preserve(&mut replacement, LOCAL_HOOKS);
        self.preserve(&mut replacement, DOCKER_PANE);
        *self = replacement;
    }

    fn preserve(&self, replacement: &mut Self, name: &str) {
        let field = units(name);
        let old = self
            .0
            .iter()
            .enumerate()
            .find(|(_, (key, _))| *key == field);
        match old {
            Some((position, property)) if replacement.get(name) != property.1.as_ref() => {
                replacement.delete(name);
                replacement
                    .0
                    .insert(position.min(replacement.0.len()), property.clone());
            }
            None => {
                replacement.delete(name);
            }
            Some(_) => {}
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
    local_hooks: Option<local_hooks::Observation>,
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
    Preparing,
    Prepared(RespawnPane),
    Creating,
    CreateObserved(Record),
    Started,
    Ending,
    EndObserved,
    Published,
    /// The row was registered or removed by someone else while the claim was held.
    Revoked,
}

/// Only a claim issued to the console can be recovered by the console
/// after a lost lane reply. The front keeps its own release guard.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Claimant {
    Console,
    Front,
}

struct Claim {
    claimant: Claimant,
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
            local_hooks: None,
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
        // Publication can still be awaiting a viewer observation. Any outside
        // transport edit permanently invalidates that reply, even after a
        // second edit restores the original values.
        if self.change_record(registration, change)? {
            self.revoke(&registration.session_id);
        }
        Ok(())
    }

    fn change_record(
        &mut self,
        registration: &Registration,
        change: impl FnOnce(&mut Record),
    ) -> Result<bool, Refusal> {
        let (_, session) = self.admitted(registration)?;
        let mut changed = session.record.clone();
        change(&mut changed);
        if changed.session_id().as_ref() != Some(&registration.session_id) {
            return Err(Refusal::INVALID);
        }
        let launch_fields = [
            "owner",
            "muxName",
            "pid",
            "workingDir",
            "mode",
            "remote",
            "docker",
            "discovered",
        ];
        let transport_changed = launch_fields
            .iter()
            .any(|field| session.record.get(field) != changed.get(field));
        if ["owner", "muxName", "remote", "docker", "discovered"]
            .iter()
            .any(|field| session.record.get(field) != changed.get(field))
        {
            changed.delete(DOCKER_PANE);
        }
        session.record = changed;
        if transport_changed {
            session.local_hooks = None;
        }
        Ok(transport_changed)
    }

    /// Record that the pane behind the session was replaced, with `change` applied to its
    /// record. The session's generation advances: nothing prepared against the old pane is
    /// admitted any more.
    fn replace_pane(
        &mut self,
        registration: &Registration,
        change: impl FnOnce(&mut Record),
    ) -> Result<Registration, Refusal> {
        // This is the owner's own confirmed respawn. The caller has just
        // checked and spent that claim in this exclusive turn.
        self.change_record(registration, change)?;
        let generation = self.next(&registration.session_id);
        let (_, session) = self.admitted(registration)?;
        session.registration.generation = generation;
        session.local_hooks = None;
        session.record.delete(LOCAL_HOOKS);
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
        self.begin_for(id, Claimant::Console)
    }

    pub(super) fn begin_for(&mut self, id: SessionId, claimant: Claimant) -> Option<Mutation> {
        if self.claims.contains_key(&id) {
            return None;
        }
        self.serial = self.serial.checked_add(1)?;
        let claim = Claim {
            claimant,
            serial: self.serial,
            phase: Phase::Reserved,
        };
        self.claims.insert(id.clone(), claim);
        if let Some(position) = self.position(&id)
            && let Row::Session(session) = &mut self.rows[position]
        {
            session.local_hooks = None;
        }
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
    fn publish(&mut self, mutation: &Mutation, required: Phase) -> Result<(), Refusal> {
        self.transition(mutation, required, Phase::Published)
    }

    fn transition(
        &mut self,
        mutation: &Mutation,
        expected: Phase,
        next: Phase,
    ) -> Result<(), Refusal> {
        match self.claim(mutation) {
            Some(claim) if claim.phase == expected => {
                claim.phase = next;
                Ok(())
            }
            _ => Err(Refusal::REPLACED),
        }
    }

    pub(super) fn begin_setup(&mut self, mutation: &Mutation) -> Result<(), Refusal> {
        self.transition(mutation, Phase::Reserved, Phase::Preparing)
    }

    pub(super) fn prepared(
        &mut self,
        mutation: &Mutation,
        pane: RespawnPane,
    ) -> Result<(), Refusal> {
        self.transition(mutation, Phase::Preparing, Phase::Prepared(pane))
    }

    pub(super) fn placeholder(&mut self, mutation: &Mutation) -> Result<&RespawnPane, Refusal> {
        match self.claim(mutation).map(|claim| &claim.phase) {
            Some(Phase::Prepared(pane)) => Ok(pane),
            _ => Err(Refusal::REPLACED),
        }
    }

    pub(super) fn begin_create(
        &mut self,
        mutation: &Mutation,
        record: &Record,
    ) -> Result<RespawnPane, Refusal> {
        let name = self.placeholder(mutation)?.name();
        if record.session_id().as_ref() != Some(&mutation.session_id)
            || record.text("muxName").as_deref() != Some(name)
        {
            return Err(Refusal::INVALID);
        }
        if self
            .get(&mutation.session_id)
            .is_some_and(|original| original.record.get("owner") != record.get("owner"))
        {
            return Err(Refusal::REPLACED);
        }
        let claim = self.claim(mutation).ok_or(Refusal::REPLACED)?;
        let Phase::Prepared(pane) = std::mem::replace(&mut claim.phase, Phase::Creating) else {
            return Err(Refusal::REPLACED);
        };
        Ok(pane)
    }

    /// Save the launch observation on the claim until the caller confirms admission.
    pub(super) fn observe_create(
        &mut self,
        mutation: &Mutation,
        record: Record,
    ) -> Result<(), Refusal> {
        self.transition(mutation, Phase::Creating, Phase::CreateObserved(record))
    }

    pub(super) fn publish_create(&mut self, mutation: &Mutation) -> Result<Registration, Refusal> {
        let claim = self.claim(mutation).ok_or(Refusal::REPLACED)?;
        if !matches!(claim.phase, Phase::CreateObserved(_)) {
            return Err(Refusal::REPLACED);
        }
        let Phase::CreateObserved(record) = std::mem::replace(&mut claim.phase, Phase::Published)
        else {
            return Err(Refusal::REPLACED);
        };
        Ok(self.insert(mutation.session_id.clone(), record))
    }

    /// Read the exact original row of an unused claim.
    pub(super) fn mutation_target(&self, mutation: &Mutation) -> Result<Session, Refusal> {
        let claim = self
            .claims
            .get(&mutation.session_id)
            .ok_or(Refusal::REPLACED)?;
        if claim.serial != mutation.serial || claim.phase != Phase::Reserved {
            return Err(Refusal::REPLACED);
        }
        self.get(&mutation.session_id)
            .cloned()
            .ok_or(Refusal::REPLACED)
    }

    /// Consume dispatch authority immediately before starting the tmux command.
    pub(super) fn begin_respawn(
        &mut self,
        mutation: &Mutation,
        original: &Session,
    ) -> Result<(), Refusal> {
        if self.get(&mutation.session_id).map(|row| &row.registration)
            != Some(&original.registration)
        {
            return Err(Refusal::REPLACED);
        }
        self.transition(mutation, Phase::Reserved, Phase::Started)
    }

    /// Record the replacement caught by the original owner's confirmed command.
    pub(super) fn respawned(
        &mut self,
        mutation: &Mutation,
        original: &Session,
        pid: i32,
    ) -> Result<Registration, Refusal> {
        if self.get(&mutation.session_id).map(|row| &row.registration)
            != Some(&original.registration)
        {
            return Err(Refusal::REPLACED);
        }
        self.publish(mutation, Phase::Started)?;
        self.replace_pane(&original.registration, |record| {
            record.set("pid", Some(Value::Number(f64::from(pid))));
        })
    }

    pub(super) fn begin_end(
        &mut self,
        mutation: &Mutation,
        original: &Registration,
    ) -> Result<(), Refusal> {
        if !self.original_registration(mutation, original) {
            return Err(Refusal::REPLACED);
        }
        self.transition(mutation, Phase::Reserved, Phase::Ending)
    }

    fn original_registration(&self, mutation: &Mutation, original: &Registration) -> bool {
        self.get(&mutation.session_id).map(|row| &row.registration) == Some(original)
    }

    pub(super) fn ending(&self, mutation: &Mutation, original: &Registration) -> bool {
        self.original_registration(mutation, original)
            && self.claims.get(&mutation.session_id).is_some_and(|claim| {
                claim.serial == mutation.serial && claim.phase == Phase::Ending
            })
    }

    pub(super) fn observe_end(
        &mut self,
        mutation: &Mutation,
        original: &Registration,
    ) -> Result<(), Refusal> {
        if !self.ending(mutation, original) {
            return Err(Refusal::REPLACED);
        }
        self.transition(mutation, Phase::Ending, Phase::EndObserved)
    }

    pub(super) fn remove_ended(
        &mut self,
        mutation: &Mutation,
        claimant: Claimant,
    ) -> Result<(Registration, Record), Refusal> {
        if self
            .claim(mutation)
            .is_none_or(|claim| claim.claimant != claimant)
        {
            return Err(Refusal::REPLACED);
        }
        let original = self
            .get(&mutation.session_id)
            .ok_or(Refusal::REPLACED)?
            .registration
            .clone();
        self.publish(mutation, Phase::EndObserved)?;
        self.remove(&original).map(|record| (original, record))
    }

    /// Release only the original claimant's exact ticket.
    pub(super) fn release(
        &mut self,
        mutation: &Mutation,
        claimant: Claimant,
    ) -> Option<RespawnPane> {
        self.claim(mutation)
            .filter(|claim| claim.claimant == claimant)?;
        self.take_claim(&mutation.session_id)
    }

    /// Only the paired console can lose a claim reply on its lane.
    pub(super) fn abandon(&mut self, id: &SessionId) -> Result<Option<RespawnPane>, Refusal> {
        if self
            .claims
            .get(id)
            .is_some_and(|claim| claim.claimant != Claimant::Console)
        {
            return Err(Refusal::OWNED);
        }
        Ok(self.take_claim(id))
    }

    fn take_claim(&mut self, id: &SessionId) -> Option<RespawnPane> {
        match self.claims.remove(id)?.phase {
            Phase::Prepared(pane) => Some(pane),
            _ => None,
        }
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
