//! What the committed company record says about the employees' approved Docker resource
//! policies. Read-only: nothing here changes a policy or a laptop operation.
use super::Failure;
use crate::owner_account::office_identity::read_company;
use reverie_core::docker_owner_resources::CpuList;
use serde::Deserialize;
use std::path::Path;

const MIN_MEMORY: u64 = 512 * 1024 * 1024;
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
const MAX_PIDS: u64 = 1_048_576;
const MAX_WEIGHT: u64 = 10_000;

/// The one pool every laptop of a box shares, as the owner approved it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PoolPolicy {
    pub memory_max_bytes: u64,
    pub swap_max_bytes: u64,
    pub pids_max: u64,
    pub cpu_weight: u64,
    pub allowed_cpus: CpuList,
}

/// The parts of an employee's approved resource policy the owner's CPU decisions read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct LaptopPolicy {
    pub(super) allowed_cpus: CpuList,
    pub(super) pool: PoolPolicy,
}

pub(super) struct Employee {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) policy: Option<LaptopPolicy>,
}

pub(super) struct Company {
    pub(super) employees: Vec<Employee>,
    /// The CPU set of each laptop operation on record, by employee.
    operations: Vec<(String, CpuList)>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PoolWire {
    memory_max_bytes: u64,
    swap_max_bytes: u64,
    pids_max: u64,
    cpu_weight: u64,
    allowed_cpus: Vec<u16>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PolicyWire {
    memory_max_bytes: u64,
    memory_high_bytes: Option<u64>,
    swap_max_bytes: u64,
    pids_max: u64,
    cpu_weight: u64,
    allowed_cpus: Vec<u16>,
    pool: PoolWire,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EmployeeWire {
    id: String,
    #[serde(default)]
    name: String,
    docker_resource_policy: Option<PolicyWire>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OperationPolicyWire {
    allowed_cpus: Vec<u16>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OperationWire {
    employee_id: String,
    policy: OperationPolicyWire,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CompanyWire {
    #[serde(default)]
    employees: Vec<EmployeeWire>,
    #[serde(default)]
    docker_employee_continuations: Vec<OperationWire>,
}

fn laptop_cpus(values: Vec<u16>) -> Option<CpuList> {
    CpuList::new(values).filter(|cpus| !cpus.is_empty())
}

fn limits(memory: u64, swap: u64, pids: u64, weight: u64) -> bool {
    (MIN_MEMORY..=MAX_SAFE_INTEGER).contains(&memory)
        && swap <= MAX_SAFE_INTEGER
        && (1..=MAX_PIDS).contains(&pids)
        && (1..=MAX_WEIGHT).contains(&weight)
}

impl PoolWire {
    fn checked(self) -> Option<PoolPolicy> {
        let valid = limits(
            self.memory_max_bytes,
            self.swap_max_bytes,
            self.pids_max,
            self.cpu_weight,
        );
        valid.then_some(PoolPolicy {
            memory_max_bytes: self.memory_max_bytes,
            swap_max_bytes: self.swap_max_bytes,
            pids_max: self.pids_max,
            cpu_weight: self.cpu_weight,
            allowed_cpus: laptop_cpus(self.allowed_cpus)?,
        })
    }
}

impl PolicyWire {
    /// The console's schema for an employee resource policy.
    fn checked(self) -> Option<LaptopPolicy> {
        let own = limits(
            self.memory_max_bytes,
            self.swap_max_bytes,
            self.pids_max,
            self.cpu_weight,
        );
        let soft = self
            .memory_high_bytes
            .is_none_or(|high| (1..=self.memory_max_bytes).contains(&high));
        let allowed_cpus = laptop_cpus(self.allowed_cpus)?;
        let within = self.memory_max_bytes <= self.pool.memory_max_bytes
            && self.swap_max_bytes <= self.pool.swap_max_bytes
            && self.pids_max <= self.pool.pids_max;
        let pool = self.pool.checked()?;
        let inside = allowed_cpus
            .as_slice()
            .iter()
            .all(|cpu| pool.allowed_cpus.contains(*cpu));
        (own && soft && within && inside).then_some(LaptopPolicy { allowed_cpus, pool })
    }
}

impl Company {
    /// The committed company record. One the console's schema refuses is not read at all.
    pub(super) fn read(root: &Path) -> Result<Self, Failure> {
        let wire: CompanyWire = read_company(root)
            .map_err(|_| Failure::Unconfirmed)?
            .unwrap_or_default();
        Self::checked(wire).ok_or(Failure::Unconfirmed)
    }

    fn checked(wire: CompanyWire) -> Option<Self> {
        let mut employees = Vec::with_capacity(wire.employees.len());
        for employee in wire.employees {
            let policy = match employee.docker_resource_policy {
                Some(policy) => Some(policy.checked()?),
                None => None,
            };
            employees.push(Employee {
                id: employee.id,
                name: employee.name,
                policy,
            });
        }
        let operations = wire
            .docker_employee_continuations
            .into_iter()
            .map(|row| Some((row.employee_id, laptop_cpus(row.policy.allowed_cpus)?)))
            .collect::<Option<_>>()?;
        Some(Self {
            employees,
            operations,
        })
    }

    /// Every employee with an approved resource policy, and that policy.
    pub(super) fn laptops(&self) -> impl Iterator<Item = (&Employee, &LaptopPolicy)> {
        self.employees
            .iter()
            .filter_map(|employee| Some((employee, employee.policy.as_ref()?)))
    }

    /// The CPU set of the laptop operation on record for this employee.
    pub(super) fn operation_cpus(&self, employee: &str) -> Option<&CpuList> {
        self.operations
            .iter()
            .find(|(id, _)| id == employee)
            .map(|(_, cpus)| cpus)
    }
}
