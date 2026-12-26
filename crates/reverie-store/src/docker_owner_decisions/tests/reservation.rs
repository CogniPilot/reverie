//! The console's `docker-cpu-reservation` cases for the decision, its status and the topology.
use super::super::{CpuReservation, InForce, ReservationInput, read_host_cpu_topology};
use super::*;
use reverie_core::docker_owner_resources::{CpuList, CpuTopology};

const LEAF: &str = "docker-cpu-reservation.jsonl";

fn list(values: &[u16]) -> CpuList {
    CpuList::new(values.to_vec()).unwrap()
}

/// A 16-core, 32-thread host whose first core is CPUs 0 and 16.
fn host() -> Option<CpuTopology> {
    Some(CpuTopology {
        online: list(&all()),
        first_core: list(&[0, 16]),
    })
}

fn unreadable() -> Option<CpuTopology> {
    None
}

/// Every CPU of the host but its first core.
fn laptops() -> Vec<u16> {
    all()
        .into_iter()
        .filter(|cpu| *cpu != 0 && *cpu != 16)
        .collect()
}

fn reservation(tree: &Tree) -> CpuReservation<'_> {
    CpuReservation::new(&tree.0, BOX, &held, &host).unwrap()
}

fn request(revision: &str, expected: Option<&str>, reserved: &[u16]) -> ReservationInput {
    ReservationInput::parse(&body(json!({
        "revision": revision, "expectedRevision": expected, "scope": "all-employees",
        "reservedCpus": reserved
    })))
    .unwrap()
}

fn in_force(reserved: &[u16], by_owner: bool, ever_reserved: &[u16]) -> Result<InForce, Failure> {
    Ok(InForce {
        reserved_cpus: reserved.to_vec(),
        by_owner,
        ever_reserved: ever_reserved.to_vec(),
    })
}

fn states(status: &Value) -> Vec<(String, serde_json::Value)> {
    read(status)["employees"]
        .as_array()
        .unwrap()
        .iter()
        .map(|employee| {
            let state = employee["state"].as_str().unwrap().to_owned();
            (state, employee["nextCpus"].clone())
        })
        .collect()
}

#[test]
fn applies_the_topology_default_until_the_owner_decides_and_reports_what_each_laptop_needs() {
    let tree = Tree::new();
    let policies = [
        policy(&all(), &all()),
        policy(&all(), &all()),
        policy(&laptops(), &all()),
        json!(null),
    ];
    let (every, narrowed) = (all(), laptops());
    tree.company(
        &policies,
        &[(0, every.as_slice()), (2, narrowed.as_slice())],
    );
    let service = reservation(&tree);
    assert_eq!(service.in_force(), in_force(&[0, 16], false, &[0, 16]));
    let status = service.status(&held).unwrap();
    let seen = read(&status);
    assert_eq!(seen["boxId"], BOX);
    assert_eq!(
        seen["topology"],
        json!({"onlineCpus": all(), "firstCoreCpus": [0, 16]})
    );
    assert_eq!(seen["defaultReservedCpus"], json!([0, 16]));
    assert_eq!(seen["approved"], json!(null));
    assert_eq!(
        (&seen["reservedCpus"], &seen["source"]),
        (&json!([0, 16]), &json!("default"))
    );
    assert_eq!(seen["poolCpus"], json!(all()));
    assert_eq!(seen["allowedActions"], json!(["approve"]));
    let next = json!(laptops());
    assert_eq!(
        states(&status),
        [
            ("rebuild-required".to_owned(), next.clone()),
            ("next-start".to_owned(), next.clone()),
            ("applied".to_owned(), next),
        ]
    );
    assert_eq!(seen["employees"][0]["operationCpus"], json!(all()));
    // Reading approves nothing.
    assert!(!tree.path(LEAF).exists());
    let saved = service
        .approve(&request(FIRST, None, &[]), None, &held)
        .unwrap();
    assert_eq!(
        text(&saved),
        format!(
            r#"{{"approved":{{"revision":"{FIRST}","reservedCpus":[]}},"state":"approval-saved","appliesTo":"new-laptop-operations"}}"#
        )
    );
    assert_eq!(service.in_force(), in_force(&[], true, &[0, 16]));
    let after: Vec<String> = states(&service.status(&held).unwrap())
        .into_iter()
        .map(|(state, _)| state)
        .collect();
    assert_eq!(after, ["applied", "next-start", "rebuild-required"]);
}

