//! Owner decision, status and application of the employees' group CPU ceiling.
//!
//! Approving records the owner's value. Applying writes exactly the approved value through the
//! pool's fixed writer, and the status reports what a fresh pool observation shows. Nothing here
//! chooses a value.
use super::{
    Failure, SCOPE, Standing, box_identity,
    company::{Company, PoolPolicy},
    journal::{Decision, Journal},
    wire,
};
use reverie_contracts::js_json::{Object, Value};
use reverie_core::docker_owner_resources::{
    CpuCores, ObservedCeiling, ceiling_default, ceiling_state, cpu_max, observed_ceiling,
};
use std::path::Path;

const LEAF: &str = "docker-pool-cpu-ceiling.jsonl";
const CODE: &str = "DOCKER_POOL_CPU_CEILING";
const PURPOSE: &str = "reverie-boxed-pool-cpu-ceiling-v1";
const HELPER_REQUIRED: &str = "DOCKER_POOL_CPU_HELPER_REQUIRED";
/// Earlier approvals a pool observation may still legitimately show.
const REMEMBERED: usize = 8;

/// What a fresh native observation of the pool shows.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PoolCpuObservation {
    /// The kernel's `cpu.max` of the pool.
    pub cpu_max: String,
    /// How many CPUs the pool runs on.
    pub cpus: u32,
}

/// What the fixed writer did, as the kernel showed it afterwards.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PoolCpuWrite {
    Unchanged,
    Written,
}

impl PoolCpuWrite {
    fn as_str(self) -> &'static str {
        match self {
            Self::Unchanged => "unchanged",
            Self::Written => "written",
        }
    }
}

/// The pool controller of this box: the one place that observes the pool and reaches the fixed
/// `configure-pool-cpu-max` writer. A refusal it codes is reported under that code.
pub trait PoolCpu {
    /// A fresh native pool observation. Read-only.
    fn observe(&self, current: Standing<'_>) -> Result<PoolCpuObservation, Failure>;
    /// Whether this office can write a ceiling at all.
    fn can_write(&self) -> bool;
    /// Writes the ceiling (`None` removes it) to the pool and reads the kernel back. Every
    /// laptop keeps running.
    fn write(
        &self,
        pool: &PoolPolicy,
        cores: Option<CpuCores>,
        current: Standing<'_>,
    ) -> Result<PoolCpuWrite, Failure>;
}

/// An office with no pool controller: it observes nothing and cannot write, so a decision is
/// recorded and stays pending.
pub struct Unconnected;

impl PoolCpu for Unconnected {
    fn observe(&self, _: Standing<'_>) -> Result<PoolCpuObservation, Failure> {
        Err(Failure::Unconfirmed)
    }

    fn can_write(&self) -> bool {
        false
    }

    fn write(
        &self,
        _: &PoolPolicy,
        _: Option<CpuCores>,
        _: Standing<'_>,
    ) -> Result<PoolCpuWrite, Failure> {
        Err(Failure::code(HELPER_REQUIRED))
    }
}

/// One line of the journal: the owner's approval for every employee of one box together.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Approval {
    revision: String,
    owner: Option<String>,
    box_id: String,
    /// CPUs all employees may use together. `None` removes the ceiling.
    cpu_cores: Option<CpuCores>,
    /// CPUs in the approved pool CPU set when the owner decided.
    pool_cpus: CpuCores,
}

fn cores(value: &Value) -> Option<CpuCores> {
    CpuCores::new(wire::integer(value, 1..=4096)?)
}

fn cores_value(cores: CpuCores) -> Value {
    wire::number(cores.get())
}

impl Approval {
    fn checked(self) -> Option<Self> {
        let within = self.cpu_cores.is_none_or(|cores| cores <= self.pool_cpus);
        let valid = within
            && wire::valid_owner(self.owner.as_deref())
            && crate::uuid_wire::canonical_lower(&self.revision)
            && box_identity(&self.box_id);
        valid.then_some(self)
    }

    fn cpu_max(&self) -> String {
        cpu_max(self.cpu_cores)
    }

    fn view(&self) -> Value {
        wire::object([
            ("revision", wire::text(&self.revision)),
            ("cpuCores", wire::nullable(self.cpu_cores, cores_value)),
            ("cpuMax", wire::text(&self.cpu_max())),
        ])
    }
}

