//! Durable dispatch fences for a boxed provider recovery within one Office session.
//! The caller must separately authorize and prove the live provider binding.

use crate::{
    error::{Result, StoreError, StoreFault, need},
    private_document::{Document, Edit, Snapshot},
    private_fs::{self, Directory},
};
use reverie_contracts::{boxed_provider::OriginalDecision, cli_launch::FreshClaudeLaunch};
use reverie_core::ids::{NativeOperationId, ProfileSessionId};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path, time::Duration};

mod publication;
mod start;
pub(crate) use publication::RECEIPT_KEY as ADOPTION_RECEIPT_KEY;
pub use publication::{authorized_adoption_offer, project_adoption, publication_observed};
pub use start::{StartClaim, StartDispatch, StartRecord};

const INVALID: StoreError = StoreError::Refused(StoreFault::PrivateFile);
const CHANGED: StoreError = StoreError::Refused(StoreFault::Changed);
const LOCK_WAIT: Duration = Duration::from_secs(2);
const JOURNAL_PREFIX: &str = "boxed-provider-recovery-";
// The bounded launch wire is stored as an escaped JSON string in this private record.
const MAX_JOURNAL_BYTES: usize = 64 * 1024;

/// Legacy non-UUID sessions cannot have a boxed recovery record. An unreadable
/// record for a boxed-capable session holds input until its custody is settled.
pub fn input_held(root: &Path, session: &str) -> bool {
    ProfileSessionId::parse(session).is_ok_and(|session| {
        Journal::new(root, &session)
            .inspect()
            .map_or(true, |attempt| {
                attempt.is_some_and(|row| !row.phase.terminal())
            })
    })
}

