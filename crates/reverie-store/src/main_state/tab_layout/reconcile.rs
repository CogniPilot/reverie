//! Reconcile saved tab membership and session lineage against current owner facts.
use super::{
    Kind, Layout, LayoutResult, MAX_REFS, Placement, RefKey, TabRef, object, read_layout, ref_key,
};
use reverie_contracts::js_json::{self, Object, Value};
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
};

pub(super) struct Fact {
    order: f64,
    pub(super) parent: Option<RefKey>,
}

pub(super) fn observed_parent<'a>(facts: &'a Facts, key: &RefKey) -> Option<&'a RefKey> {
    facts.get(key)?.as_ref()?.parent.as_ref()
}

pub(super) type Facts = HashMap<RefKey, Option<Fact>>;

pub(super) fn read_facts(json: &str) -> LayoutResult<Facts> {
    let Ok(Value::Array(rows)) = js_json::parse(json, 128) else {
        return Err("metadata must be an array".into());
    };
    read_fact_rows(&rows)
}

pub(super) fn read_fact_rows(rows: &[Value]) -> LayoutResult<Facts> {
    let mut facts = Facts::new();
    let mut valid = 0;
    for row in rows {
        let row = object(row, "metadata entry")?;
        let key =
            ref_key(row, "metadata").map_err(|_| "metadata contains an invalid ref identity")?;
        let order = fact_order(row, &key)?;
        let allowed = ["ownerValid", "visible"]
            .into_iter()
            .all(|field| row.get(field).is_some_and(js_json::truthy));
        let fact = facts.entry(key).or_default();
        if allowed && fact.is_none() {
            *fact = Some(Fact {
                order,
                parent: parent_hint(row.get("parentSessionId")),
            });
            valid += 1;
        }
    }
    if valid > MAX_REFS {
        return Err(format!("owner layout cannot exceed {MAX_REFS} refs"));
    }
    Ok(facts)
}

fn fact_order(row: &Object, key: &RefKey) -> LayoutResult<f64> {
    match row.get("order") {
        Some(Value::Number(order)) if order.is_finite() => Ok(*order),
        _ => Err(format!(
            "metadata order is invalid for {}",
            String::from_utf16_lossy(&key.id)
        )),
    }
}

fn parent_hint(value: Option<&Value>) -> Option<RefKey> {
    match value {
        Some(Value::String(id)) if !id.is_empty() => Some(RefKey {
            kind: Kind::Session,
            id: id.clone(),
        }),
        _ => None,
    }
}

/// Preserve unknown references until a deletion or visibility fact rules them out.
fn place_members(layout: &mut Layout, facts: &Facts) -> LayoutResult<()> {
    let mut seen = HashSet::new();
    for container in layout.containers_mut() {
        container.retain(|tab| {
            !matches!(facts.get(&tab.key), Some(None)) && seen.insert(tab.key.clone())
        });
    }
    let mut additions = facts
        .iter()
        .filter(|(key, _)| !seen.contains(*key))
        .filter_map(|(key, fact)| Some((key, fact.as_ref()?.order)))
        .collect::<Vec<_>>();
    if seen.len() + additions.len() > MAX_REFS as usize {
        return Err(format!("normalized layout cannot exceed {MAX_REFS} refs"));
    }
    additions.sort_unstable_by(|(a, a_order), (b, b_order)| {
        a_order
            .partial_cmp(b_order)
            .unwrap_or(Ordering::Equal)
            .then(a.cmp(b))
    });
    layout
        .ungrouped
        .extend(additions.into_iter().map(|(key, _)| TabRef {
            key: key.clone(),
            placement: Placement::Inherited,
            focus: false,
        }));
    Ok(())
}

struct Located {
    tab: TabRef,
    container: usize,
}

fn following_parents(refs: &[Located], facts: &Facts) -> Vec<Option<usize>> {
    let active = refs
        .iter()
        .enumerate()
        .filter(|(_, item)| facts.get(&item.tab.key).is_some_and(Option::is_some))
        .map(|(index, item)| (&item.tab.key, index))
        .collect::<HashMap<_, _>>();
    refs.iter()
        .map(|item| {
            let tab = &item.tab;
            if tab.placement != Placement::Inherited || tab.key.kind != Kind::Session {
                return None;
            }
            let parent = facts.get(&tab.key)?.as_ref()?.parent.as_ref()?;
            active.get(parent).copied()
        })
        .collect()
}

/// Follow stored order and hand-place the tab whose edge first closes each cycle.
fn break_cycles(refs: &mut [Located], parents: &mut [Option<usize>]) {
    let mut visited_from = vec![None; refs.len()];
    for root in 0..refs.len() {
        let mut current = root;
        while visited_from[current].is_none() {
            visited_from[current] = Some(root);
            let Some(parent) = parents[current] else {
                break;
            };
            if visited_from[parent] == Some(root) {
                refs[current].tab.make_manual();
                parents[current] = None;
                break;
            }
            current = parent;
        }
    }
}

