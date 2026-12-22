//! Fresh launches spend one durable dispatch and keep input held through adoption.
use super::{Attempt, CHANGED, Edit, Journal, Phase, Result, StoreFault, encode, need, private_fs};
use reverie_contracts::boxed_provider::{Hooks, Incarnation, Pane};
use reverie_core::ids::NativeOperationId;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(try_from = "StartWire", into = "StartWire")]
pub struct StartRecord {
    generation: NativeOperationId,
    launch_binding: [u8; 32],
    provider_binding: Option<[u8; 32]>,
    replacement: Option<Box<Replacement>>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Replacement {
    pub(super) pane_id: String,
    pub(super) pane_pid: i32,
    pub(super) pane_start_ticks: String,
    pub(super) incarnation: String,
    pub(super) source_digest: String,
}

impl StartRecord {
    pub fn generation(&self) -> &NativeOperationId {
        &self.generation
    }

    pub fn launch_binding(&self) -> &[u8; 32] {
        &self.launch_binding
    }

    pub fn provider_binding(&self) -> Option<&[u8; 32]> {
        self.provider_binding.as_ref()
    }

    pub(super) fn replacement(&self) -> Option<&Replacement> {
        self.replacement.as_deref()
    }
}

pub struct StartDispatch(Attempt);

impl StartDispatch {
    pub fn attempt(&self) -> &Attempt {
        &self.0
    }
}

pub enum StartClaim {
    Dispatch(StartDispatch),
    Observed(Phase),
}

impl Journal<'_> {
    /// Save the fresh hook generation and exact launch before granting one dispatch.
    pub fn claim_start(&self, attempt: &Attempt) -> Result<StartClaim> {
        self.edit(|before| {
            let mut row = before.ok_or(CHANGED)?;
            need(row.same_attempt(attempt), StoreFault::Changed)?;
            if row.phase >= Phase::StartIssued {
                return Ok(Edit::Confirm(StartClaim::Observed(row.phase)));
            }
            need(
                row.phase == Phase::Stopped
                    && attempt.phase == Phase::Stopped
                    && row.launch_recipe == attempt.launch_recipe,
                StoreFault::Changed,
            )?;
            let launch_binding = row.launch_digest().ok_or(CHANGED)?;
            let generation = NativeOperationId::from_random_bytes(private_fs::random_bytes()?);
            need(row.valid_fresh_generation(&generation), StoreFault::Changed)?;
            row.start = Some(Box::new(StartRecord {
                generation,
                launch_binding,
                provider_binding: None,
                replacement: None,
            }));
            row.phase = Phase::StartIssued;
            Ok(Edit::Replace(
                encode(self.session, &row)?,
                StartClaim::Dispatch(StartDispatch(row)),
            ))
        })
    }

    /// Record a native observation of this fresh provider without releasing input.
    pub fn record_fresh_provider(
        &self,
        attempt: &Attempt,
        provider_binding: [u8; 32],
        pane: &Pane,
        incarnation: &Incarnation,
        source_digest: &str,
    ) -> Result<Attempt> {
        self.edit(|before| {
            let mut row = before.ok_or(CHANGED)?;
            need(row.same_start(attempt), StoreFault::Changed)?;
            let replacement = Replacement {
                pane_id: pane.id.clone(),
                pane_pid: pane.pid,
                pane_start_ticks: pane.start_ticks.clone(),
                incarnation: incarnation.as_str().to_owned(),
                source_digest: source_digest.to_owned(),
            };
            need(row.is_replacement(&replacement), StoreFault::Changed)?;
            let start = row.start.as_mut().ok_or(CHANGED)?;
            need(
                matches!(&pane.hooks, Hooks::Generation(current) if current.matches(start.generation.as_str())),
                StoreFault::Changed,
            )?;
            let allowed = match start.provider_binding {
                Some(binding) => binding == provider_binding,
                None => row.phase == Phase::StartIssued && attempt.phase == Phase::StartIssued,
            };
            need(allowed, StoreFault::Changed)?;
            if let Some(previous) = start.replacement() {
                need(previous == &replacement, StoreFault::Changed)?;
                return Ok(Edit::Confirm(row));
            }
            if start.provider_binding.is_some() && row.phase != Phase::FreshObserved {
                return Ok(Edit::Confirm(row));
            }
            start.provider_binding = Some(provider_binding);
            start.replacement = Some(Box::new(replacement));
            row.phase = Phase::FreshObserved;
            Ok(Edit::Replace(encode(self.session, &row)?, row))
        })
    }

    /// Checkpoint publication of the exact observed provider in the saved Office session.
    /// Input stays held while the worker still has temporary recovery settings.
    pub fn record_adoption(
        &self,
        attempt: &Attempt,
        provider_binding: &[u8; 32],
    ) -> Result<Attempt> {
        need(
            super::publication::confirm_publication(self.root, attempt)?,
            StoreFault::Changed,
        )?;
        self.advance_fresh(
            attempt,
            provider_binding,
            Phase::FreshObserved,
            Phase::Adopted,
        )
    }