impl Decision for Approval {
    fn parse(value: &Value) -> Option<Self> {
        const KEYS: [&str; 8] = [
            "version", "purpose", "revision", "owner", "boxId", "scope", "cpuCores", "poolCpus",
        ];
        let object = wire::strict(value, &KEYS)?;
        wire::integer(object.get("version")?, 1..=1)?;
        wire::literal(object.get("purpose")?, PURPOSE)?;
        wire::literal(object.get("scope")?, SCOPE)?;
        Self {
            revision: wire::revision(object.get("revision")?)?,
            owner: wire::owner(object.get("owner")?)?,
            box_id: wire::digest(object.get("boxId")?)?,
            cpu_cores: wire::optional(object.get("cpuCores")?, cores)?,
            pool_cpus: cores(object.get("poolCpus")?)?,
        }
        .checked()
    }

    fn value(&self) -> Value {
        wire::object([
            ("version", wire::number(1)),
            ("purpose", wire::text(PURPOSE)),
            ("revision", wire::text(&self.revision)),
            ("owner", wire::nullable(self.owner.as_deref(), wire::text)),
            ("boxId", wire::text(&self.box_id)),
            ("scope", wire::text(SCOPE)),
            ("cpuCores", wire::nullable(self.cpu_cores, cores_value)),
            ("poolCpus", cores_value(self.pool_cpus)),
        ])
    }

    fn revision(&self) -> &str {
        &self.revision
    }

    fn box_id(&self) -> &str {
        &self.box_id
    }
}

/// The owner's request body.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CeilingInput {
    pub revision: String,
    /// The revision of the approval the owner saw.
    pub expected_revision: Option<String>,
    /// CPUs all employees may use together. `None` removes the ceiling.
    pub cpu_cores: Option<CpuCores>,
}

impl CeilingInput {
    /// The console's strict request schema.
    pub fn parse(body: &Value) -> Option<Self> {
        let object = wire::strict(body, &["revision", "expectedRevision", "scope", "cpuCores"])?;
        wire::literal(object.get("scope")?, SCOPE)?;
        Some(Self {
            revision: wire::revision(object.get("revision")?)?,
            expected_revision: wire::optional(object.get("expectedRevision")?, wire::revision)?,
            cpu_cores: wire::optional(object.get("cpuCores")?, cores)?,
        })
    }
}

/// What the office did when it put an approved ceiling back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reconciled {
    /// Nothing is approved, or this office cannot write.
    Skipped,
    /// The kernel already shows the approved ceiling.
    Applied,
    Written,
}

/// Kernel values of the current and recent earlier approvals, oldest first.
fn recent_cpu_max(entries: &[Approval]) -> Vec<String> {
    let mut values: Vec<String> = Vec::new();
    let recent = &entries[entries.len().saturating_sub(REMEMBERED)..];
    for entry in recent.iter().filter(|entry| entry.cpu_cores.is_some()) {
        let value = entry.cpu_max();
        if !values.contains(&value) {
            values.push(value);
        }
    }
    values
}

struct Effective {
    observed: ObservedCeiling,
    pool_cpus: u32,
}

fn effective_view(observed: &ObservedCeiling, pool_cpus: u32) -> Value {
    wire::object([
        ("cpuMax", wire::text(&observed.cpu_max)),
        (
            "cpuCores",
            wire::nullable(observed.cpu_cores, Value::Number),
        ),
        ("poolCpus", wire::number(pool_cpus)),
    ])
}

fn pool_size(pool: &PoolPolicy) -> Option<CpuCores> {
    CpuCores::new(u64::try_from(pool.allowed_cpus.len()).ok()?)
}

pub struct PoolCpuCeiling<'a> {
    root: &'a Path,
    box_id: &'a str,
    pool: &'a dyn PoolCpu,
    runtime: Standing<'a>,
}

impl<'a> PoolCpuCeiling<'a> {
    /// `root` is the directory of the company store, `runtime` whether the boxed runtime that
    /// named the box still holds. `None` unless `box_id` is a box identity.
    pub fn new(
        root: &'a Path,
        box_id: &'a str,
        pool: &'a dyn PoolCpu,
        runtime: Standing<'a>,
    ) -> Option<Self> {
        box_identity(box_id).then_some(Self {
            root,
            box_id,
            pool,
            runtime,
        })
    }

