//! Bind a broker inventory observation to the company bindings that requested
//! it. This never authorizes a start. The broker still enforces attach-only.
use reverie_contracts::reboot_restore::OfferSnapshot;
use reverie_core::{
    ids::ProfileSessionId,
    reboot_plan::{PendingRow, Plan},
};
use std::collections::BTreeSet;

pub const MAX_LAPTOPS: usize = 256;

/// Only the company facts required for a fresh attachment decision.
pub struct Employee {
    pub id: Vec<u16>,
    pub owner: Option<Vec<u16>>,
    pub session_id: String,
    pub generation: f64,
    pub desired_running: bool,
    pub on_vacation: bool,
    pub binding_migration: bool,
    pub docker_binding: bool,
}

impl Employee {
    fn eligible(&self) -> bool {
        !self.id.is_empty()
            && self.generation >= 1.0
            && self.generation.fract() == 0.0
            && self.desired_running
            && !self.on_vacation
            && !self.binding_migration
            && !self.docker_binding
    }
}

pub struct Attachment {
    original: Employee,
    pending: Option<PendingRow>,
    revoked: bool,
}

#[derive(Debug)]
pub struct InvalidInventory;

/// Validate the complete inventory before issuing any candidates. A duplicate
/// company binding is ambiguous even when only one employee wants to run.
pub fn plan(
    offer: &Plan<OfferSnapshot>,
    running: Vec<String>,
    employees: Vec<Employee>,
) -> Result<Vec<Attachment>, InvalidInventory> {
    if running.len() > MAX_LAPTOPS {
        return Err(InvalidInventory);
    }
    let mut sessions = BTreeSet::new();
    for id in running {
        let session = ProfileSessionId::parse(&id).map_err(|_| InvalidInventory)?;
        if !sessions.insert(session) {
            return Err(InvalidInventory);
        }
    }
    let mut seen = BTreeSet::new();
    for employee in &employees {
        if !seen.insert(&employee.session_id)
            && let Ok(session) = ProfileSessionId::parse(&employee.session_id)
        {
            sessions.remove(&session);
        }
    }
    Ok(employees
        .into_iter()
        .filter_map(|original| {
            let session = ProfileSessionId::parse(&original.session_id).ok()?;
            if !sessions.contains(&session) || !original.eligible() {
                return None;
            }
            let pending = offer
                .observe_pending(session.as_str().encode_utf16().collect(), |entry| {
                    entry.owner() == original.owner.as_deref()
                });
            Some(Attachment {
                original,
                pending,
                revoked: false,
            })
        })
        .collect())
}

impl Attachment {
    pub fn session_id(&self) -> &str {
        &self.original.session_id
    }

    pub fn owner(&self) -> Option<&[u16]> {
        self.original.owner.as_deref()
    }

    /// A withdrawn attempt cannot become valid again during an awaited effect.
    pub fn current(&mut self, employee: Option<Employee>) -> bool {
        self.revoked |= !employee.is_some_and(|row| {
            row.eligible()
                && row.id == self.original.id
                && row.session_id == self.original.session_id
                && row.generation == self.original.generation
                && row.owner == self.original.owner
        });
        !self.revoked
    }

    pub fn connected(mut self, plan: &mut Plan<OfferSnapshot>, current: Option<Employee>) -> bool {
        if !self.current(current) {
            return false;
        }
        if let Some(pending) = self.pending {
            plan.dismiss_pending(pending);
        }
        true
    }
}

#[cfg(test)]
mod tests;