#[test]
fn shows_the_default_and_records_an_owner_decision_in_the_console_format() {
    let tree = Tree::with(&[policy(&all(), &all())]);
    let service = reservation(&tree);
    let cpus = json!(all()).to_string();
    let next = json!(laptops()).to_string();
    let id = employee(0);
    assert_eq!(
        text(&service.status(&held).unwrap()),
        format!(
            r#"{{"boxId":"{BOX}","scope":"all-employees","topology":{{"onlineCpus":{cpus},"firstCoreCpus":[0,16]}},"defaultReservedCpus":[0,16],"approved":null,"reservedCpus":[0,16],"source":"default","poolCpus":{cpus},"employees":[{{"employeeId":"{id}","name":"Employee 0","operationCpus":null,"nextCpus":{next},"state":"next-start"}}],"allowedActions":["approve"]}}"#
        )
    );
    service
        .approve(&request(FIRST, None, &[0, 1, 16, 17]), None, &held)
        .unwrap();
    assert_eq!(
        tree.text(LEAF),
        format!(
            r#"{{"version":1,"purpose":"reverie-boxed-cpu-reservation-v1","revision":"{FIRST}","owner":null,"boxId":"{BOX}","scope":"all-employees","reservedCpus":[0,1,16,17],"onlineCpus":{cpus}}}"#
        ) + "\n"
    );
    assert_eq!(tree.mode(LEAF), 0o600);
    let seen = read(&service.status(&held).unwrap());
    assert_eq!(
        seen["approved"],
        json!({"revision": FIRST, "reservedCpus": [0, 1, 16, 17]})
    );
    assert_eq!(
        (&seen["reservedCpus"], &seen["source"]),
        (&json!([0, 1, 16, 17]), &json!("owner"))
    );
    assert_eq!(
        service.approve(&request(SECOND, None, &[0]), None, &held),
        Err(refused("DOCKER_CPU_RESERVATION_CHANGED"))
    );
    // Another box of the same data directory has decided nothing.
    let other = CpuReservation::new(&tree.0, OTHER_BOX, &held, &host).unwrap();
    assert_eq!(other.in_force(), in_force(&[0, 16], false, &[0, 16]));
}

#[test]
fn refuses_offline_all_cpu_emptying_and_stale_decisions_without_writing() {
    // This employee was deliberately given CPUs 3 and 4 only.
    let tree = Tree::with(&[policy(&[3, 4], &all())]);
    let service = reservation(&tree);
    let approve = |reserved: &[u16], revision, expected| {
        service
            .approve(&request(revision, expected, reserved), None, &held)
            .map(|_| ())
    };
    assert_eq!(
        approve(&[40], FIRST, None),
        Err(refused("DOCKER_CPU_RESERVATION_CPU_OFFLINE"))
    );
    let none_left = Err(refused("DOCKER_CPU_RESERVATION_LEAVES_NO_CPU"));
    assert_eq!(approve(&all(), FIRST, None), none_left);
    assert_eq!(approve(&[3, 4], FIRST, None), none_left);
    assert!(!tree.path(LEAF).exists());
    assert_eq!(approve(&[0], FIRST, None), Ok(()));
    assert_eq!(
        approve(&[1], SECOND, None),
        Err(refused("DOCKER_CPU_RESERVATION_CHANGED"))
    );
    assert_eq!(approve(&[1], SECOND, Some(FIRST)), Ok(()));
    assert_eq!(service.in_force(), in_force(&[1], true, &[0, 1, 16]));
    // A reservation that takes every CPU of one laptop is reported for that laptop alone.
    tree.company(&[policy(&[1], &all()), policy(&[1, 2], &all())], &[]);
    let seen = read(&service.status(&held).unwrap());
    assert_eq!(
        seen["employees"][0],
        json!({
            "employeeId": employee(0), "name": "Employee 0", "operationCpus": null,
            "nextCpus": null, "state": "refused", "code": "DOCKER_CPU_RESERVATION_LEAVES_NO_CPU"
        })
    );
    assert_eq!(seen["employees"][1]["nextCpus"], json!([2]));
}

#[test]
fn refuses_to_guess_without_a_readable_topology_and_never_reads_an_ended_standing() {
    let tree = Tree::with(&[policy(&all(), &all())]);
    let service = CpuReservation::new(&tree.0, BOX, &held, &unreadable).unwrap();
    assert_eq!(service.in_force(), in_force(&[], false, &[]));
    let seen = read(&service.status(&held).unwrap());
    assert_eq!(seen["topology"], json!(null));
    assert_eq!(seen["defaultReservedCpus"], json!([]));
    assert_eq!(seen["code"], "DOCKER_CPU_TOPOLOGY_UNKNOWN");
    assert_eq!(seen["allowedActions"], json!([]));
    assert_eq!(
        service.approve(&request(FIRST, None, &[0]), None, &held),
        Err(refused("DOCKER_CPU_TOPOLOGY_UNKNOWN"))
    );
    assert_eq!(service.status(&revoked), Err(Failure::Forbidden));
    let known = reservation(&tree);
    assert_eq!(
        known.approve(&request(FIRST, None, &[0]), None, &revoked),
        Err(Failure::Forbidden)
    );
    let changed = || Err(refused(RUNTIME_CHANGED));
    let stale = CpuReservation::new(&tree.0, BOX, &changed, &host).unwrap();
    assert_eq!(stale.status(&held), Err(refused(RUNTIME_CHANGED)));
    assert_eq!(
        stale.approve(&request(FIRST, None, &[0]), None, &held),
        Err(refused(RUNTIME_CHANGED))
    );
    assert!(!tree.path(LEAF).exists());
    assert!(CpuReservation::new(&tree.0, "not-a-box", &held, &host).is_none());
}

