//! Project the exact retained source for a primary owner's plan move preview.
use super::{CompanyWorkers, Namespace, SelectedWorker, SourceHolds, SourceObservation};
use crate::{
    docker_worker_selection::{PlanSource, RecordImage},
    js_json::{self, Value},
};
use serde::Deserialize;
use serde_json::value::RawValue;

#[derive(PartialEq, Eq)]
pub struct PlanMoveSource {
    pub worker: SelectedWorker,
    pub original: PlanSource,
    pub namespace: Namespace,
    pub name: Option<String>,
    pub provider_digest: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    worker_image: RecordImage,
}

pub(super) fn record_image(wire: &str) -> Option<RecordImage> {
    Some(serde_json::from_str::<Record>(wire).ok()?.worker_image)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Person<'a> {
    #[serde(borrow)]
    name: Option<&'a RawValue>,
    #[serde(borrow)]
    docker_binding: &'a RawValue,
}

impl CompanyWorkers {
    pub fn plan_move_source(
        &self,
        employee: &str,
        session: &str,
        mode: &str,
        holds: SourceHolds,
        observed: SourceObservation,
    ) -> Option<PlanMoveSource> {
        let provider = self.existing_provider(
            employee,
            None,
            |id| (id == session).then_some(holds),
            |_| Some(observed),
        )?;
        if !provider.agrees_with_mode(mode) {
            return None;
        }
        let worker = provider.publication.primary_worker()?;
        let record = self.records.get(provider.row_index())?.wire.get();
        let person: Person<'_> = serde_json::from_str(self.employee(employee)?.wire.get()).ok()?;
        let original = PlanSource::parse(record, person.docker_binding.get())?;
        Some(PlanMoveSource {
            worker,
            original,
            namespace: provider.runtime_namespace()?,
            name: person.name.and_then(display),
            provider_digest: provider.subject().provider_source_digest.clone(),
        })
    }
}

fn display(raw: &RawValue) -> Option<String> {
    let Value::String(name) = js_json::parse_unique(raw.get(), 2).ok()? else {
        return None;
    };
    (1..=4096)
        .contains(&name.len())
        .then(|| raw.get().to_owned())
}
