//! Automatic employee selection and the durable wake-attempt budget.
use std::collections::HashMap;

pub mod dispatch;

const RETRY_WINDOW_MS: f64 = 15.0 * 60_000.0;
const MAX_ATTEMPTS: usize = 3;

pub struct Employee {
    pub id: Vec<u16>,
    pub owner: Option<Vec<u16>>,
    pub reports_to: Option<Vec<u16>>,
}

pub struct Settings {
    pub owner: Option<Vec<u16>>,
    pub coordinator: Option<Vec<u16>>,
    pub selected: Option<Vec<u16>>,
    pub automatic: Option<bool>,
}

#[derive(Default)]
pub struct WakeSelection {
    pub roots: Vec<usize>,
    pub blocked: Vec<usize>,
    pub automatic: Vec<usize>,
}

type EmployeesById<'a> = HashMap<&'a [u16], Option<usize>>;
type SettingsByOwner<'a> = HashMap<Option<&'a [u16]>, &'a Settings>;

#[derive(Clone, Copy)]
enum Parent {
    Owner,
    Employee(usize),
    Unresolved,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Position {
    Unseen,
    Visiting,
    Root,
    Report,
    Blocked,
}

pub fn selection(employees: &[Employee], settings: &[Settings]) -> WakeSelection {
    let mut by_id = EmployeesById::new();
    for (index, employee) in employees.iter().enumerate() {
        by_id
            .entry(&employee.id)
            .and_modify(|id| *id = None)
            .or_insert(Some(index));
    }
    let mut by_owner = SettingsByOwner::new();
    for setting in settings {
        by_owner.entry(setting.owner.as_deref()).or_insert(setting);
    }
    let parents: Vec<_> = employees
        .iter()
        .map(|employee| {
            let setting = by_owner.get(&employee.owner.as_deref()).copied();
            parent(employee, setting, employees, &by_id)
        })
        .collect();
    let positions = classify(&parents);
    let mut result = WakeSelection::default();
    let mut roots_per_owner = HashMap::new();
    for (index, position) in positions.iter().enumerate() {
        match position {
            Position::Root => {
                result.roots.push(index);
                *roots_per_owner
                    .entry(employees[index].owner.as_deref())
                    .or_insert(0usize) += 1;
            }
            Position::Blocked => result.blocked.push(index),
            _ => {}
        }
    }
    for (index, employee) in employees.iter().enumerate() {
        let owner = employee.owner.as_deref();
        let setting = by_owner.get(&owner).copied();
        let sole_root =
            positions[index] == Position::Root && roots_per_owner.get(&owner) == Some(&1);
        if by_id.get(employee.id.as_slice()) == Some(&Some(index))
            && selected(employee, setting, sole_root)
        {
            result.automatic.push(index);
        }
    }
    result
}

fn parent(
    employee: &Employee,
    settings: Option<&Settings>,
    employees: &[Employee],
    by_id: &EmployeesById<'_>,
) -> Parent {
    if by_id.get(employee.id.as_slice()) == Some(&None) {
        return Parent::Unresolved;
    }
    let id = employee.reports_to.as_deref().or_else(|| {
        settings?
            .coordinator
            .as_deref()
            .filter(|id| *id != employee.id.as_slice())
    });
    let Some(id) = id.filter(|id| !id.is_empty() && !id.iter().copied().eq("owner".encode_utf16()))
    else {
        return Parent::Owner;
    };
    match by_id.get(id).copied().flatten() {
        Some(index) if employees[index].owner == employee.owner => Parent::Employee(index),
        _ => Parent::Unresolved,
    }
}

fn classify(parents: &[Parent]) -> Vec<Position> {
    let mut positions: Vec<_> = parents
        .iter()
        .map(|parent| match parent {
            Parent::Owner => Position::Root,
            Parent::Unresolved => Position::Blocked,
            Parent::Employee(_) => Position::Unseen,
        })
        .collect();
    let mut path = Vec::new();
    for start in 0..parents.len() {
        let mut cursor = start;
        let result = loop {
            match (positions[cursor], parents[cursor]) {
                (Position::Root | Position::Report, _) => break Position::Report,
                (Position::Unseen, Parent::Employee(parent)) => {
                    path.push(cursor);
                    positions[cursor] = Position::Visiting;
                    cursor = parent;
                }
                (Position::Unseen | Position::Visiting | Position::Blocked, _) => {
                    break Position::Blocked;
                }
            }
        };
        for index in path.drain(..) {
            positions[index] = result;
        }
    }
    positions
}

fn selected(employee: &Employee, settings: Option<&Settings>, sole_root: bool) -> bool {
    if settings.and_then(|setting| setting.automatic) == Some(false) {
        return false;
    }
    settings
        .and_then(|setting| setting.selected.as_deref())
        .filter(|id| !id.is_empty())
        .map_or(sole_root, |id| id == employee.id.as_slice())
}

pub fn attempt(
    history: &[f64],
    now: f64,
    automatic: bool,
    enabled: Option<bool>,
) -> Option<Vec<f64>> {
    if !now.is_finite() || (automatic && enabled == Some(false)) {
        return None;
    }
    let mut recent: Vec<_> = history
        .iter()
        .copied()
        .filter(|at| *at > now - RETRY_WINDOW_MS)
        .take(MAX_ATTEMPTS)
        .collect();
    if recent.len() == MAX_ATTEMPTS {
        return None;
    }
    recent.push(now);
    Some(recent)
}

#[cfg(test)]
mod tests;