    /// Release input after verifying cleanup of the adopted provider's temporary settings.
    pub fn confirm_cleanup(
        &self,
        attempt: &Attempt,
        provider_binding: &[u8; 32],
    ) -> Result<Attempt> {
        need(
            super::publication::confirm_publication(self.root, attempt)?,
            StoreFault::Changed,
        )?;
        self.advance_fresh(attempt, provider_binding, Phase::Adopted, Phase::Finished)
    }

    fn advance_fresh(
        &self,
        attempt: &Attempt,
        provider_binding: &[u8; 32],
        from: Phase,
        to: Phase,
    ) -> Result<Attempt> {
        self.edit(|before| {
            let mut row = before.ok_or(CHANGED)?;
            need(
                row.same_start(attempt)
                    && row.start_record().and_then(StartRecord::provider_binding)
                        == Some(provider_binding)
                    && attempt
                        .start_record()
                        .and_then(StartRecord::provider_binding)
                        == Some(provider_binding)
                    && (attempt.phase == from || attempt.phase == to),
                StoreFault::Changed,
            )?;
            if row.phase == to {
                return Ok(Edit::Confirm(row));
            }
            need(
                row.phase == from && attempt.phase == from,
                StoreFault::Changed,
            )?;
            row.phase = to;
            if to == Phase::Finished {
                row.launch_recipe = None;
            }
            Ok(Edit::Replace(encode(self.session, &row)?, row))
        })
    }
}

impl Attempt {
    fn launch_digest(&self) -> Option<[u8; 32]> {
        Some(Sha256::digest(self.launch_recipe.as_deref()?.as_bytes()).into())
    }

    pub(super) fn valid_recipe(&self) -> bool {
        let Some(wire) = &self.launch_recipe else {
            return true;
        };
        !matches!(self.phase, Phase::Reserved | Phase::Abandoned)
            && self.original_decision().is_some()
            && self
                .launch()
                .and_then(|launch| launch.encode().ok())
                .as_deref()
                == Some(wire.as_ref())
    }

    fn same_start(&self, other: &Self) -> bool {
        self.same_attempt(other)
            && self
                .start_record()
                .zip(other.start_record())
                .is_some_and(|(a, b)| {
                    a.generation == b.generation && a.launch_binding == b.launch_binding
                })
    }

    fn valid_fresh_generation(&self, candidate: &NativeOperationId) -> bool {
        let Some(pane) = self
            .original_decision()
            .and_then(|decision| decision.pane())
        else {
            return false;
        };
        matches!(pane.hooks, Hooks::Generation(old) if !old.matches(candidate.as_str()))
            && candidate != &self.fresh
            && self.original.distinct_from(&self.session, candidate)
    }

    fn is_replacement(&self, replacement: &Replacement) -> bool {
        self.original_decision()
            .and_then(|decision| decision.pane())
            .is_some_and(|original| {
                replacement.pane_id == original.id
                    && replacement.pane_pid > 0
                    && replacement
                        .pane_start_ticks
                        .parse::<u64>()
                        .is_ok_and(|ticks| {
                            ticks > 0 && ticks.to_string() == replacement.pane_start_ticks
                        })
                    && (replacement.pane_pid != original.pid
                        || replacement.pane_start_ticks != original.start_ticks)
                    && Incarnation::decode(&replacement.incarnation)
                        .is_ok_and(|state| state.as_str() == replacement.incarnation)
                    && replacement.source_digest.len() == 64
                    && replacement
                        .source_digest
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            })
    }

    pub(super) fn valid_start_record(&self) -> bool {
        let Some(start) = self.start_record() else {
            // An older retained StartIssued row has no new dispatch authority.
            return !matches!(self.phase, Phase::FreshObserved | Phase::Adopted);
        };
        self.valid_fresh_generation(start.generation())
            && self
                .launch_digest()
                .is_none_or(|digest| digest == start.launch_binding)
            && start.replacement().is_none_or(|replacement| {
                start.provider_binding.is_some() && self.is_replacement(replacement)
            })
            && match self.phase {
                Phase::StartIssued => start.provider_binding.is_none(),
                Phase::FreshObserved | Phase::Adopted | Phase::Finished => {
                    start.provider_binding.is_some()
                }
                _ => false,
            }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct StartWire {
    generation: String,
    launch_binding: [u8; 32],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider_binding: Option<[u8; 32]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    replacement: Option<Box<Replacement>>,
}

impl TryFrom<StartWire> for StartRecord {
    type Error = &'static str;

    fn try_from(wire: StartWire) -> std::result::Result<Self, Self::Error> {
        let generation = NativeOperationId::parse(&wire.generation)
            .map_err(|_| "Invalid recovery hook generation")?;
        Ok(Self {
            generation,
            launch_binding: wire.launch_binding,
            provider_binding: wire.provider_binding,
            replacement: wire.replacement,
        })
    }
}

impl From<StartRecord> for StartWire {
    fn from(record: StartRecord) -> Self {
        Self {
            generation: record.generation.as_str().to_owned(),
            launch_binding: record.launch_binding,
            provider_binding: record.provider_binding,
            replacement: record.replacement,
        }
    }
}
