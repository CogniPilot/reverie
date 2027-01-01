//! Durable at-most-once input receipts. Pending effects survive an Office restart.
use crate::boxed_recovery;
use crate::error::{Result, StoreError, StoreFault, finalized, need};
use crate::private_document::{Document, Edit};
use crate::private_fs::{Directory, private_stamp, random_uuid};
use base64::{Engine, engine::general_purpose::STANDARD_NO_PAD};
use reverie_contracts::terminal_api::{
    MAX_INPUT_SEQUENCE,
    receipt_query::{MAX_PAIRED_CLIENT_UNITS, ReceiptQuery},
    valid_input_operation_id, valid_input_tag,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs::File, io::ErrorKind, path::Path, time::Duration};
mod flights;
mod goal;
mod recovery_hold;
mod staged;
pub use flights::Flight as InputFlight;
pub use goal::{GoalHistory, goal_history};
pub use staged::{
    CLEAR_CLIENT, GoalAction, GoalDraft, START_CLIENT, StagedGoal, claim_goal_enter,
    save_staged_goal, staged_goal,
};

const DIRECTORY: &str = "terminal-input-receipts";
const MAX_CLIENTS: usize = 1024;
const MAX_RECENT: usize = 128;
const INVALID: StoreError = StoreError::Refused(StoreFault::Changed);
const INPUT_OWNER: &str = ".terminal-input-owner.lock";
const RETIRED_SUBJECT: &str = "retired";
const TYPED_UNSENT: &str = "typed-unsent:";
const ATTACHMENT_SUBJECT: &str = "attached-pty-v1:";
const MUX_SUBJECT: &str = "paired-mux-v1:";
// The original standalone client alphabet cannot contain the namespace prefix.
const PAIRED_CLIENT: &str = "\0u16:";
const INTERNAL_CLIENT: &str = "\0office:";

/// The paired and standalone Offices take the same lease for one data root.
pub struct InputOwner {
    directory: Directory,
    lock: File,
    incarnation: String,
    flights: flights::Flights,
}

impl InputOwner {
    pub fn acquire(root: &Path) -> Result<Self> {
        let directory = Directory::open_owner_writable(root)?;
        let lock = directory.lock_named(INPUT_OWNER)?;
        Ok(Self {
            directory,
            lock,
            incarnation: random_uuid()?.replace('-', ""),
            flights: flights::Flights::default(),
        })
    }

    pub fn check(&self, root: &Path) -> Result<()> {
        need(self.directory.path() == root, StoreFault::DirectoryRebound)?;
        self.directory.check()?;
        self.directory.check_lock_named(&self.lock, INPUT_OWNER)
    }

    pub(crate) fn directory_for(&self, root: &Path) -> Result<&Directory> {
        self.check(root)?;
        Ok(&self.directory)
    }

    pub fn begin_input(&self, session: &str) -> Option<InputFlight> {
        let flight = crate::owner_stop::valid_session(session)
            .then(|| self.flights.begin(session))
            .flatten()?;
        (!boxed_recovery::input_held(self.directory.path(), session)).then_some(flight)
    }

    pub fn input_active(&self, session: &str) -> bool {
        self.flights.active(session)
    }

    fn flight_root(&self, flight: &InputFlight) -> Result<&Path> {
        need(self.flights.owns(flight), StoreFault::Changed)?;
        let root = self.directory.path();
        self.check(root)?;
        Ok(root)
    }

    /// An attachment's incarnation does not certify the provider's generation
    /// across restarts. Spend the tag under a one-attempt subject. Only the
    /// in-process issuer can report a confirmation for this write.
    pub fn reserve_attachment_input(&self, flight: &InputFlight, tag: Tag) -> Result<Admission> {
        self.reserve_input(flight, tag, ATTACHMENT_SUBJECT)
    }

    pub fn reserve_mux_input(&self, flight: &InputFlight, tag: Tag) -> Result<Admission> {
        self.reserve_input(flight, tag, MUX_SUBJECT)
    }

