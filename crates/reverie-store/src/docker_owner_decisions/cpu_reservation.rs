//! Owner decision and read-only status for the CPUs kept free of every employee laptop.
//!
//! The reservation reaches a laptop only through the resource policy of a NEW laptop operation
//! (a new employee, a rebuilt laptop, a plan move), which reads this journal: the owner sees the
//! resulting policy digest before continuing, and the Engine readback confirms the container
//! cpuset. A laptop operation already on record keeps the CPU set its owner approved. Nothing
//! here writes a cgroup.
use super::{
    Failure, SCOPE, Standing, box_identity,
    company::{Company, Employee, LaptopPolicy},
    journal::{Decision, Journal},
    wire,
};
use reverie_contracts::js_json::{Object, Value};
use reverie_core::docker_owner_resources::{
    CpuList, CpuTopology, Reservation, ReservationRefusal, parse_kernel_cpu_list,
    reservation_default, reservation_refusal, reserved_cpus,
};
use std::{fs::File, io::Read, path::Path};

const LEAF: &str = "docker-cpu-reservation.jsonl";
const CODE: &str = "DOCKER_CPU_RESERVATION";
const PURPOSE: &str = "reverie-boxed-cpu-reservation-v1";
const LEAVES_NO_CPU: &str = "DOCKER_CPU_RESERVATION_LEAVES_NO_CPU";
const TOPOLOGY_UNKNOWN: &str = "DOCKER_CPU_TOPOLOGY_UNKNOWN";
/// Where the kernel publishes the host CPU topology the office container sees.
pub const HOST_CPU_ROOT: &str = "/sys/devices/system/cpu";
const TOPOLOGY_TEXT: usize = 4097;

fn kernel_list(path: &Path) -> Option<CpuList> {
    let mut text = String::new();
    File::open(path)
        .ok()?
        .take(4 * TOPOLOGY_TEXT as u64)
        .read_to_string(&mut text)
        .ok()?;
    let end = text
        .char_indices()
        .nth(TOPOLOGY_TEXT)
        .map_or(text.len(), |(index, _)| index);
    parse_kernel_cpu_list(&text[..end])
}

/// A fresh read of the host CPU topology under `root`, or `None` when it cannot be read.
pub fn read_host_cpu_topology(root: &Path) -> Option<CpuTopology> {
    Some(CpuTopology {
        online: kernel_list(&root.join("online"))?,
        first_core: kernel_list(&root.join("cpu0/topology/thread_siblings_list"))?,
    })
}

/// One line of the journal: the CPUs no laptop of the box may run on.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Approval {
    revision: String,
    owner: Option<String>,
    box_id: String,
    /// Empty means the owner reserves none.
    reserved_cpus: CpuList,
    /// Host CPUs online when the owner decided, for the record.
    online_cpus: CpuList,
}

impl Approval {
    fn checked(self) -> Option<Self> {
        let online = self.online_cpus.as_slice();
        let reserved = self.reserved_cpus.as_slice();
        let valid = !online.is_empty()
            && reserved.iter().all(|cpu| online.contains(cpu))
            && online.iter().any(|cpu| !reserved.contains(cpu))
            && wire::valid_owner(self.owner.as_deref())
            && crate::uuid_wire::canonical_lower(&self.revision)
            && box_identity(&self.box_id);
        valid.then_some(self)
    }

    fn view(&self) -> Value {
        wire::object([
            ("revision", wire::text(&self.revision)),
            ("reservedCpus", wire::cpus(self.reserved_cpus.as_slice())),
        ])
    }
}

