//! Apply the flat session order without giving it authority over layout groups.
use super::{
    Kind, Layout, LayoutResult, Placement, RefKey, TabRef, read_layout,
    reconcile::{Facts, read_facts, reconcile_layout},
    state::wire,
};
use reverie_core::session_order;
use std::collections::HashMap;

/// Rank visible sessions within each of their stored containers, then reconcile
/// lineage. A partial browser request can retain the current tail of known IDs.
pub fn rank_sessions(
    layout: &str,
    metadata: &str,
    requested_order: Vec<session_order::Id>,
    append_unlisted: bool,
) -> LayoutResult<String> {
    let mut layout = read_layout(layout, false)?;
    let facts = read_facts(metadata)?;
    let order = if append_unlisted {
        let current = layout
            .containers()
            .flatten()
            .filter(|tab| known_session(tab, &facts))
            .map(|tab| tab.key.id.clone())
            .collect();
        session_order::merge(requested_order, current)
    } else {
        session_order::normalize(requested_order)
    };
    let ranks = order
        .iter()
        .enumerate()
        .map(|(rank, id)| (id.as_slice(), rank))
        .collect();
    for refs in layout.containers_mut() {
        rank_container(refs, &facts, &ranks);
    }
    separate_split_children(&mut layout, &facts);
    reconcile_layout(&mut layout, &facts)?;
    Ok(wire(&layout.wire()))
}

fn known_session(tab: &TabRef, facts: &Facts) -> bool {
    tab.key.kind == Kind::Session && facts.get(&tab.key).is_some_and(Option::is_some)
}

fn rank_container(refs: &mut [TabRef], facts: &Facts, ranks: &HashMap<&[u16], usize>) {
    let mut placed = refs
        .iter()
        .enumerate()
        .filter(|(_, tab)| known_session(tab, facts))
        .filter_map(|(position, tab)| {
            Some((position, *ranks.get(tab.key.id.as_slice())?, tab.clone()))
        })
        .collect::<Vec<_>>();
    let positions = placed
        .iter()
        .map(|&(position, _, _)| position)
        .collect::<Vec<_>>();
    placed.sort_unstable_by_key(|&(_, rank, _)| rank);
    for (position, (_, _, tab)) in positions.into_iter().zip(placed) {
        refs[position] = tab;
    }
}

type Parents = HashMap<RefKey, RefKey>;

fn following_parent(tab: &TabRef, facts: &Facts) -> Option<RefKey> {
    if !known_session(tab, facts) || tab.placement != Placement::Inherited {
        return None;
    }
    let parent = facts.get(&tab.key)?.as_ref()?.parent.as_ref()?;
    facts.get(parent)?.as_ref()?;
    Some(parent.clone())
}

fn separate_split_children(layout: &mut Layout, facts: &Facts) {
    let mut following = layout
        .containers()
        .flatten()
        .filter_map(|tab| Some((tab.key.clone(), following_parent(tab, facts)?)))
        .collect::<Parents>();
    // Hand-placing one tab can split a different tab from the parent's
    // remaining descendants. Preserve the stored traversal order on each pass.
    loop {
        let mut changed = false;
        for refs in layout.containers_mut() {
            changed |= separate_in_container(refs, &mut following);
        }
        if !changed {
            break;
        }
    }
}

fn separate_in_container(refs: &mut [TabRef], following: &mut Parents) -> bool {
    let positions = refs
        .iter()
        .enumerate()
        .filter(|(_, tab)| tab.key.kind == Kind::Session)
        .map(|(at, tab)| (&tab.key, at))
        .collect::<HashMap<_, _>>();
    let mut split = Vec::new();
    for (at, tab) in refs.iter().enumerate() {
        let key = &tab.key;
        let Some(parent) = following.get(key) else {
            continue;
        };
        let in_block = positions.get(parent).is_some_and(|&parent_at| {
            parent_at < at
                && refs[parent_at + 1..at].iter().all(|between| {
                    between.key.kind != Kind::Session
                        || descends_from(&between.key, parent, following)
                })
        });
        if !in_block {
            following.remove(key);
            split.push(at);
        }
    }
    for &at in &split {
        // The legacy route normalized newly hand-placed refs before
        // returning them, giving these placements the saved field order.
        refs[at].placement = Placement::Manual;
    }
    !split.is_empty()
}

fn descends_from(key: &RefKey, ancestor: &RefKey, following: &Parents) -> bool {
    let mut current = key;
    for _ in 0..=following.len() {
        let Some(parent) = following.get(current) else {
            return false;
        };
        if parent == ancestor {
            return true;
        }
        current = parent;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completes_partial_order_without_moving_webviews_between_session_slots() {
        let layout = r#"{"version":3,"groups":[],"ungrouped":[{"kind":"session","id":"parent"},{"kind":"webview","id":"w"},{"kind":"session","id":"child","focus":true},{"kind":"session","id":"\ud801"}],"updatedAt":"now"}"#;
        let facts = r#"[
            {"kind":"session","id":"parent","ownerValid":true,"visible":true,"order":0},
            {"kind":"session","id":"child","ownerValid":true,"visible":true,"order":1,"parentSessionId":"parent"},
            {"kind":"session","id":"\ud801","ownerValid":true,"visible":true,"order":2},
            {"kind":"session","id":"foreign","ownerValid":false,"visible":true,"order":3}
        ]"#;
        let requested = [
            "foreign".encode_utf16().collect(),
            vec![0xd801],
            "child".encode_utf16().collect(),
            vec![0xd801],
        ];
        assert_eq!(
            rank_sessions(layout, facts, requested.to_vec(), true).unwrap(),
            r#"{"version":3,"groups":[],"ungrouped":[{"kind":"session","id":"\ud801"},{"kind":"webview","id":"w"},{"kind":"session","id":"child","placement":"manual","focus":true},{"kind":"session","id":"parent"}],"updatedAt":"now"}"#
        );
    }
}
