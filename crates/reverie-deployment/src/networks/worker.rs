//! A ready console can gain dedicated worker bridges as employees enter the
//! office. Verify both Docker endpoints before carrying a new bridge forward.
//!
//! A hire in progress is the one other form: the office makes a new
//! employee's bridge and joins it before the employee's first laptop exists
//! (apps/web/src/docker-office-network.ts). Such a bridge has the console as
//! its only member, carries exactly the employee label, and has the exact
//! first-laptop name. It is carried forward like any other, so an update in
//! that window neither refuses nor drops it.
use super::*;
use crate::installation::digest;
use reverie_core::ids::{NativeOperationId, ProfileEmployeeId};

const CHANGED: &str = "DEPLOYMENT_NETWORK_CHANGED";
const EMPLOYEE_LABEL: &str = "reverie.boxed.employee";

impl Topology {
    pub(crate) fn require_claim_successor(
        &self,
        current: &Self,
        source: &Value,
        engine: &Engine,
    ) -> Result<()> {
        self.require_successor(current, source, engine, false)
    }
    /// As `require_claim_successor`, for a return to the original office,
    /// which has run on: a frozen worker bridge it has left is accepted as gone,
    /// and a bridge it joined whose laptop is stopped (the office its only
    /// member) passes on the worker bridge name, label and alias alone.
    pub(crate) fn require_return_successor(
        &self,
        current: &Self,
        source: &Value,
        engine: &Engine,
    ) -> Result<()> {
        self.require_successor(current, source, engine, true)
    }
    fn require_successor(
        &self,
        current: &Self,
        source: &Value,
        engine: &Engine,
        returning: bool,
    ) -> Result<()> {
        let office = office_name(source)?;
        for endpoint in self.claim_additions(current, returning.then_some(office))? {
            let path = format!("/networks/{}", endpoint.network_id);
            let expected = configuration(
                current.configurations[&endpoint.network_id].clone(),
                endpoint,
            )?;
            let observed = engine.json("GET", &path, None)?;
            require(
                configuration(observed.clone(), endpoint)? == expected,
                CHANGED,
            )?;
            let bridge = WorkerBridge::observe(endpoint, &observed, source, returning)?;
            if let Some(worker) = &bridge.worker {
                bridge.require_worker(worker, &engine.container(worker.id)?)?;
            }
            // A worker can move while its container metadata is being read.
            let after = engine.json("GET", &path, None)?;
            require(
                WorkerBridge::observe(endpoint, &after, source, returning)? == bridge
                    && configuration(after, endpoint)? == expected,
                CHANGED,
            )?;
        }
        Ok(())
    }
}

#[derive(Debug, Eq, PartialEq)]
struct WorkerBridge<'a> {
    endpoint: &'a Endpoint,
    deployment: &'a str,
    employee: &'a str,
    /// None for the bridge of a hire in progress, whose laptop does not exist yet.
    worker: Option<Worker<'a>>,
}

#[derive(Debug, Eq, PartialEq)]
struct Worker<'a> {
    id: &'a str,
    name: &'a str,
}

impl<'a> WorkerBridge<'a> {
    /// With `laptop_may_be_stopped`, a bridge with the office as its only member
    /// need not be the bridge of a hire in progress.
    fn observe(
        endpoint: &'a Endpoint,
        network: &'a Value,
        source: &'a Value,
        laptop_may_be_stopped: bool,
    ) -> Result<Self> {
        let deployment = office_name(source)?;
        let employee = model::string(&network["Labels"], EMPLOYEE_LABEL)?;
        let id = model::string(source, "Id")?;
        model::cid(id)?;
        require(
            ProfileEmployeeId::parse(employee).is_ok()
                && network["Id"] == endpoint.network_id
                && network["Name"] == endpoint.name
                && endpoint.aliases == [deployment]
                && worker_bridge_name(&endpoint.name, employee),
            CHANGED,
        )?;
        let members = network["Containers"]
            .as_object()
            .ok_or_else(|| crate::DeploymentError::new(CHANGED))?;
        require(
            members.get(id).is_some_and(|row| row["Name"] == deployment),
            CHANGED,
        )?;
        let worker = match members.len() {
            1 => {
                require(
                    hire_bridge(network, &endpoint.name, employee)
                        || (laptop_may_be_stopped && only_employee_label(network)),
                    CHANGED,
                )?;
                None
            }
            2 => Some(Worker::member(members, id)?),
            _ => return Err(crate::DeploymentError::new(CHANGED)),
        };
        Ok(Self {
            endpoint,
            deployment,
            employee,
            worker,
        })
    }