#[test]
fn reports_employees_that_disagree_about_the_pool_and_an_unreadable_journal() {
    let tree = Tree::with(&[policy(&all(), &all()), policy(&[0, 1], &[0, 1, 2, 3])]);
    let service = reservation(&tree);
    let seen = read(&service.status(&held).unwrap());
    assert_eq!(seen["poolCpus"], json!(null));
    assert_eq!(seen["code"], "DOCKER_CPU_RESERVATION_POOL_POLICY_CHANGED");
    assert_eq!(seen["allowedActions"], json!(["approve"]));
    // An unreadable journal refuses; it never silently falls back to the default.
    tree.write(LEAF, "{}\n", 0o600);
    assert_eq!(service.in_force(), Err(Failure::Invalid));
    assert_eq!(service.status(&held), Err(Failure::Invalid));
    tree.write(LEAF, "{}\n", 0o644);
    let unconfirmed = refused("DOCKER_CPU_RESERVATION_JOURNAL_UNCONFIRMED");
    assert_eq!(service.in_force(), Err(unconfirmed.clone()));
    assert_eq!(
        service.approve(&request(FIRST, None, &[0]), None, &held),
        Err(unconfirmed)
    );
    // A record whose reservation is not within its own online CPUs is no decision.
    let line = format!(
        r#"{{"version":1,"purpose":"reverie-boxed-cpu-reservation-v1","revision":"{FIRST}","owner":null,"boxId":"{BOX}","scope":"all-employees","reservedCpus":[0,1],"onlineCpus":[0,1]}}"#
    );
    tree.write(LEAF, &(line + "\n"), 0o600);
    assert_eq!(service.in_force(), Err(Failure::Invalid));
}

#[test]
fn accepts_only_well_formed_input() {
    let valid = json!({
        "revision": FIRST, "expectedRevision": null, "scope": "all-employees",
        "reservedCpus": [0, 16]
    });
    let with = |key: &str, value: serde_json::Value| {
        let mut changed = valid.clone();
        changed[key] = value;
        changed
    };
    for refused in [
        json!({}),
        with("reservedCpus", json!([16, 0])),
        with("reservedCpus", json!([0, 0])),
        with("reservedCpus", json!([4096])),
        with("reservedCpus", json!([0.5])),
        with("reservedCpus", json!("0,16")),
        with("reservedCpus", json!((0..257).collect::<Vec<u16>>())),
        with("x", json!(1)),
        with("scope", json!("one-employee")),
        with("revision", json!("not-a-revision")),
        json!({"revision": FIRST, "scope": "all-employees", "reservedCpus": [0]}),
    ] {
        assert_eq!(
            ReservationInput::parse(&body(refused.clone())),
            None,
            "{refused}"
        );
    }
    let parsed = ReservationInput::parse(&body(valid)).unwrap();
    assert_eq!(parsed.reserved_cpus, list(&[0, 16]));
    assert_eq!(parsed.expected_revision, None);
    assert!(
        ReservationInput::parse(&body(with_expected(SECOND)))
            .is_some_and(|input| input.expected_revision.as_deref() == Some(SECOND))
    );
}

fn with_expected(expected: &str) -> serde_json::Value {
    json!({
        "revision": FIRST, "expectedRevision": expected, "scope": "all-employees",
        "reservedCpus": []
    })
}

#[test]
fn reads_the_host_topology_from_the_kernel_files() {
    let tree = Tree::new();
    fs::create_dir_all(tree.path("cpu0/topology")).unwrap();
    assert_eq!(read_host_cpu_topology(&tree.0), None);
    tree.write("online", "0-31\n", 0o644);
    assert_eq!(read_host_cpu_topology(&tree.0), None);
    tree.write("cpu0/topology/thread_siblings_list", "0,16\n", 0o644);
    assert_eq!(read_host_cpu_topology(&tree.0), host());
    tree.write("online", "0-31,x\n", 0o644);
    assert_eq!(read_host_cpu_topology(&tree.0), None);
    // The console reads the first 4097 characters of a kernel file and no more.
    tree.write("online", &format!("0-31{}", "\n".repeat(5000)), 0o644);
    assert_eq!(read_host_cpu_topology(&tree.0), host());
    tree.write("online", &format!("{}0-31\n", " ".repeat(4097)), 0o644);
    assert_eq!(read_host_cpu_topology(&tree.0), None);
}
