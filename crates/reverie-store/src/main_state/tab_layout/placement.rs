//! Move entire following tab families and place newly created session tabs.
use super::{
    Kind, Layout, LayoutResult, Placement, RefKey, TabRef, read_layout,
    reconcile::{Facts, observed_parent, read_facts, reconcile_layout},
    state::wire,
};
use std::collections::{HashMap, HashSet};

fn key(kind: &str, id: &[u16]) -> LayoutResult<RefKey> {
    let kind = match kind {
        "session" => Kind::Session,
        "webview" => Kind::Webview,
        _ => return Err("tab kind must be session or webview".into()),
    };
    Ok(RefKey {
        kind,
        id: id.to_vec(),
    })
}

fn describe(key: &RefKey) -> String {
    format!("{}:{}", key.kind.name(), String::from_utf16_lossy(&key.id))
}

fn group_index(layout: &Layout, target: &[u16]) -> Option<usize> {
    layout.groups.iter().position(|group| group.id == target)
}

fn position(layout: &Layout, target: &RefKey) -> Option<(usize, usize)> {
    layout
        .containers()
        .enumerate()
        .find_map(|(container, refs)| {
            Some((container, refs.iter().position(|tab| tab.key == *target)?))
        })
}

fn family_keys(layout: &Layout, root: &RefKey, facts: &Facts) -> HashSet<RefKey> {
    let tabs = layout.containers().flatten().collect::<Vec<_>>();
    let stored = tabs.iter().map(|&tab| &tab.key).collect::<HashSet<_>>();
    let mut children = HashMap::<&RefKey, Vec<&RefKey>>::new();
    for tab in tabs {
        if tab.key.kind == Kind::Session
            && tab.placement == Placement::Inherited
            && let Some(parent) = observed_parent(facts, &tab.key)
            && stored.contains(parent)
        {
            children.entry(parent).or_default().push(&tab.key);
        }
    }
    let mut selected = HashSet::new();
    let mut pending = vec![root];
    while let Some(ancestor) = pending.pop() {
        if selected.insert(ancestor.clone())
            && let Some(children) = children.get(ancestor)
        {
            pending.extend(children);
        }
    }
    selected
}

fn lift_family(layout: &mut Layout, keys: &HashSet<RefKey>) -> Vec<TabRef> {
    let mut block = Vec::new();
    for refs in layout.containers_mut() {
        let (picked, remaining): (Vec<_>, Vec<_>) = std::mem::take(refs)
            .into_iter()
            .partition(|tab| keys.contains(&tab.key));
        block.extend(picked);
        *refs = remaining;
    }
    block
}

fn reconcile_edited_layout(layout: &mut Layout, facts: &Facts) -> LayoutResult<()> {
    // The previous edit path reparsed the modified layout before reconciling.
    // Already hand-placed tabs keep the canonical placement/focus field order.
    for tab in layout.containers_mut().flatten() {
        if tab.placement == Placement::NewlyManual {
            tab.placement = Placement::Manual;
        }
    }
    reconcile_layout(layout, facts)
}

fn relocate(
    mut layout: Layout,
    target: &RefKey,
    group: Option<&[u16]>,
    index: f64,
    facts: &Facts,
) -> LayoutResult<Layout> {
    reconcile_edited_layout(&mut layout, facts)?;
    if position(&layout, target).is_none() {
        return Err(format!("unknown ref: {}", describe(target)));
    }
    let container = match group {
        Some(id) => group_index(&layout, id)
            .ok_or_else(|| format!("unknown group: {}", String::from_utf16_lossy(id)))?,
        None => layout.groups.len(),
    };
    let keys = family_keys(&layout, target, facts);
    let mut block = lift_family(&mut layout, &keys);
    if target.kind == Kind::Session
        && observed_parent(facts, target).is_some()
        && let Some(tab) = block.first_mut()
    {
        tab.placement = Placement::Manual;
    }
    let refs = layout
        .containers_mut()
        .nth(container)
        .ok_or("tab container is unavailable")?;
    if index.fract() != 0.0 || !(0.0..=refs.len() as f64).contains(&index) {
        return Err(format!(
            "destination index must be between 0 and {}",
            refs.len()
        ));
    }
    let index = index as usize;
    refs.splice(index..index, block);
    reconcile_edited_layout(&mut layout, facts)?;
    Ok(layout)
}

/// Move a tab and its following descendants into the chosen container.
pub fn move_tab(
    layout: &str,
    metadata: &str,
    kind: &str,
    id: &[u16],
    group: Option<&[u16]>,
    index: f64,
) -> LayoutResult<String> {
    let layout = read_layout(layout, true)?;
    let facts = read_facts(metadata)?;
    let moved = relocate(layout, &key(kind, id)?, group, index, &facts)?;
    Ok(wire(&moved.wire()))
}