/// Discover journal names. Workers are selected separately from the current company state.
pub fn journal_sessions(root: &Path) -> Result<Vec<ProfileSessionId>> {
    Directory::open_owner_writable(root)?;
    let mut sessions = Vec::new();
    for entry in fs::read_dir(root).map_err(StoreError::io)? {
        let entry = entry.map_err(StoreError::io)?;
        let name = entry.file_name();
        let Some(id) = name
            .to_str()
            .and_then(|name| name.strip_prefix(JOURNAL_PREFIX))
            .and_then(|name| name.strip_suffix(".json"))
        else {
            continue;
        };
        if let Ok(id) = ProfileSessionId::parse(id) {
            sessions.push(id);
        }
    }
    sessions.sort_unstable();
    Ok(sessions)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OriginalProvider {
    continuation: NativeOperationId,
    conversation: Option<ProfileSessionId>,
    binding: [u8; 32],
    decision: Option<OriginalDecision>,
}

impl OriginalProvider {
    /// The binding covers the original Engine incarnation, pane, process and hook generation.
    pub fn new(
        continuation: NativeOperationId,
        conversation: Option<ProfileSessionId>,
        binding: [u8; 32],
    ) -> Self {
        Self {
            continuation,
            conversation,
            binding,
            decision: None,
        }
    }

    pub fn for_stop(
        continuation: NativeOperationId,
        conversation: Option<ProfileSessionId>,
        binding: [u8; 32],
        decision: OriginalDecision,
    ) -> Self {
        Self {
            continuation,
            conversation,
            binding,
            decision: Some(decision),
        }
    }

    fn distinct_from(&self, session: &ProfileSessionId, fresh: &NativeOperationId) -> bool {
        fresh != &self.continuation
            && fresh.as_str() != session.as_str()
            && self
                .conversation
                .as_ref()
                .is_none_or(|original| original.as_str() != fresh.as_str())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    Reserved,
    StopIssued,
    Stopped,
    StartIssued,
    FreshObserved,
    Adopted,
    Finished,
    Abandoned,
}

impl Phase {
    pub fn terminal(self) -> bool {
        matches!(self, Self::Finished | Self::Abandoned)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Attempt {
    session: ProfileSessionId,
    original: OriginalProvider,
    fresh: NativeOperationId,
    launch_recipe: Option<Box<str>>,
    start: Option<Box<StartRecord>>,
    phase: Phase,
}

impl Attempt {
    pub fn fresh_conversation(&self) -> &NativeOperationId {
        &self.fresh
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn original_decision(&self) -> Option<&OriginalDecision> {
        self.original.decision.as_ref()
    }

    pub fn start_record(&self) -> Option<&StartRecord> {
        self.start.as_deref()
    }

    pub fn launch(&self) -> Option<FreshClaudeLaunch> {
        FreshClaudeLaunch::decode(self.launch_recipe.as_deref()?, &self.fresh).ok()
    }

    pub fn matches_original(&self, original: &OriginalProvider) -> bool {
        &self.original == original
    }

    pub fn binds_stop(
        &self,
        session: &ProfileSessionId,
        continuation: &NativeOperationId,
        binding: &[u8; 32],
    ) -> bool {
        self.selects(session, continuation) && &self.original.binding == binding
    }

    pub(crate) fn selects(
        &self,
        session: &ProfileSessionId,
        continuation: &NativeOperationId,
    ) -> bool {
        &self.session == session && &self.original.continuation == continuation
    }

    fn same_attempt(&self, other: &Self) -> bool {
        self.session == other.session
            && self.original == other.original
            && self.fresh == other.fresh
    }
}

/// This in-process dispatch ticket can only be obtained by winning the durable
/// stop transition. It cannot be cloned or reconstructed from a saved record.
pub struct StopDispatch(Attempt);

impl StopDispatch {
    pub fn attempt(&self) -> &Attempt {
        &self.0
    }
}

pub enum StopClaim {
    Dispatch(StopDispatch),
    Observed(Phase),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    /// This call durably advanced the matching attempt.
    Advanced,
    /// An earlier call advanced it. The caller may reconcile but must not dispatch again.
    Observed(Phase),
}

pub struct Journal<'a> {
    root: &'a Path,
    session: &'a ProfileSessionId,
    leaf: String,
}

impl<'a> Journal<'a> {
    pub fn new(root: &'a Path, session: &'a ProfileSessionId) -> Self {
        Self {
            root,
            session,
            leaf: format!("{JOURNAL_PREFIX}{session}.json"),
        }
    }

    pub fn inspect(&self) -> Result<Option<Attempt>> {
        let snapshot = self
            .document()
            .read_from(Directory::open_owner_writable(self.root)?)?;
        decode(&snapshot, self.session)
    }

    /// Durably save an executable replacement recipe before granting the one stop dispatch.
    pub fn claim_stop(&self, attempt: &Attempt, launch: &FreshClaudeLaunch) -> Result<StopClaim> {
        need(
            attempt.original_decision().is_some() && launch.conversation() == &attempt.fresh,
            StoreFault::Changed,
        )?;
        let recipe = launch.encode().map_err(|_| CHANGED)?;
        self.edit(|before| {
            let mut row = before.ok_or(CHANGED)?;
            need(row.same_attempt(attempt), StoreFault::Changed)?;
            if row.phase >= Phase::StopIssued {
                return Ok(Edit::Confirm(StopClaim::Observed(row.phase)));
            }
            need(attempt.phase == Phase::Reserved, StoreFault::Changed)?;
            row.launch_recipe = Some(recipe.into_boxed_str());
            row.phase = Phase::StopIssued;
            Ok(Edit::Replace(
                encode(self.session, &row)?,
                StopClaim::Dispatch(StopDispatch(row)),
            ))
        })
    }

    /// Cancel the exact reservation only while no process has won stop dispatch.
    pub fn abandon_unissued(&self, attempt: &Attempt) -> Result<Phase> {
        self.edit(|before| {
            let mut row = before.ok_or(CHANGED)?;
            need(row.same_attempt(attempt), StoreFault::Changed)?;
            if row.phase != Phase::Reserved || attempt.phase != Phase::Reserved {
                return Ok(Edit::Confirm(row.phase));
            }
            row.phase = Phase::Abandoned;
            Ok(Edit::Replace(encode(self.session, &row)?, row.phase))
        })
    }

    /// Reopening the same original binding retains its fresh conversation and phase.
    pub(crate) fn reserve(&self, original: &OriginalProvider) -> Result<Attempt> {
        self.reserve_following(original, None)
    }

    /// Starting another recovery requires the exact completed attempt for this session
    /// and a new live provider binding supplied by the caller.
    pub(crate) fn reserve_after(
        &self,
        original: &OriginalProvider,
        completed: &Attempt,
    ) -> Result<Attempt> {
        self.reserve_following(original, Some(completed))
    }

    fn reserve_following(
        &self,
        original: &OriginalProvider,
        completed: Option<&Attempt>,
    ) -> Result<Attempt> {
        self.edit(|before| match before {
            Some(row) if completed == Some(&row) && row.phase == Phase::Abandoned => {
                self.reserve_fresh(original)
            }
            Some(row) if row.original == *original => Ok(Edit::Confirm(row)),
            Some(row) if completed == Some(&row) && row.phase == Phase::Finished => {
                self.reserve_fresh(original)
            }
            None if completed.is_none() => self.reserve_fresh(original),
            _ => Err(CHANGED),
        })
    }

    /// Record the separately verified stopped pane without granting a launch.
    pub fn confirm_stopped(&self, expected: &Attempt) -> Result<Outcome> {
        self.edit(|before| {
            let mut row = before.ok_or(CHANGED)?;
            need(row.same_attempt(expected), StoreFault::Changed)?;
            if row.phase >= Phase::Stopped {
                return Ok(Edit::Confirm(Outcome::Observed(row.phase)));
            }
            need(
                row.phase == Phase::StopIssued && expected.phase == Phase::StopIssued,
                StoreFault::Changed,
            )?;
            row.phase = Phase::Stopped;
            Ok(Edit::Replace(
                encode(self.session, &row)?,
                Outcome::Advanced,
            ))
        })
    }

    fn reserve_fresh(&self, original: &OriginalProvider) -> Result<Edit<Attempt>> {
        let row = Attempt {
            session: self.session.clone(),
            original: original.clone(),
            fresh: NativeOperationId::from_random_bytes(private_fs::random_bytes()?),
            launch_recipe: None,
            start: None,
            phase: Phase::Reserved,
        };
        need(
            original.distinct_from(self.session, &row.fresh),
            StoreFault::Changed,
        )?;
        Ok(Edit::Replace(encode(self.session, &row)?, row))
    }

    fn edit<T>(&self, apply: impl FnOnce(Option<Attempt>) -> Result<Edit<T>>) -> Result<T> {
        self.document().update_from(
            Directory::open_owner_writable(self.root)?,
            LOCK_WAIT,
            |snapshot| apply(decode(snapshot, self.session)?),
        )
    }

    fn document(&self) -> Document<'_> {
        Document {
            name: &self.leaf,
            lock: ".boxed-provider-recovery.lock",
            temporary: ".boxed-provider-recovery-",
            bound: MAX_JOURNAL_BYTES,
            stamp: private_fs::private_stamp,
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct StoredRow<T> {
    version: u8,
    session: T,
    continuation: T,
    original_conversation: Option<T>,
    binding: [u8; 32],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    original_decision: Option<OriginalDecision>,
    fresh_conversation: T,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    launch_recipe: Option<Box<str>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    start: Option<Box<StartRecord>>,
    phase: Phase,
}

fn encode(session: &ProfileSessionId, row: &Attempt) -> Result<Vec<u8>> {
    serde_json::to_vec(&StoredRow {
        version: 1,
        session: session.as_str(),
        continuation: row.original.continuation.as_str(),
        original_conversation: row
            .original
            .conversation
            .as_ref()
            .map(ProfileSessionId::as_str),
        binding: row.original.binding,
        original_decision: row.original.decision.clone(),
        fresh_conversation: row.fresh.as_str(),
        launch_recipe: row.launch_recipe.clone(),
        start: row.start.clone(),
        phase: row.phase,
    })
    .map_err(|_| INVALID)
}

fn decode(snapshot: &Snapshot, session: &ProfileSessionId) -> Result<Option<Attempt>> {
    let Some(bytes) = snapshot.existing() else {
        return Ok(None);
    };
    let wire: StoredRow<String> = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    need(
        wire.version == 1 && wire.session == session.as_str(),
        StoreFault::PrivateFile,
    )?;
    let original = OriginalProvider {
        continuation: NativeOperationId::parse(&wire.continuation).map_err(|_| INVALID)?,
        conversation: wire
            .original_conversation
            .as_deref()
            .map(ProfileSessionId::parse)
            .transpose()
            .map_err(|_| INVALID)?,
        binding: wire.binding,
        decision: wire.original_decision,
    };
    let fresh = NativeOperationId::parse(&wire.fresh_conversation).map_err(|_| INVALID)?;
    need(
        original.distinct_from(session, &fresh),
        StoreFault::PrivateFile,
    )?;
    let row = Attempt {
        session: session.clone(),
        original,
        fresh,
        launch_recipe: wire.launch_recipe,
        start: wire.start,
        phase: wire.phase,
    };
    need(
        row.valid_recipe() && row.valid_start_record(),
        StoreFault::PrivateFile,
    )?;
    Ok(Some(row))
}

#[cfg(test)]
mod tests;