fn distribute(mut refs: Vec<Located>, facts: &Facts, containers: &mut [&mut Vec<TabRef>]) {
    let mut parents = following_parents(&refs, facts);
    break_cycles(&mut refs, &mut parents);

    let mut children = vec![Vec::new(); refs.len()];
    for (child, parent) in parents.iter().enumerate() {
        if let Some(parent) = parent {
            children[*parent].push(child);
        }
    }
    let mut refs = refs.into_iter().map(Some).collect::<Vec<_>>();
    let mut next = Vec::new();
    for (root, parent) in parents.into_iter().enumerate() {
        if parent.is_some() {
            continue;
        }
        let Some(container) = refs[root].as_ref().map(|item| item.container) else {
            continue;
        };
        next.push(root);
        while let Some(index) = next.pop() {
            if let Some(item) = refs[index].take() {
                containers[container].push(item.tab);
            }
            next.extend(children[index].iter().rev().copied());
        }
    }
}

/// Repair legacy duplicates, prune known invalid tabs and keep following children
/// beside their parents. The caller supplies facts scoped to one owner.
pub fn reconcile(layout: &str, metadata: &str) -> LayoutResult<String> {
    let mut layout = read_layout(layout, true)?;
    let facts = read_facts(metadata)?;
    reconcile_layout(&mut layout, &facts)?;
    Ok(super::state::wire(&layout.wire()))
}

pub(super) fn reconcile_layout(layout: &mut Layout, facts: &Facts) -> LayoutResult<()> {
    place_members(layout, facts)?;
    let mut containers = layout.containers_mut().collect::<Vec<_>>();
    let refs = containers
        .iter_mut()
        .enumerate()
        .flat_map(|(container, refs)| {
            std::mem::take(*refs)
                .into_iter()
                .map(move |tab| Located { tab, container })
        })
        .collect();
    distribute(refs, facts, &mut containers);
    Ok(())
}

/// Keep surviving children at their stored locations after an explicit parent deletion.
pub fn materialize_orphans(
    layout: &str,
    metadata: &str,
    removed_parents: &[Vec<u16>],
) -> LayoutResult<String> {
    let mut layout = read_layout(layout, false)?;
    let facts = read_facts(metadata)?;
    let removed = removed_parents
        .iter()
        .map(Vec::as_slice)
        .collect::<HashSet<_>>();
    for refs in layout.containers_mut() {
        refs.retain_mut(|tab| retain_after_deletion(tab, &removed, &facts));
    }
    Ok(super::state::wire(&layout.wire()))
}

fn retain_after_deletion(tab: &mut TabRef, removed: &HashSet<&[u16]>, facts: &Facts) -> bool {
    if tab.key.kind != Kind::Session {
        return true;
    }
    if removed.contains(tab.key.id.as_slice()) {
        return false;
    }
    if let Some(Some(fact)) = facts.get(&tab.key)
        && let Some(parent) = &fact.parent
        && removed.contains(parent.id.as_slice())
    {
        tab.make_manual();
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_unknown_refs_and_focused_utf16_children_through_restore_and_delete() {
        let layout = r#"{"version":4,"groups":[{"id":"g","name":" Work ","refs":[{"kind":"session","id":"parent"}]}],"ungrouped":[{"kind":"session","id":"\ud800","focus":true},{"kind":"webview","id":"unknown"},{"kind":"session","id":"gone"},{"kind":"session","id":"\ud800"}],"updatedAt":"now"}"#;
        let facts = r#"[
            {"kind":"session","id":"parent","ownerValid":true,"visible":true,"order":0},
            {"kind":"session","id":"\ud800","ownerValid":false,"visible":true,"order":1},
            {"kind":"session","id":"\ud800","ownerValid":true,"visible":true,"order":2,"parentSessionId":"parent"},
            {"kind":"session","id":"\ud800","ownerValid":true,"visible":true,"order":3,"parentSessionId":"gone"},
            {"kind":"session","id":"gone","ownerValid":true,"visible":false,"order":4}
        ]"#;
        let restored = reconcile(layout, facts).unwrap();
        assert_eq!(
            restored,
            r#"{"version":4,"groups":[{"id":"g","name":"Work","refs":[{"kind":"session","id":"parent"},{"kind":"session","id":"\ud800","focus":true}]}],"ungrouped":[{"kind":"webview","id":"unknown"}],"updatedAt":"now"}"#
        );
        assert_eq!(reconcile(&restored, facts).unwrap(), restored);
        assert_eq!(
            materialize_orphans(&restored, facts, &["parent".encode_utf16().collect()]).unwrap(),
            r#"{"version":4,"groups":[{"id":"g","name":"Work","refs":[{"kind":"session","id":"\ud800","focus":true,"placement":"manual"}]}],"ungrouped":[{"kind":"webview","id":"unknown"}],"updatedAt":"now"}"#
        );
    }
}