impl Decision for Approval {
    fn parse(value: &Value) -> Option<Self> {
        const KEYS: [&str; 8] = [
            "version",
            "purpose",
            "revision",
            "owner",
            "boxId",
            "scope",
            "reservedCpus",
            "onlineCpus",
        ];
        let object = wire::strict(value, &KEYS)?;
        wire::integer(object.get("version")?, 1..=1)?;
        wire::literal(object.get("purpose")?, PURPOSE)?;
        wire::literal(object.get("scope")?, SCOPE)?;
        Self {
            revision: wire::revision(object.get("revision")?)?,
            owner: wire::owner(object.get("owner")?)?,
            box_id: wire::digest(object.get("boxId")?)?,
            reserved_cpus: wire::cpu_list(object.get("reservedCpus")?)?,
            online_cpus: wire::cpu_list(object.get("onlineCpus")?)?,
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
            ("reservedCpus", wire::cpus(self.reserved_cpus.as_slice())),
            ("onlineCpus", wire::cpus(self.online_cpus.as_slice())),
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
pub struct ReservationInput {
    pub revision: String,
    /// The revision of the decision the owner saw.
    pub expected_revision: Option<String>,
    pub reserved_cpus: CpuList,
}

impl ReservationInput {
    /// The console's strict request schema.
    pub fn parse(body: &Value) -> Option<Self> {
        const KEYS: [&str; 4] = ["revision", "expectedRevision", "scope", "reservedCpus"];
        let object = wire::strict(body, &KEYS)?;
        wire::literal(object.get("scope")?, SCOPE)?;
        Some(Self {
            revision: wire::revision(object.get("revision")?)?,
            expected_revision: wire::optional(object.get("expectedRevision")?, wire::revision)?,
            reserved_cpus: wire::cpu_list(object.get("reservedCpus")?)?,
        })
    }
}

/// The reservation in force and every CPU a reservation ever held back.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InForce {
    pub reserved_cpus: Vec<u16>,
    /// Whether the owner decided, or the topology default applies.
    pub by_owner: bool,
    /// Union of the topology default and every decision on record. Only these CPUs can be given
    /// back to a laptop when a reservation shrinks.
    pub ever_reserved: Vec<u16>,
}

impl InForce {
    fn reservation(&self) -> Reservation<'_> {
        Reservation {
            reserved: &self.reserved_cpus,
            ever_reserved: &self.ever_reserved,
        }
    }

    fn source(&self) -> &'static str {
        if self.by_owner { "owner" } else { "default" }
    }
}

fn union(mut values: Vec<u16>, more: &[u16]) -> Vec<u16> {
    values.extend_from_slice(more);
    values.sort_unstable();
    values.dedup();
    values
}

fn in_force(entries: &[Approval], topology: Option<&CpuTopology>) -> InForce {
    let fallback = topology.map(reservation_default).unwrap_or_default();
    let ever_reserved = entries
        .iter()
        .fold(fallback.as_slice().to_vec(), |all, entry| {
            union(all, entry.reserved_cpus.as_slice())
        });
    let approved = entries.last().map(|entry| entry.reserved_cpus.as_slice());
    InForce {
        reserved_cpus: approved.unwrap_or(fallback.as_slice()).to_vec(),
        by_owner: approved.is_some(),
        ever_reserved,
    }
}

fn next_cpus(policy: &LaptopPolicy, reservation: Reservation<'_>) -> Option<CpuList> {
    reserved_cpus(&policy.allowed_cpus, &policy.pool.allowed_cpus, reservation)
}

/// What one employee's laptop needs for the reservation to reach it.
fn employee_view(
    company: &Company,
    employee: &Employee,
    policy: &LaptopPolicy,
    reservation: Reservation<'_>,
) -> Value {
    let operation = company.operation_cpus(&employee.id);
    let next = next_cpus(policy, reservation);
    let state = match (&next, operation) {
        // The reservation cannot be applied to this employee's policy.
        (None, _) => "refused",
        // No laptop operation is on record; the next start takes the new CPU set.
        (Some(_), None) => "next-start",
        // The laptop on record already runs on the CPU set a new operation would get.
        (Some(next), Some(operation)) if next == operation => "applied",
        // The laptop on record keeps its approved CPU set until it is rebuilt.
        (Some(_), Some(_)) => "rebuild-required",
    };
    let cpus = |list: &CpuList| wire::cpus(list.as_slice());
    let mut view = Object::default();
    view.set("employeeId", wire::text(&employee.id));
    view.set("name", wire::text(&employee.name));
    view.set("operationCpus", wire::nullable(operation, cpus));
    view.set("nextCpus", wire::nullable(next.as_ref(), cpus));
    view.set("state", wire::text(state));
    if next.is_none() {
        view.set("code", wire::text(LEAVES_NO_CPU));
    }
    Value::Object(view)
}

/// The shared pool CPU set from the approved employee policies. `None` before any is approved.
fn pool_cpus(company: &Company) -> Result<Option<&CpuList>, Failure> {
    let mut pools = company
        .laptops()
        .map(|(_, policy)| &policy.pool.allowed_cpus);
    let Some(first) = pools.next() else {
        return Ok(None);
    };
    if pools.any(|pool| pool != first) {
        return Err(Failure::code("DOCKER_CPU_RESERVATION_POOL_POLICY_CHANGED"));
    }
    Ok(Some(first))
}

pub struct CpuReservation<'a> {
    root: &'a Path,
    box_id: &'a str,
    runtime: Standing<'a>,
    topology: &'a dyn Fn() -> Option<CpuTopology>,
}

