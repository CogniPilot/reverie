//! Cross-field invariants of a persisted Docker replacement seed.
use crate::{docker_worker_credential::MAX_SAFE_GENERATION, docker_worker_selection::Binding};
use reverie_core::plan_move::MAX_JOURNAL_BYTES;
use serde::Deserialize;
use serde_json::value::RawValue;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Seed<'a> {
    force_busy: bool,
    return_to_office: Option<bool>,
    #[serde(borrow)]
    source: Source<'a>,
    #[serde(borrow)]
    target: Target<'a>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Source<'a> {
    #[serde(borrow)]
    record: &'a RawValue,
    binding: Binding,
    provider_source_digest: &'a str,
    observation: Observation,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record<'a> {
    version: u8,
    provider_source_digest: Option<&'a str>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum Observation {
    Running { provider: ProviderObservation },
    Stopped,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum ProviderObservation {
    Observed,
    Unobserved,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Target<'a> {
    session_id: &'a str,
    session_generation: u64,
    operation_id: &'a str,
    credential_id: &'a str,
    account_snapshot_digest: &'a str,
    #[serde(borrow)]
    account_source: AccountSource<'a>,
    #[serde(borrow)]
    worker_image: Image<'a>,
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
enum AccountSource<'a> {
    Canonical,
    RetainedGeneration {
        original_canonical_snapshot_digest: &'a str,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Image<'a> {
    source_image_id: &'a str,
}

pub fn valid_seed_scope(wire: &str) -> bool {
    wire.len() <= MAX_JOURNAL_BYTES as usize
        && serde_json::from_str::<Seed<'_>>(wire).is_ok_and(|seed| seed.valid())
}

impl Seed<'_> {
    fn valid(&self) -> bool {
        let cooperative = self.return_to_office != Some(true)
            && matches!(
                self.source.observation,
                Observation::Running {
                    provider: ProviderObservation::Observed
                }
            );
        (self.force_busy || cooperative)
            && self.source.valid()
            && self.target.matches(&self.source.binding)
    }
}

impl Source<'_> {
    fn valid(&self) -> bool {
        self.binding.matches_published(self.record.get())
            && serde_json::from_str::<Record<'_>>(self.record.get()).is_ok_and(|row| {
                row.version == 1 || row.provider_source_digest == Some(self.provider_source_digest)
            })
    }
}

impl Target<'_> {
    fn matches(&self, binding: &Binding) -> bool {
        let same_account = match self.account_source {
            AccountSource::Canonical => true,
            AccountSource::RetainedGeneration {
                original_canonical_snapshot_digest,
            } => original_canonical_snapshot_digest == self.account_snapshot_digest,
        };
        same_account
            && self.session_id != binding.session_id
            && (1..=MAX_SAFE_GENERATION).contains(&self.session_generation)
            && Some(self.session_generation) == binding.session_generation.checked_add(1)
            && self.operation_id != binding.operation_id
            && self.credential_id != binding.credential_id
            && self.worker_image.source_image_id == binding.image_id
    }
}