    fn journal(&self) -> Journal<'_> {
        Journal {
            root: self.root,
            leaf: LEAF,
            box_id: self.box_id,
            code: CODE,
        }
    }

    fn standing(&self, authority: Standing<'_>) -> Result<(), Failure> {
        (self.runtime)()?;
        authority()
    }

    /// The one pool policy the owner approved for the employees. `None` before any resource
    /// policy is approved.
    fn pool_policy(&self) -> Result<Option<PoolPolicy>, Failure> {
        let company = Company::read(self.root)?;
        let mut pools = company.laptops().map(|(_, policy)| &policy.pool);
        let Some(first) = pools.next() else {
            return Ok(None);
        };
        if pools.any(|pool| pool != first) {
            return Err(Failure::code("DOCKER_POOL_CPU_CEILING_POOL_POLICY_CHANGED"));
        }
        Ok(Some(first.clone()))
    }

    /// Kernel `cpu.max` values of the ceilings the owner approved, for every pool check of this
    /// box. An unreadable journal approves nothing, so a pool ceiling then reads as an
    /// unapproved change.
    pub fn accepted_cpu_max(&self) -> Vec<String> {
        self.journal()
            .entries()
            .map(|entries| recent_cpu_max(&entries))
            .unwrap_or_default()
    }

    fn observe(&self, current: Standing<'_>) -> Result<Effective, Failure> {
        let seen = self.pool.observe(current)?;
        Ok(Effective {
            observed: observed_ceiling(&seen.cpu_max).ok_or(Failure::Unconfirmed)?,
            pool_cpus: seen.cpus,
        })
    }

    pub fn status(&self, authority: Standing<'_>) -> Result<Value, Failure> {
        let current = || self.standing(authority);
        current()?;
        let entries: Vec<Approval> = self.journal().entries()?;
        let (pool, mut code) = match self.pool_policy() {
            Ok(pool) => (pool, None),
            Err(Failure::Refused(code)) => (None, Some(code)),
            Err(failure) => return Err(failure),
        };
        let effective = match self.observe(&current) {
            Ok(effective) => Some(effective),
            Err(failure) => {
                // Revoked authority is never reported as a failed native read.
                current()?;
                code.get_or_insert(match failure {
                    Failure::Refused(code) => code,
                    _ => "DOCKER_POOL_CPU_OBSERVATION_UNCONFIRMED".to_owned(),
                });
                None
            }
        };
        current()?;
        let report = Report {
            approved: entries.last(),
            earlier: recent_cpu_max(&entries),
            proposed: pool.as_ref().and_then(pool_size),
            effective,
            code,
        };
        Ok(report.view(self.box_id, self.pool.can_write()))
    }

    /// Durable owner decision. The caller has already proven a human owner.
    pub fn approve(
        &self,
        input: &CeilingInput,
        owner: Option<&str>,
        authority: Standing<'_>,
    ) -> Result<Value, Failure> {
        let current = || self.standing(authority);
        current()?;
        let pool_cpus = self
            .pool_policy()?
            .as_ref()
            .and_then(pool_size)
            .ok_or_else(|| Failure::code("DOCKER_POOL_CPU_CEILING_POOL_POLICY_REQUIRED"))?;
        if input.cpu_cores.is_some_and(|cores| cores > pool_cpus) {
            return Err(Failure::code("DOCKER_POOL_CPU_CEILING_EXCEEDS_POOL"));
        }
        let next = Approval {
            revision: input.revision.clone(),
            owner: owner.map(str::to_owned),
            box_id: self.box_id.to_owned(),
            cpu_cores: input.cpu_cores,
            pool_cpus,
        }
        .checked()
        .ok_or(Failure::Invalid)?;
        let saved = self
            .journal()
            .approve(&next, input.expected_revision.as_deref(), &current)?;
        current()?;
        Ok(wire::object([
            ("approved", saved.view()),
            ("state", wire::text("approval-saved")),
            ("enforcement", wire::text("not-observed")),
        ]))
    }

    /// Writes the approved ceiling to the pool. `current` is the caller's standing: the owner's
    /// request, or the runtime alone when the office puts an already approved ceiling back.
    fn write(&self, current: Standing<'_>) -> Result<Value, Failure> {
        current()?;
        let approved: Approval = self
            .journal()
            .entries()?
            .pop()
            .ok_or_else(|| Failure::code("DOCKER_POOL_CPU_CEILING_NOT_APPROVED"))?;
        let pool = self
            .pool_policy()?
            .ok_or_else(|| Failure::code("DOCKER_POOL_CPU_CEILING_POOL_POLICY_REQUIRED"))?;
        if !self.pool.can_write() {
            return Err(Failure::code(HELPER_REQUIRED));
        }
        let pool_cpus = pool_size(&pool).ok_or(Failure::Unconfirmed)?;
        if approved.cpu_cores.is_some_and(|cores| cores > pool_cpus) {
            return Err(Failure::code("DOCKER_POOL_CPU_CEILING_EXCEEDS_POOL"));
        }
        let result = self.pool.write(&pool, approved.cpu_cores, current)?;
        current()?;
        let observed = observed_ceiling(&approved.cpu_max()).ok_or(Failure::Unconfirmed)?;
        Ok(wire::object([
            ("result", wire::text(result.as_str())),
            ("approved", approved.view()),
            (
                "effective",
                effective_view(&observed, u32::from(pool_cpus.get())),
            ),
            ("state", wire::text("applied")),
            ("enforcement", wire::text("observed")),
        ]))
    }

    /// The owner applies the ceiling they approved. Every laptop keeps running.
    pub fn apply(&self, authority: Standing<'_>) -> Result<Value, Failure> {
        self.write(&|| self.standing(authority))
    }

    /// After the owner's decision is saved: apply it at once where this office can. A coded
    /// refusal leaves the decision saved and pending, with its code; an office that cannot write
    /// reports the saved decision alone.
    pub fn apply_saved(&self, saved: Value, authority: Standing<'_>) -> Result<Value, Failure> {
        if !self.pool.can_write() {
            return Ok(saved);
        }
        match self.apply(authority) {
            Err(Failure::Refused(code)) => {
                authority()?;
                let Value::Object(mut pending) = saved else {
                    return Err(Failure::Unconfirmed);
                };
                pending.set("state", wire::text("pending"));
                pending.set("code", wire::text(&code));
                Ok(Value::Object(pending))
            }
            outcome => outcome,
        }
    }

    /// The owner's whole decision request: the decision is saved either way, and where this
    /// office can write it, it is applied at once.
    pub fn decide(
        &self,
        input: &CeilingInput,
        owner: Option<&str>,
        authority: Standing<'_>,
    ) -> Result<Value, Failure> {
        let saved = self.approve(input, owner, authority)?;
        self.apply_saved(saved, authority)
    }

    /// The office puts the approved ceiling back when the kernel no longer shows it, for example
    /// after the host restarted and the pool was made again without one. It never chooses a
    /// value and does nothing without an approval or without a writer.
    pub fn reconcile(&self) -> Result<Reconciled, Failure> {
        let current = self.runtime;
        current()?;
        let approved: Option<Approval> = self.journal().entries()?.pop();
        let Some(approved) = approved.filter(|_| self.pool.can_write()) else {
            return Ok(Reconciled::Skipped);
        };
        if self.pool.observe(current)?.cpu_max == approved.cpu_max() {
            return Ok(Reconciled::Applied);
        }
        self.write(current)?;
        Ok(Reconciled::Written)
    }
}