/// Release a session's manual placement when its owner-valid parent is present.
pub fn follow_parent(layout: &str, metadata: &str, kind: &str, id: &[u16]) -> LayoutResult<String> {
    let mut layout = read_layout(layout, true)?;
    let facts = read_facts(metadata)?;
    reconcile_layout(&mut layout, &facts)?;
    let target = key(kind, id)?;
    if target.kind != Kind::Session {
        return Err("only a session ref can follow a parent".into());
    }
    let parent = observed_parent(&facts, &target).ok_or_else(|| {
        format!(
            "session has no owner-valid parent: {}",
            String::from_utf16_lossy(id)
        )
    })?;
    if !facts.get(parent).is_some_and(Option::is_some) {
        return Err(format!(
            "session parent is not owner-valid: {}",
            String::from_utf16_lossy(&parent.id)
        ));
    }
    let (container, index) =
        position(&layout, &target).ok_or_else(|| format!("unknown ref: {}", describe(&target)))?;
    if position(&layout, parent).is_none() {
        return Err(format!(
            "session parent is not represented: {}",
            String::from_utf16_lossy(&parent.id)
        ));
    }
    let refs = layout
        .containers_mut()
        .nth(container)
        .ok_or("tab container is unavailable")?;
    refs[index].placement = Placement::Inherited;
    reconcile_edited_layout(&mut layout, &facts)?;
    Ok(wire(&layout.wire()))
}

fn descends_from(facts: &Facts, subject: &RefKey, ancestor: &RefKey) -> bool {
    let mut current = subject;
    for _ in 0..=facts.len() {
        let Some(parent) = observed_parent(facts, current) else {
            return false;
        };
        if parent == ancestor {
            return true;
        }
        current = parent;
    }
    false
}

fn pin_created(
    mut layout: Layout,
    subject: &RefKey,
    facts: &Facts,
) -> LayoutResult<(Layout, bool)> {
    let Some(parent) = observed_parent(facts, subject) else {
        return Ok((layout, false));
    };
    let Some((container, from)) = position(&layout, subject) else {
        return Ok((layout, false));
    };
    if !facts.get(parent).is_some_and(Option::is_some) || position(&layout, parent).is_none() {
        return Ok((layout, false));
    }
    let refs = layout
        .containers_mut()
        .nth(container)
        .ok_or("tab container is unavailable")?;
    if refs[from].placement != Placement::Inherited {
        return Ok((layout, false));
    }
    refs[from].make_manual();
    // A fan-out keeps creation order across existing hand-placed siblings and
    // their descendants, after the parent's following block.
    let later = refs[from + 1..]
        .iter()
        .take_while(|tab| tab.key.kind == Kind::Session && descends_from(facts, &tab.key, parent))
        .count();
    if later != 0 {
        let group = layout.groups.get(container).map(|group| group.id.clone());
        layout = relocate(
            layout,
            subject,
            group.as_deref(),
            (from + later) as f64,
            facts,
        )?;
    }
    Ok((layout, true))
}

/// Apply an advisory group hint and the owner's child-follow preference to a
/// just-created session tab. An inapplicable group hint preserves its prior placement.
pub fn place_created_tab(
    layout: &str,
    metadata: &str,
    id: &[u16],
    group: Option<&[u16]>,
    follow: bool,
) -> LayoutResult<String> {
    let subject = key("session", id)?;
    let facts = read_facts(metadata)?;
    let mut proposed = read_layout(layout, true)?;
    let mut changed = false;
    if let Some(id) = group
        && let Some(container) = group_index(&proposed, id)
    {
        let at = proposed.groups[container]
            .refs
            .iter()
            .filter(|tab| tab.key != subject)
            .count();
        if let Ok(placed) = relocate(proposed.clone(), &subject, Some(id), at as f64, &facts) {
            proposed = placed;
            changed = true;
        }
    }
    if !follow {
        let (placed, pinned) = pin_created(proposed, &subject, &facts)?;
        proposed = placed;
        changed |= pinned;
    }
    Ok(if changed {
        wire(&proposed.wire())
    } else {
        layout.to_owned()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_descendants_of_earlier_manual_children_ahead_of_new_siblings() {
        let layout = r#"{"version":4,"groups":[{"id":"g","name":"Group","refs":[{"kind":"session","id":"parent"},{"kind":"session","id":"\ud800","focus":true},{"kind":"session","id":"sibling","placement":"manual"},{"kind":"session","id":"cousin"},{"kind":"webview","id":"web"}]}],"ungrouped":[],"updatedAt":"saved"}"#;
        let metadata = r#"[
            {"kind":"session","id":"parent","ownerValid":true,"visible":true,"order":0},
            {"kind":"session","id":"sibling","ownerValid":true,"visible":true,"order":1,"parentSessionId":"parent"},
            {"kind":"session","id":"cousin","ownerValid":true,"visible":true,"order":2,"parentSessionId":"sibling"},
            {"kind":"session","id":"\ud800","ownerValid":true,"visible":true,"order":3,"parentSessionId":"parent"}
        ]"#;
        assert_eq!(
            place_created_tab(layout, metadata, &[0xd800], None, false).unwrap(),
            r#"{"version":4,"groups":[{"id":"g","name":"Group","refs":[{"kind":"session","id":"parent"},{"kind":"session","id":"sibling","placement":"manual"},{"kind":"session","id":"cousin"},{"kind":"session","id":"\ud800","placement":"manual","focus":true},{"kind":"webview","id":"web"}]}],"ungrouped":[],"updatedAt":"saved"}"#
        );
    }
}
