//! Project owner tab orders into the persisted global order.
use std::collections::HashSet;

/// A legacy identifier is a JavaScript string, including any unpaired surrogates.
pub type Id = Vec<u16>;

/// Keep the first occurrence of each nonempty identifier.
pub fn normalize(ids: impl IntoIterator<Item = Id>) -> Vec<Id> {
    let mut seen = HashSet::new();
    ids.into_iter()
        .filter(|id| !id.is_empty() && seen.insert(id.clone()))
        .collect()
}

/// Keep the preferred order, then append the IDs known only to the existing order.
pub fn merge(preferred: Vec<Id>, existing: Vec<Id>) -> Vec<Id> {
    normalize(preferred.into_iter().chain(existing))
}

/// One owner's current IDs and their requested sequence.
pub struct Projection {
    pub owned: Vec<Id>,
    pub order: Vec<Id>,
}

impl Projection {
    fn apply(self, current: Vec<Id>) -> Vec<Id> {
        let Self { owned, order } = self;
        let owned_set: HashSet<_> = owned.iter().filter(|id| !id.is_empty()).cloned().collect();
        let canonical = normalize(
            order
                .into_iter()
                .filter(|id| owned_set.contains(id))
                .chain(owned),
        );
        let mut ranked = canonical.into_iter();
        let mut result: Vec<_> = current
            .into_iter()
            .map(|id| {
                if owned_set.contains(&id) {
                    ranked.next().unwrap_or(id)
                } else {
                    id
                }
            })
            .collect();
        result.extend(ranked);
        result
    }
}

/// Reorder each owner's slots without moving other owners' tabs.
pub fn recompose(
    current: Vec<Id>,
    projections: impl IntoIterator<Item = Projection>,
    preferred: Option<Vec<Id>>,
) -> Vec<Id> {
    let current = match preferred {
        Some(preferred) => merge(preferred, current),
        None => normalize(current),
    };
    projections
        .into_iter()
        .fold(current, |order, projection| projection.apply(order))
}