    /// Untagged callers have one fresh operation and no replay sequence.
    pub fn reserve_internal_mux_input(
        &self,
        flight: &InputFlight,
        fingerprint: String,
    ) -> Result<Admission> {
        self.reserve_internal_input(flight, fingerprint, MUX_SUBJECT)
    }

    pub fn reserve_internal_attachment_input(
        &self,
        flight: &InputFlight,
        fingerprint: String,
    ) -> Result<Admission> {
        self.reserve_internal_input(flight, fingerprint, ATTACHMENT_SUBJECT)
    }

    fn reserve_internal_input(
        &self,
        flight: &InputFlight,
        fingerprint: String,
        subject_prefix: &str,
    ) -> Result<Admission> {
        let nonce = random_uuid()?.replace('-', "");
        let tag = Tag {
            client_id: format!("{INTERNAL_CLIENT}{nonce}"),
            seq: 0,
            fingerprint,
        };
        self.reserve_input(flight, tag, subject_prefix)
    }

    /// Give a checked composer retry its own pending operation under the
    /// original receipt. Only the most recent completed input can retry.
    pub fn reserve_mux_retry(
        &self,
        flight: &InputFlight,
        prior: &Reservation,
    ) -> Result<Option<Reservation>> {
        need(
            producer_incarnation(&prior.receipt.subject, MUX_SUBJECT)
                == Some(self.incarnation.as_str()),
            StoreFault::Changed,
        )?;
        let root = self.flight_root(flight)?;
        let leaf = format!("{}.json", flight.session());
        document(&leaf, &format!(".terminal-input-{leaf}.lock")).update_from(
            prepare(root)?,
            Duration::ZERO,
            |before| {
                if boxed_recovery::input_held(root, flight.session()) {
                    return Ok(Edit::Keep(None));
                }
                let mut ledger = decode(before.existing())?;
                if ledger.pending.is_some()
                    || !ledger.latest(&prior.receipt.tag, &prior.receipt.subject)
                {
                    return Ok(Edit::Keep(None));
                }
                let retry = Reservation {
                    id: random_uuid()?.replace('-', ""),
                    receipt: prior.receipt.clone(),
                };
                ledger.pending = Some(Reservation {
                    id: retry.id.clone(),
                    receipt: retry.receipt.clone(),
                });
                Ok(Edit::Replace(encode(&ledger)?, Some(retry)))
            },
        )
    }

    fn reserve_input(&self, flight: &InputFlight, tag: Tag, prefix: &str) -> Result<Admission> {
        let root = self.flight_root(flight)?;
        let nonce = random_uuid()?.replace('-', "");
        let subject = format!("{prefix}{}:{nonce}", self.incarnation);
        reserve(root, flight.session(), tag, subject)
    }

    pub fn settle_input(
        &self,
        flight: &InputFlight,
        original: &Reservation,
        effect: SettledEffect,
    ) -> Result<()> {
        settle_effect(
            self.flight_root(flight)?,
            flight.session(),
            original,
            effect,
        )
    }

    /// An earlier lease can no longer issue the original PTY write. Retire its
    /// hold and keep the old sequence spent. A tmux paste uses a different
    /// recovery path because its buffer can outlive the writer.
    pub fn recover_previous_attachment_input(&self, flight: &InputFlight) -> Result<bool> {
        let root = self.flight_root(flight)?;
        let hold = input_hold(root, flight.session())?;
        if let Some(pending) = hold.pending
            && pending
                .attachment_incarnation()
                .is_some_and(|owner| owner != self.incarnation)
        {
            retire_exact(root, flight.session(), &pending)?;
            return Ok(true);
        }
        Ok(false)
    }

    pub fn retire_attachment_input(
        &self,
        flight: &InputFlight,
        pending: &Reservation,
    ) -> Result<()> {
        need(pending.is_attachment_input(), StoreFault::Changed)?;
        retire_exact(self.flight_root(flight)?, flight.session(), pending)
    }

