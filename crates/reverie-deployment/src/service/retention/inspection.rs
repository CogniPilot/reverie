//! Read-only investigation of an old extraction whose device number changed.
//! Never widens what automatic or ordinary retention may remove.
use super::*;
use reverie_host::deployment_snapshot::{RehearsalObservation, SnapshotTools};

const INELIGIBLE: &str = "DEPLOYMENT_REHEARSAL_NOT_SUPERSEDED";
const CHANGED: &str = "DEPLOYMENT_REHEARSAL_ROOT_CHANGED";
const MISMATCH: &str = "DEPLOYMENT_REHEARSAL_MANIFEST_CHANGED";

pub(super) struct Selection<'a> {
    active: &'a Operation,
    operation: &'a Operation,
    root: RecordedRoot,
    observed: (u64, u64),
    witness: &'a Path,
}

pub(super) fn select<'a>(history: &'a [Operation], id: &str) -> Result<Selection<'a>> {
    let index = history
        .iter()
        .position(|item| item.plan.operation == id)
        .ok_or_else(|| DeploymentError::new(INELIGIBLE))?;
    require(index >= usize::from(RETAINED_OPERATIONS), INELIGIBLE)?;
    let active = &history[0];
    let operation = &history[index];
    require(
        active.status()?.stage == "HYBRID_READY"
            && active.verified_snapshot()
            && operation.closed_and_superseded_by(&history[index - 1].plan.operation)?
            && operation.may_prune_snapshot()?
            && operation.verified_snapshot()
            && operation.read_record("artifacts-prune-attempt")?["artifacts"]
                == json!([operation.directory.join("snapshot")])
            && operation.read_record("artifacts-pruned")?["allocatedBytes"]
                .as_u64()
                .is_some_and(|n| n > 0)
            && !directory(&operation.directory.join("snapshot"))?,
        INELIGIBLE,
    )?;
    let root = operation
        .rehearsal_root()?
        .ok_or_else(|| DeploymentError::new(INELIGIBLE))?;
    let observed = observe(&root)?;
    for newer in &history[..index] {
        if let Some(other) = newer.rehearsal_root()? {
            require(
                !other.path.starts_with(&root.path)
                    && !root.path.starts_with(&other.path)
                    && other.identity != root.identity
                    && other.identity != observed,
                "DEPLOYMENT_REHEARSAL_ROOT_REUSED",
            )?;
        }
    }
    let witness = witness(active, operation, root.identity.0, observed.0)?;
    Ok(Selection {
        active,
        operation,
        root,
        observed,
        witness,
    })
}

fn observe(root: &RecordedRoot) -> Result<(u64, u64)> {
    let info = fs::symlink_metadata(&root.path)?;
    require(
        info.is_dir()
            && info.ino() == root.identity.1
            && info.dev() != root.identity.0
            && info.uid() == nix::unistd::geteuid().as_raw()
            && info.mode() & 0o7777 == 0o700
            && fs::canonicalize(&root.path)? == root.path,
        CHANGED,
    )?;
    Ok((info.dev(), info.ino()))
}

fn witness<'a>(
    active: &'a Operation,
    original: &Operation,
    before: u64,
    now: u64,
) -> Result<&'a Path> {
    for bind in &active.plan.bind_identities {
        if let Some(path) = bind.rehearsal_witness(&original.plan.bind_identities, before, now)? {
            return Ok(path);
        }
    }
    Err(DeploymentError::new(
        "DEPLOYMENT_REHEARSAL_WITNESS_UNAVAILABLE",
    ))
}

impl Selection<'_> {
    pub(super) fn report(&self, copy: &RehearsalObservation) -> Result<Value> {
        let receipt = self.operation.read_record("snapshot")?;
        require(
            receipt["manifestSHA256"] == copy.manifest_sha256
                && receipt["entries"] == copy.entries
                && receipt["regularBytes"] == copy.regular_bytes,
            MISMATCH,
        )?;
        require(
            observe(&self.root)? == self.observed && copy.root == self.observed,
            CHANGED,
        )?;
        Ok(json!({
            "operation":self.operation.plan.operation, "active":self.active.plan.operation,
            "rehearsalRoot": self.root.path, "recordedDevice":self.root.identity.0,
            "observedDevice":copy.root.0, "rootInode":copy.root.1, "copyInode":copy.copy.1,
            "manifestSHA256":copy.manifest_sha256, "regularBytes":copy.regular_bytes,
            "entries":copy.entries, "matched":true, "removed":false
        }))
    }
}

impl DeploymentService {
    /// Inspect exactly one superseded operation. Neither a successful check
    /// nor the reported device number changes the recorded root.
    pub fn inspect_rehearsal(&self, id: &str) -> Result<Value> {
        let tools = super::super::apply::snapshot_tools()?;
        self.inspect_copy(id, &tools)
    }

    fn inspect_copy(&self, id: &str, tools: &SnapshotTools) -> Result<Value> {
        self.installation.current()?;
        let (history, ends) = self.claim_history()?;
        require(ends.is_none(), "DEPLOYMENT_CLAIM_HISTORY_INVALID")?;
        let selected = select(&history, id)?;
        let observation = tools
            .inspect_rehearsal(
                &selected.root.path,
                selected.observed,
                &[&self.installation.root, selected.witness],
                Instant::now() + Duration::from_secs(900),
            )
            .map_err(|error| {
                DeploymentError::snapshot("DEPLOYMENT_REHEARSAL_INSPECTION_FAILED", error)
            })?;
        let result = selected.report(&observation)?;
        self.installation.current()?;
        let (history, ends) = self.claim_history()?;
        require(
            ends.is_none() && select(&history, id)?.report(&observation)? == result,
            CHANGED,
        )?;
        Ok(result)
    }
}