impl<'a> CpuReservation<'a> {
    /// `root` is the directory of the company store, `runtime` whether the boxed runtime that
    /// named the box still holds, `topology` a fresh read of the host CPUs. `None` unless
    /// `box_id` is a box identity.
    pub fn new(
        root: &'a Path,
        box_id: &'a str,
        runtime: Standing<'a>,
        topology: &'a dyn Fn() -> Option<CpuTopology>,
    ) -> Option<Self> {
        box_identity(box_id).then_some(Self {
            root,
            box_id,
            runtime,
            topology,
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

    /// The reservation in force. An unreadable journal refuses; it never silently falls back to
    /// the default.
    pub fn in_force(&self) -> Result<InForce, Failure> {
        let entries: Vec<Approval> = self.journal().entries()?;
        Ok(in_force(&entries, (self.topology)().as_ref()))
    }

    pub fn status(&self, authority: Standing<'_>) -> Result<Value, Failure> {
        self.standing(authority)?;
        let topology = (self.topology)();
        let entries: Vec<Approval> = self.journal().entries()?;
        let reservation = in_force(&entries, topology.as_ref());
        let company = Company::read(self.root)?;
        let mut code = topology.is_none().then(|| TOPOLOGY_UNKNOWN.to_owned());
        let pool = match pool_cpus(&company) {
            Ok(pool) => pool,
            Err(Failure::Refused(refusal)) => {
                code.get_or_insert(refusal);
                None
            }
            Err(failure) => return Err(failure),
        };
        let employees = company
            .laptops()
            .map(|(employee, policy)| {
                employee_view(&company, employee, policy, reservation.reservation())
            })
            .collect();
        self.standing(authority)?;
        let cpus = |list: &CpuList| wire::cpus(list.as_slice());
        let default = topology.as_ref().map(reservation_default);
        let mut view = Object::default();
        view.set("boxId", wire::text(self.box_id));
        view.set("scope", wire::text(SCOPE));
        view.set("topology", wire::nullable(topology.as_ref(), topology_view));
        view.set("defaultReservedCpus", cpus(&default.unwrap_or_default()));
        view.set("approved", wire::nullable(entries.last(), Approval::view));
        view.set("reservedCpus", wire::cpus(&reservation.reserved_cpus));
        view.set("source", wire::text(reservation.source()));
        view.set("poolCpus", wire::nullable(pool, cpus));
        view.set("employees", Value::Array(employees));
        if let Some(code) = &code {
            view.set("code", wire::text(code));
        }
        let actions: &[&str] = if topology.is_some() {
            &["approve"]
        } else {
            &[]
        };
        view.set("allowedActions", wire::texts(actions));
        Ok(Value::Object(view))
    }

    /// Durable owner decision. The caller has already proven a human owner.
    pub fn approve(
        &self,
        input: &ReservationInput,
        owner: Option<&str>,
        authority: Standing<'_>,
    ) -> Result<Value, Failure> {
        let current = || self.standing(authority);
        current()?;
        let topology = (self.topology)().ok_or_else(|| Failure::code(TOPOLOGY_UNKNOWN))?;
        let reserved = input.reserved_cpus.as_slice();
        match reservation_refusal(reserved, &topology) {
            Some(ReservationRefusal::CpuOffline) => {
                return Err(Failure::code("DOCKER_CPU_RESERVATION_CPU_OFFLINE"));
            }
            Some(ReservationRefusal::LeavesNoCpu) => return Err(Failure::code(LEAVES_NO_CPU)),
            None => {}
        }
        let next = Approval {
            revision: input.revision.clone(),
            owner: owner.map(str::to_owned),
            box_id: self.box_id.to_owned(),
            reserved_cpus: input.reserved_cpus.clone(),
            online_cpus: topology.online.clone(),
        }
        .checked()
        .ok_or(Failure::Invalid)?;
        // Every employee must keep at least one CPU under the new decision.
        let entries: Vec<Approval> = self.journal().entries()?;
        let ever_reserved = union(in_force(&entries, Some(&topology)).ever_reserved, reserved);
        let reservation = Reservation {
            reserved,
            ever_reserved: &ever_reserved,
        };
        let company = Company::read(self.root)?;
        if company
            .laptops()
            .any(|(_, policy)| next_cpus(policy, reservation).is_none())
        {
            return Err(Failure::code(LEAVES_NO_CPU));
        }
        let saved = self
            .journal()
            .approve(&next, input.expected_revision.as_deref(), &current)?;
        current()?;
        Ok(wire::object([
            ("approved", saved.view()),
            ("state", wire::text("approval-saved")),
            ("appliesTo", wire::text("new-laptop-operations")),
        ]))
    }
}

fn topology_view(topology: &CpuTopology) -> Value {
    wire::object([
        ("onlineCpus", wire::cpus(topology.online.as_slice())),
        ("firstCoreCpus", wire::cpus(topology.first_core.as_slice())),
    ])
}