    /// This reservation owns a tmux buffer. Its caller must revoke that buffer
    /// before it can retire the reservation.
    pub fn previous_mux_input(&self, flight: &InputFlight) -> Result<Option<Reservation>> {
        let hold = input_hold(self.flight_root(flight)?, flight.session())?;
        Ok(hold.pending.filter(|pending| {
            producer_incarnation(&pending.receipt.subject, MUX_SUBJECT)
                .is_some_and(|owner| owner != self.incarnation)
        }))
    }

    pub fn retire_mux_input(&self, flight: &InputFlight, pending: &Reservation) -> Result<()> {
        need(pending.is_paired_mux_input(), StoreFault::Changed)?;
        retire_exact(self.flight_root(flight)?, flight.session(), pending)
    }

    /// A persisted receipt can fence a replay even if it cannot certify the
    /// current attachment. An unresolved effect also fences new writes.
    pub fn attachment_input_held(&self, session: &str, tag: Option<&Tag>) -> Result<bool> {
        let root = self.directory.path();
        self.check(root)?;
        let ledger = read_ledger(root, session)?;
        Ok(ledger.pending.is_some()
            || tag.is_some_and(|tag| ledger.lookup(tag, "") != State::Unknown))
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Tag {
    pub client_id: String,
    pub seq: u64,
    pub fingerprint: String,
}

impl TryFrom<ReceiptQuery> for Tag {
    type Error = StoreError;

    fn try_from(query: ReceiptQuery) -> Result<Self> {
        need(
            query.client_id.len() <= MAX_PAIRED_CLIENT_UNITS,
            StoreFault::Changed,
        )?;
        need(query.seq <= MAX_INPUT_SEQUENCE, StoreFault::Changed)?;
        need(
            reverie_contracts::terminal_api::valid_input_fingerprint(&query.fingerprint),
            StoreFault::Changed,
        )?;
        let client_id = match String::from_utf16(&query.client_id) {
            Ok(client) if valid_input_tag(&client, query.seq) => client,
            _ => {
                let bytes: Vec<_> = query
                    .client_id
                    .into_iter()
                    .flat_map(u16::to_le_bytes)
                    .collect();
                format!("{PAIRED_CLIENT}{}", STANDARD_NO_PAD.encode(bytes))
            }
        };
        Ok(Self {
            client_id,
            seq: query.seq,
            fingerprint: query.fingerprint,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    tag: Tag,
    subject: String,
}

impl Receipt {
    fn settled_state(&self, tag: &Tag, subject: &str) -> State {
        if self.tag != *tag {
            return State::Held;
        }
        if self.subject == subject {
            State::Confirmed
        } else if self.subject.strip_prefix(TYPED_UNSENT) == Some(subject) {
            State::TypedUnsent
        } else {
            State::Held
        }
    }
}

#[derive(Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Reservation {
    id: String,
    receipt: Receipt,
}

impl Reservation {
    pub fn operation_id(&self) -> Option<&str> {
        valid_input_operation_id(&self.id).then_some(self.id.as_str())
    }

    pub fn is_attachment_input(&self) -> bool {
        self.attachment_incarnation().is_some()
    }

    pub fn is_paired_mux_input(&self) -> bool {
        producer_incarnation(&self.receipt.subject, MUX_SUBJECT).is_some()
    }

    fn attachment_incarnation(&self) -> Option<&str> {
        producer_incarnation(&self.receipt.subject, ATTACHMENT_SUBJECT)
    }
}

pub struct InputHold {
    pub pending: Option<Reservation>,
    pub last_retired: Option<String>,
}

#[derive(Debug)]
pub enum Admission {
    Reserved(Reservation),
    Confirmed,
    TypedUnsent,
    Held,
    Busy,
    Capacity,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    Confirmed,
    TypedUnsent,
    Reserved,
    Held,
    Unknown,
}

/// The states in which the owner can close an original reservation.
/// An uncertain effect retains its pending reservation for recovery.
#[derive(Clone, Copy)]
pub enum SettledEffect {
    Refused,
    Confirmed,
    TypedUnsent,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Ledger {
    version: u8,
    pending: Option<Reservation>,
    watermarks: BTreeMap<String, u64>,
    recent: Vec<Receipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_retired: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    staged_goal: Option<GoalDraft>,
}

impl Default for Ledger {
    fn default() -> Self {
        Self {
            version: 1,
            pending: None,
            watermarks: BTreeMap::new(),
            recent: Vec::new(),
            last_retired: None,
            staged_goal: None,
        }
    }
}

pub fn lookup(root: &Path, session: &str, tag: &Tag, subject: &str) -> Result<State> {
    validate(session, tag, subject)?;
    Ok(read_ledger(root, session)?.lookup(tag, subject))
}

/// Ownership can be established only while this is the newest input and no
/// competing input is pending.
pub fn latest_confirmed(root: &Path, session: &str, tag: &Tag, subject: &str) -> Result<bool> {
    validate(session, tag, subject)?;
    let ledger = read_ledger(root, session)?;
    Ok(ledger.pending.is_none() && ledger.latest(tag, subject))
}

pub fn input_hold(root: &Path, session: &str) -> Result<InputHold> {
    let ledger = read_ledger(root, session)?;
    Ok(InputHold {
        pending: ledger.pending,
        last_retired: ledger.last_retired,
    })
}

fn read_ledger(root: &Path, session: &str) -> Result<Ledger> {
    need(
        crate::owner_stop::valid_session(session),
        StoreFault::InvalidPath,
    )?;
    let dir = match Directory::open(&root.join(DIRECTORY)) {
        Ok(dir) => dir,
        Err(StoreError::Io { source, .. }) if source.kind() == ErrorKind::NotFound => {
            return Ok(Ledger::default());
        }
        Err(error) => return Err(error),
    };
    let leaf = format!("{session}.json");
    let snapshot = document(&leaf, &format!(".terminal-input-{leaf}.lock")).read_from(dir)?;
    decode(snapshot.existing())
}

pub fn reserve(root: &Path, session: &str, tag: Tag, subject: String) -> Result<Admission> {
    reserve_following(root, session, tag, subject, None)
}

/// Claim a write only if its predecessor is still the last confirmed input on the same pane.
pub fn reserve_after(
    root: &Path,
    session: &str,
    tag: Tag,
    subject: String,
    predecessor: &Tag,
) -> Result<Admission> {
    validate(session, predecessor, &subject)?;
    reserve_following(root, session, tag, subject, Some(predecessor))
}

fn reserve_following(
    root: &Path,
    session: &str,
    tag: Tag,
    subject: String,
    predecessor: Option<&Tag>,
) -> Result<Admission> {
    validate(session, &tag, &subject)?;
    let leaf = format!("{session}.json");
    document(&leaf, &format!(".terminal-input-{leaf}.lock")).update_from(
        prepare(root)?,
        Duration::ZERO,
        |before| {
            if boxed_recovery::input_held(root, session) {
                return Ok(Edit::Keep(Admission::Held));
            }
            let mut ledger = decode(before.existing())?;
            match ledger.lookup(&tag, &subject) {
                State::Confirmed => return Ok(Edit::Keep(Admission::Confirmed)),
                State::TypedUnsent => return Ok(Edit::Keep(Admission::TypedUnsent)),
                State::Reserved | State::Held => return Ok(Edit::Keep(Admission::Held)),
                State::Unknown => {}
            }
            if ledger.pending.is_some() {
                return Ok(Edit::Keep(Admission::Busy));
            }
            if predecessor.is_some_and(|prior| !ledger.latest(prior, &subject)) {
                return Ok(Edit::Keep(Admission::Held));
            }
            if !tag.internal()
                && !ledger.watermarks.contains_key(&tag.client_id)
                && ledger.watermarks.len() >= MAX_CLIENTS
            {
                return Ok(Edit::Keep(Admission::Capacity));
            }
            let id = random_uuid()?.replace('-', "");
            let receipt = Receipt { tag, subject };
            ledger.pending = Some(Reservation {
                id: id.clone(),
                receipt: receipt.clone(),
            });
            let result = Admission::Reserved(Reservation { id, receipt });
            Ok(Edit::Replace(encode(&ledger)?, result))
        },
    )
}

/// Settle only the reservation that dispatched the effect. An unknown result stays pending.
pub fn settle(root: &Path, session: &str, reservation: &Reservation, applied: bool) -> Result<()> {
    let effect = if applied {
        SettledEffect::Confirmed
    } else {
        SettledEffect::Refused
    };
    settle_effect(root, session, reservation, effect)
}

pub fn settle_effect(
    root: &Path,
    session: &str,
    reservation: &Reservation,
    effect: SettledEffect,
) -> Result<()> {
    validate(
        session,
        &reservation.receipt.tag,
        &reservation.receipt.subject,
    )?;
    let leaf = format!("{session}.json");
    let dir = Directory::open(&root.join(DIRECTORY))?;
    document(&leaf, &format!(".terminal-input-{leaf}.lock")).update_from(
        dir,
        Duration::ZERO,
        |before| {
            let mut ledger = decode(before.existing())?;
            let prior = ledger.pending.take().ok_or(INVALID)?;
            need(&prior == reservation, StoreFault::Changed)?;
            ledger.staged_goal = None;
            let mut receipt = prior.receipt;
            match effect {
                SettledEffect::Confirmed if !ledger.latest(&receipt.tag, &receipt.subject) => {
                    ledger.record(receipt)
                }
                SettledEffect::Refused | SettledEffect::Confirmed => {}
                SettledEffect::TypedUnsent => {
                    // Keep the v1 layout. A reader that predates this outcome sees
                    // the spent sequence and treats it as held.
                    receipt.subject.insert_str(0, TYPED_UNSENT);
                    ledger.record(receipt);
                }
            }
            Ok(Edit::Replace(encode(&ledger)?, ()))
        },
    )
}

/// Release the hold while keeping the original sequence spent and its delivery unconfirmed.
pub fn retire(root: &Path, session: &str, expected: &Reservation) -> Result<()> {
    need(
        !expected.is_attachment_input() && !expected.is_paired_mux_input(),
        StoreFault::Changed,
    )?;
    retire_exact(root, session, expected)
}

fn retire_exact(root: &Path, session: &str, expected: &Reservation) -> Result<()> {
    let id = expected.operation_id().ok_or(INVALID)?;
    validate(session, &expected.receipt.tag, &expected.receipt.subject)?;
    let leaf = format!("{session}.json");
    let dir = Directory::open(&root.join(DIRECTORY))?;
    document(&leaf, &format!(".terminal-input-{leaf}.lock")).update_from(
        dir,
        Duration::ZERO,
        |before| {
            let mut ledger = decode(before.existing())?;
            let pending = ledger.pending.take().ok_or(INVALID)?;
            need(&pending == expected, StoreFault::Changed)?;
            ledger.staged_goal = None;
            // A retired input might have reached the provider. Keep its place in
            // the sequence, with a subject that cannot validate as a confirmation.
            if !ledger.latest(&pending.receipt.tag, &pending.receipt.subject) {
                ledger.record(Receipt {
                    tag: pending.receipt.tag,
                    subject: RETIRED_SUBJECT.to_owned(),
                });
            }
            ledger.last_retired = Some(id.to_owned());
            Ok(Edit::Replace(encode(&ledger)?, ()))
        },
    )
}

impl Ledger {
    fn latest(&self, tag: &Tag, subject: &str) -> bool {
        self.recent
            .last()
            .is_some_and(|receipt| receipt.tag == *tag && receipt.subject == subject)
    }

    fn lookup(&self, tag: &Tag, subject: &str) -> State {
        let matches = |receipt: &Receipt| {
            receipt.tag.client_id == tag.client_id && receipt.tag.seq == tag.seq
        };
        if let Some(old) = self.recent.iter().find(|receipt| matches(receipt)) {
            return old.settled_state(tag, subject);
        }
        if let Some(pending) = self
            .pending
            .as_ref()
            .filter(|pending| matches(&pending.receipt))
        {
            return if pending.receipt.tag == *tag && pending.receipt.subject == subject {
                State::Reserved
            } else {
                State::Held
            };
        }
        if self
            .watermarks
            .get(&tag.client_id)
            .is_some_and(|seq| tag.seq <= *seq)
        {
            State::Held
        } else {
            State::Unknown
        }
    }

    fn record(&mut self, receipt: Receipt) {
        if !receipt.tag.internal() {
            self.watermarks
                .insert(receipt.tag.client_id.clone(), receipt.tag.seq);
        }
        if self.recent.len() == MAX_RECENT {
            self.recent.remove(0);
        }
        self.recent.push(receipt);
    }
}

fn decode(bytes: Option<&[u8]>) -> Result<Ledger> {
    let Some(bytes) = bytes else {
        return Ok(Ledger::default());
    };
    let ledger: Ledger = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    need(
        ledger.version == 1
            && ledger.watermarks.len() <= MAX_CLIENTS
            && ledger.recent.len() <= MAX_RECENT,
        StoreFault::StoreBound,
    )?;
    if let Some(draft) = &ledger.staged_goal {
        need(
            ledger
                .pending
                .as_ref()
                .is_some_and(|pending| draft.belongs_to(pending)),
            StoreFault::Changed,
        )?;
    }
    Ok(ledger)
}

fn encode(ledger: &Ledger) -> Result<Vec<u8>> {
    serde_json::to_vec(ledger).map_err(|_| INVALID)
}

fn validate(session: &str, tag: &Tag, subject: &str) -> Result<()> {
    need(
        crate::owner_stop::valid_session(session),
        StoreFault::InvalidPath,
    )?;
    need(
        (valid_client(&tag.client_id, tag.seq)
            || (tag.internal()
                && (producer_incarnation(subject, MUX_SUBJECT).is_some()
                    || producer_incarnation(subject, ATTACHMENT_SUBJECT).is_some())))
            && reverie_contracts::terminal_api::valid_input_fingerprint(&tag.fingerprint)
            && (reverie_contracts::terminal_api::valid_input_fingerprint(subject)
                || producer_incarnation(subject, ATTACHMENT_SUBJECT).is_some()
                || producer_incarnation(subject, MUX_SUBJECT).is_some()),
        StoreFault::Changed,
    )
}

impl Tag {
    fn internal(&self) -> bool {
        self.seq == 0
            && self
                .client_id
                .strip_prefix(INTERNAL_CLIENT)
                .is_some_and(valid_input_operation_id)
    }
}

fn producer_incarnation<'a>(subject: &'a str, prefix: &str) -> Option<&'a str> {
    let (owner, nonce) = subject.strip_prefix(prefix)?.split_once(':')?;
    (valid_input_operation_id(owner) && valid_input_operation_id(nonce)).then_some(owner)
}

fn valid_client(client: &str, seq: u64) -> bool {
    if valid_input_tag(client, seq) {
        return true;
    }
    let Some(encoded) = client.strip_prefix(PAIRED_CLIENT) else {
        return false;
    };
    seq <= MAX_INPUT_SEQUENCE
        && encoded.len() <= (2 * MAX_PAIRED_CLIENT_UNITS).div_ceil(3) * 4
        && STANDARD_NO_PAD.decode(encoded).is_ok_and(|bytes| {
            bytes.len() <= 2 * MAX_PAIRED_CLIENT_UNITS
                && bytes.len().is_multiple_of(2)
                // Canonical ASCII clients always use their original ledger key.
                && (bytes.is_empty()
                    || bytes.chunks_exact(2).any(|unit| unit[1] != 0 || !unit[0].is_ascii_graphic()))
        })
}

fn document<'a>(leaf: &'a str, lock: &'a str) -> Document<'a> {
    Document {
        name: leaf,
        lock,
        temporary: ".terminal-input-",
        bound: 512 * 1024,
        stamp: private_stamp,
    }
}

fn prepare(root: &Path) -> Result<Directory> {
    match Directory::open(&root.join(DIRECTORY)) {
        Ok(dir) => return Ok(dir),
        Err(StoreError::Io { source, .. }) if source.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let dir = Directory::open_owner_writable(root)?;
    let path = dir.prepare_named_child(DIRECTORY, true).and_then(|path| {
        dir.sync()?;
        Ok(path)
    });
    Directory::open(&finalized(path, dir.close())?)
}