    fn require_worker(&self, member: &Worker<'_>, worker: &Value) -> Result<()> {
        let labels = &worker["Config"]["Labels"];
        let box_id = model::cid(model::string(labels, "reverie.boxed.box")?)?;
        let operation = model::string(labels, "reverie.boxed.operation")?;
        require(NativeOperationId::parse(operation).is_ok(), CHANGED)?;
        // This is the boxed runtime's canonical destination name. The three
        // components are lowercase ASCII, with identical JSON encoding.
        let identity = serde_json::to_vec(&[box_id, "destination", operation])?;
        let expected_name = format!("reverie-boxed-{}", digest(&identity));
        let networks = worker["NetworkSettings"]["Networks"]
            .as_object()
            .ok_or_else(|| crate::DeploymentError::new(CHANGED))?;
        require(
            worker["Id"] == member.id
                && worker["Name"].as_str().and_then(|n| n.strip_prefix('/'))
                    == Some(expected_name.as_str())
                && member.name == expected_name
                && labels[EMPLOYEE_LABEL] == self.employee
                && labels["reverie.boxed.instance"] == self.deployment
                && worker["Config"]["Entrypoint"]
                    == json!(["/opt/reverie/perf/bin/reverie-worker-init"])
                && networks.len() == 1
                && networks
                    .get(&self.endpoint.name)
                    .is_some_and(|row| row["NetworkID"] == self.endpoint.network_id),
            CHANGED,
        )
    }
}

impl<'a> Worker<'a> {
    /// The one member of a two-member bridge that is not the console.
    fn member(members: &'a serde_json::Map<String, Value>, console: &str) -> Result<Self> {
        let (id, worker) = members
            .iter()
            .find(|(member, _)| *member != console)
            .ok_or_else(|| crate::DeploymentError::new(CHANGED))?;
        model::cid(id)?;
        Ok(Self {
            id,
            name: model::string(worker, "Name")?,
        })
    }
}

/// The employee label is the bridge's only label, as the office makes it.
fn only_employee_label(network: &Value) -> bool {
    network["Labels"]
        .as_object()
        .is_some_and(|labels| labels.len() == 1)
}

/// The bridge of a hire in progress, exactly as the office makes it: the
/// first-laptop name and the employee label as its only label.
fn hire_bridge(network: &Value, name: &str, employee: &str) -> bool {
    only_employee_label(network)
        && name == format!("reverie-boxed-api-{}", employee.replace('-', ""))
}

fn worker_bridge_name(name: &str, employee: &str) -> bool {
    let Some(suffix) = name.strip_prefix("reverie-boxed-api-") else {
        return false;
    };
    let prefix = &employee[..8];
    suffix == employee.replace('-', "")
        || suffix.strip_prefix(prefix).is_some_and(|value| {
            value == "-bootstrap"
                || value.strip_prefix("-move").is_some_and(|operation| {
                    operation.len() == 8
                        && operation
                            .bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                })
        })
}

/// The office's container name, without Docker's leading slash.
fn office_name(source: &Value) -> Result<&str> {
    model::string(source, "Name")?
        .strip_prefix('/')
        .ok_or_else(|| crate::DeploymentError::new(CHANGED))
}

impl Topology {
    /// A frozen worker bridge of `office`: an employee's bridge by its name,
    /// its employee label and the office's alias on it.
    pub(super) fn frozen_worker(&self, endpoint: &Endpoint, office: &str) -> bool {
        let Some(employee) =
            self.configurations[&endpoint.network_id]["Labels"][EMPLOYEE_LABEL].as_str()
        else {
            return false;
        };
        ProfileEmployeeId::parse(employee).is_ok()
            && endpoint.aliases == [office]
            && worker_bridge_name(&endpoint.name, employee)
    }
    /// The frozen selection without the worker bridges the office has left
    /// since, for a return to the original office: an office that runs on
    /// leaves the bridge of a laptop that is removed. Every other network is
    /// kept, to be checked exactly.
    pub(crate) fn without_departed_workers(&self, source: &Value) -> Result<Self> {
        self.validate()?;
        let office = office_name(source)?;
        let joined = endpoints(source)?;
        let mut next = self.clone();
        let (kept, departed): (Vec<_>, Vec<_>) =
            self.endpoints.iter().cloned().partition(|endpoint| {
                joined.iter().any(|current| current.name == endpoint.name)
                    || !self.frozen_worker(endpoint, office)
            });
        next.endpoints = kept;
        next.departed.extend(departed);
        let kept: BTreeSet<String> = next
            .endpoints
            .iter()
            .map(|endpoint| endpoint.network_id.clone())
            .collect();
        next.configurations.retain(|id, _| kept.contains(id));
        next.validate()?;
        Ok(next)
    }
}
