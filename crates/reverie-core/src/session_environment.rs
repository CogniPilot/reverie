//! Live provider environment and the pending tmux removals for one session.
use indexmap::{IndexMap, IndexSet};
use std::{cell::Cell, sync::Arc};

pub type EnvEntry = (Vec<u16>, Vec<u16>);
type Overrides = IndexMap<Vec<u16>, Vec<u16>>;
type Removals = IndexMap<Vec<u16>, Arc<()>>;

const ACCOUNT_KEYS: &[&str] = &[
    "CODEX_HOME",
    "CLAUDE_CONFIG_DIR",
    "XDG_DATA_HOME",
    "OPENCODE_CONFIG_CONTENT",
];
const DISK_KEYS: &[&str] = &[
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "REVERIE_RESEARCH_CYCLE_ID",
    "REVERIE_EMPLOYEE_ID",
    "REVERIE_RESEARCH_DEADLINE_AT",
];

pub struct EnvironmentRollback {
    claim: Arc<()>,
    values: Option<Overrides>,
    removals: IndexSet<Vec<u16>>,
}

/// Each key retains the exact removal requested at the original dispatch.
pub struct EnvironmentRemovals(Removals);

impl EnvironmentRemovals {
    pub fn keys(&self) -> impl Iterator<Item = &[u16]> {
        self.0.keys().map(Vec::as_slice)
    }
}

/// An in-process launch recipe check with no copy of the private environment.
pub struct EnvironmentLaunchCheck {
    generation: Arc<()>,
    recipe: Vec<u16>,
    current: Cell<bool>,
}

#[derive(Default)]
pub struct SessionEnvironment {
    values: Option<Overrides>,
    removals: Removals,
    rollback: Option<Arc<()>>,
    launch_generation: Arc<()>,
}

impl SessionEnvironment {
    pub fn entries(&self) -> Option<impl Iterator<Item = (&[u16], &[u16])>> {
        self.values.as_ref().map(|map| {
            map.iter()
                .map(|(key, value)| (key.as_slice(), value.as_slice()))
        })
    }

    pub fn get(&self, key: &[u16]) -> Option<&[u16]> {
        self.values.as_ref()?.get(key).map(Vec::as_slice)
    }

    pub fn update(&mut self, remove: Vec<Vec<u16>>, assign: Vec<EnvEntry>) {
        let mut changed = !remove.is_empty();
        for key in remove {
            if let Some(values) = self.values.as_mut() {
                values.shift_remove(&key);
            }
            self.removals.insert(key, Arc::new(()));
        }
        for (key, value) in assign {
            changed |= self.removals.shift_remove(&key).is_some();
            let values = self.values.get_or_insert_default();
            if values.get(&key) != Some(&value) {
                values.insert(key, value);
                changed = true;
            }
        }
        if changed {
            self.launch_generation = Arc::new(());
        }
    }

    pub fn capture_launch(&self, recipe: Vec<u16>) -> EnvironmentLaunchCheck {
        EnvironmentLaunchCheck {
            generation: self.launch_generation.clone(),
            recipe,
            current: Cell::new(true),
        }
    }

    pub fn launch_current(&self, check: &EnvironmentLaunchCheck, recipe: &[u16]) -> bool {
        let current = check.current.get()
            && Arc::ptr_eq(&self.launch_generation, &check.generation)
            && check.recipe == recipe;
        check.current.set(current);
        current
    }

    pub fn select_account(&mut self, assign: Vec<EnvEntry>) {
        self.values.get_or_insert_default();
        self.update(
            ACCOUNT_KEYS
                .iter()
                .map(|key| key.encode_utf16().collect())
                .collect(),
            assign,
        );
    }

    pub fn persisted(&self, subscription: bool) -> impl Iterator<Item = (&[u16], &[u16])> {
        self.entries()
            .into_iter()
            .flatten()
            .filter(move |(key, _)| persists(key, subscription))
    }

    pub fn merge_launch(&mut self, entries: Vec<EnvEntry>, subscription: bool) -> Vec<Vec<u16>> {
        let assign: Vec<_> = entries
            .into_iter()
            .filter(|(key, value)| !value.is_empty() && !persists(key, subscription))
            .collect();
        let merged = assign.iter().map(|(key, _)| key.clone()).collect();
        self.update(Vec::new(), assign);
        merged
    }

    pub fn capture_rollback(&mut self) -> EnvironmentRollback {
        let claim = Arc::new(());
        self.rollback = Some(claim.clone());
        EnvironmentRollback {
            claim,
            values: self.values.clone(),
            removals: self.removals.keys().cloned().collect(),
        }
    }

    pub fn restore(&mut self, backup: &EnvironmentRollback) -> bool {
        if !self.owns_rollback(backup) {
            return false;
        }
        self.rollback = None;
        let mut remove = backup.removals.clone();
        remove.extend(self.removals.keys().cloned());
        remove.extend(self.values.iter().flat_map(|values| values.keys().cloned()));
        if let Some(values) = &backup.values {
            remove.retain(|key| !values.contains_key(key));
        }
        self.values = backup.values.clone();
        self.removals = remove.into_iter().map(|key| (key, Arc::new(()))).collect();
        self.launch_generation = Arc::new(());
        true
    }

    pub fn owns_rollback(&self, backup: &EnvironmentRollback) -> bool {
        self.rollback
            .as_ref()
            .is_some_and(|claim| Arc::ptr_eq(claim, &backup.claim))
    }

    pub fn removals(&self) -> impl Iterator<Item = &[u16]> {
        self.removals.keys().map(Vec::as_slice)
    }

    pub fn capture_removals(&self) -> EnvironmentRemovals {
        EnvironmentRemovals(self.removals.clone())
    }

    pub fn acknowledge_removals(&mut self, sent: &EnvironmentRemovals) {
        self.removals.retain(|key, claim| {
            !sent
                .0
                .get(key)
                .is_some_and(|previous| Arc::ptr_eq(previous, claim))
        });
    }
}

fn persists(key: &[u16], subscription: bool) -> bool {
    const PREFIX: &str = "CLAUDE_CODE_";
    key.get(..PREFIX.len())
        .is_some_and(|head| head.iter().copied().eq(PREFIX.encode_utf16()))
        || DISK_KEYS
            .iter()
            .any(|name| key.iter().copied().eq(name.encode_utf16()))
        || (subscription && key.iter().copied().eq("XDG_DATA_HOME".encode_utf16()))
}

#[cfg(test)]
mod tests;