/// What a status request found.
struct Report<'a> {
    approved: Option<&'a Approval>,
    earlier: Vec<String>,
    /// CPUs in the approved pool CPU set.
    proposed: Option<CpuCores>,
    effective: Option<Effective>,
    code: Option<String>,
}

impl Report<'_> {
    fn view(&self, box_id: &str, writable: bool) -> Value {
        let approved_max = self.approved.map(Approval::cpu_max);
        let effective_max = self
            .effective
            .as_ref()
            .map(|seen| seen.observed.cpu_max.as_str());
        let state = ceiling_state(approved_max.as_deref(), &self.earlier, effective_max);
        let actions: &[&str] = match (self.proposed, &approved_max) {
            (None, _) => &[],
            (Some(_), Some(approved)) if writable && effective_max != Some(approved) => {
                &["approve", "apply"]
            }
            (Some(_), _) => &["approve"],
        };
        let mut view = Object::default();
        view.set("boxId", wire::text(box_id));
        view.set("scope", wire::text(SCOPE));
        view.set("approved", wire::nullable(self.approved, Approval::view));
        view.set("proposed", wire::nullable(self.proposed, proposed_view));
        view.set(
            "effective",
            wire::nullable(self.effective.as_ref(), |seen| {
                effective_view(&seen.observed, seen.pool_cpus)
            }),
        );
        view.set("state", wire::text(state.as_str()));
        if let Some(code) = &self.code {
            view.set("code", wire::text(code));
        }
        let enforcement = if self.effective.is_some() {
            "observed"
        } else {
            "not-observed"
        };
        view.set("enforcement", wire::text(enforcement));
        view.set("writable", Value::Bool(writable));
        view.set("allowedActions", wire::texts(actions));
        Value::Object(view)
    }
}

/// Suggested value for the approved pool CPU set. Never applied by itself.
fn proposed_view(pool_cpus: CpuCores) -> Value {
    wire::object([
        ("cpuCores", cores_value(ceiling_default(pool_cpus))),
        ("poolCpus", cores_value(pool_cpus)),
    ])
}
