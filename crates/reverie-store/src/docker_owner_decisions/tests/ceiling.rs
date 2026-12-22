//! The console's `docker-pool-cpu-ceiling` cases for the owner API and for applying a ceiling.
use super::super::{CeilingInput, PoolCpuCeiling, Reconciled, Unconnected};
use super::*;

const LEAF: &str = "docker-pool-cpu-ceiling.jsonl";

fn ceiling<'a>(tree: &'a Tree, pool: &'a dyn PoolCpu) -> PoolCpuCeiling<'a> {
    PoolCpuCeiling::new(&tree.0, BOX, pool, &held).unwrap()
}

fn request(revision: &str, expected: Option<&str>, cores: Option<u64>) -> CeilingInput {
    CeilingInput::parse(&body(json!({
        "revision": revision, "expectedRevision": expected, "scope": "all-employees",
        "cpuCores": cores
    })))
    .unwrap()
}

/// The owner's `PUT`: the decision is saved, and applied at once where this office can write.
fn put(ceiling: &PoolCpuCeiling<'_>, input: &CeilingInput) -> Result<Value, Failure> {
    ceiling.decide(input, None, &held)
}

fn status(ceiling: &PoolCpuCeiling<'_>) -> serde_json::Value {
    read(&ceiling.status(&held).unwrap())
}

#[test]
fn proposes_24_of_32_cpus_records_the_approval_and_reports_it_pending_until_the_kernel_shows_it() {
    let tree = Tree::with(&[wide()]);
    let pool = Pool::showing(UNLIMITED);
    let ceiling = ceiling(&tree, &pool);
    assert_eq!(
        text(&ceiling.status(&held).unwrap()),
        format!(
            r#"{{"boxId":"{BOX}","scope":"all-employees","approved":null,"proposed":{{"cpuCores":24,"poolCpus":32}},"effective":{{"cpuMax":"max 100000","cpuCores":null,"poolCpus":32}},"state":"unapproved","enforcement":"observed","writable":false,"allowedActions":["approve"]}}"#
        )
    );
    // Reading the proposal approves nothing.
    assert!(!tree.path(LEAF).exists());
    let saved = put(&ceiling, &request(FIRST, None, Some(24))).unwrap();
    assert_eq!(
        text(&saved),
        format!(
            r#"{{"approved":{{"revision":"{FIRST}","cpuCores":24,"cpuMax":"2400000 100000"}},"state":"approval-saved","enforcement":"not-observed"}}"#
        )
    );
    let pending = status(&ceiling);
    assert_eq!(pending["approved"]["cpuMax"], TWENTY_FOUR);
    assert_eq!(pending["effective"]["cpuCores"], json!(null));
    assert_eq!(pending["state"], "pending");
    pool.show(Some(TWENTY_FOUR));
    let applied = status(&ceiling);
    assert_eq!(
        applied["effective"],
        json!({"cpuMax": TWENTY_FOUR, "cpuCores": 24, "poolCpus": 32})
    );
    assert_eq!(
        (&applied["state"], &applied["enforcement"]),
        (&json!("applied"), &json!("observed"))
    );
    // A later owner decision is pending while the kernel still holds the earlier approved value.
    put(&ceiling, &request(SECOND, Some(FIRST), Some(20))).unwrap();
    let later = status(&ceiling);
    assert_eq!(
        (&later["approved"]["cpuCores"], &later["state"]),
        (&json!(20), &json!("pending"))
    );
    pool.show(Some("800000 100000"));
    let drifted = status(&ceiling);
    assert_eq!(drifted["effective"]["cpuCores"], 8);
    assert_eq!(drifted["state"], "drifted");
    pool.show(Some("150000 100000"));
    assert_eq!(status(&ceiling)["effective"]["cpuCores"], 1.5);
    let removed = put(&ceiling, &request(THIRD, Some(SECOND), None)).unwrap();
    assert_eq!(
        read(&removed)["approved"],
        json!({"revision": THIRD, "cpuCores": null, "cpuMax": UNLIMITED})
    );
}

#[test]
fn reports_an_unobservable_pool_as_unknown_and_never_as_applied() {
    let tree = Tree::with(&[wide()]);
    let pool = Pool::showing(UNLIMITED);
    let ceiling = ceiling(&tree, &pool);
    put(&ceiling, &request(FIRST, None, Some(24))).unwrap();
    pool.show(None);
    assert_eq!(
        text(&ceiling.status(&held).unwrap()),
        format!(
            r#"{{"boxId":"{BOX}","scope":"all-employees","approved":{{"revision":"{FIRST}","cpuCores":24,"cpuMax":"2400000 100000"}},"proposed":{{"cpuCores":24,"poolCpus":32}},"effective":null,"state":"unobserved","code":"DOCKER_POOL_CPU_OBSERVATION_UNCONFIRMED","enforcement":"not-observed","writable":false,"allowedActions":["approve"]}}"#
        )
    );
    // A refusal the controller codes is reported under its code, and a value that is no kernel
    // `cpu.max` is no observation.
    *pool.unobservable.borrow_mut() = Some("DOCKER_POOL_ANCHOR_UNCONFIRMED");
    assert_eq!(status(&ceiling)["code"], "DOCKER_POOL_ANCHOR_UNCONFIRMED");
    pool.show(Some("2400000 100000\n"));
    let malformed = status(&ceiling);
    assert_eq!(malformed["code"], "DOCKER_POOL_CPU_OBSERVATION_UNCONFIRMED");
    assert_eq!(
        (&malformed["effective"], &malformed["state"]),
        (&json!(null), &json!("unobserved"))
    );
}

#[test]
fn an_ended_standing_or_runtime_reads_and_writes_nothing() {
    let tree = Tree::with(&[wide()]);
    let pool = Pool::showing(UNLIMITED);
    let owner = ceiling(&tree, &pool);
    let input = request(FIRST, None, Some(24));
    assert_eq!(owner.status(&revoked), Err(Failure::Forbidden));
    assert_eq!(
        owner.decide(&input, None, &revoked),
        Err(Failure::Forbidden)
    );
    assert_eq!(owner.apply(&revoked), Err(Failure::Forbidden));
    let changed = || Err(refused(RUNTIME_CHANGED));
    let stale = PoolCpuCeiling::new(&tree.0, BOX, &pool, &changed).unwrap();
    assert_eq!(stale.status(&held), Err(refused(RUNTIME_CHANGED)));
    assert_eq!(put(&stale, &input), Err(refused(RUNTIME_CHANGED)));
    assert_eq!(stale.reconcile(), Err(refused(RUNTIME_CHANGED)));
    assert_eq!(pool.observations.get(), 0);
    assert!(!tree.path(LEAF).exists());
    // A standing that ends while the pool is read is never reported as a failed native read.
    let asked = Cell::new(0);
    let ending = || {
        asked.set(asked.get() + 1);
        if asked.get() > 1 { revoked() } else { held() }
    };
    assert_eq!(owner.status(&ending), Err(Failure::Forbidden));
    assert!(PoolCpuCeiling::new(&tree.0, "not-a-box", &pool, &held).is_none());
}

#[test]
fn refuses_malformed_stale_oversized_and_repeated_with_a_difference_approvals_without_writing() {
    let tree = Tree::with(&[wide()]);
    let pool = Pool::showing(UNLIMITED);
    let ceiling = ceiling(&tree, &pool);
    let valid = json!({
        "revision": FIRST, "expectedRevision": null, "scope": "all-employees", "cpuCores": 24
    });
    let with = |key: &str, value: serde_json::Value| {
        let mut changed = valid.clone();
        changed[key] = value;
        changed
    };
    for refused in [
        json!({}),
        json!([]),
        json!(null),
        with("cpuMax", json!(TWENTY_FOUR)),
        with("scope", json!("one-employee")),
        with("cpuCores", json!(0)),
        with("cpuCores", json!(24.5)),
        with("cpuCores", json!(4097)),
        with("cpuCores", json!("24")),
        with("revision", json!("not-a-revision")),
        with("revision", json!(FIRST.to_uppercase().replace('1', "A"))),
        with("expectedRevision", json!("")),
        json!({"revision": FIRST, "scope": "all-employees", "cpuCores": 24}),
    ] {
        assert_eq!(
            CeilingInput::parse(&body(refused.clone())),
            None,
            "{refused}"
        );
    }
    assert!(CeilingInput::parse(&body(valid)).is_some());
    assert_eq!(
        put(&ceiling, &request(FIRST, None, Some(33))),
        Err(refused("DOCKER_POOL_CPU_CEILING_EXCEEDS_POOL"))
    );
    assert!(!tree.path(LEAF).exists());
    put(&ceiling, &request(FIRST, None, Some(24))).unwrap();
    put(&ceiling, &request(FIRST, None, Some(24))).unwrap();
    for stale in [
        request(SECOND, None, Some(16)),
        request(FIRST, Some(FIRST), Some(16)),
        request(SECOND, Some(THIRD), Some(16)),
    ] {
        assert_eq!(
            put(&ceiling, &stale),
            Err(refused("DOCKER_POOL_CPU_CEILING_CHANGED"))
        );
    }
    assert_eq!(tree.lines(LEAF), 1);
}

#[test]
fn offers_no_approval_before_a_pool_policy_exists_or_while_employees_disagree_about_the_pool() {
    let pool = Pool::showing(UNLIMITED);
    let none = Tree::with(&[json!(null)]);
    let unset = status(&ceiling(&none, &pool));
    assert_eq!(unset["proposed"], json!(null));
    assert_eq!(unset["allowedActions"], json!([]));
    assert_eq!(unset["state"], "unapproved");
    assert_eq!(
        put(&ceiling(&none, &pool), &request(FIRST, None, Some(24))),
        Err(refused("DOCKER_POOL_CPU_CEILING_POOL_POLICY_REQUIRED"))
    );
    let mixed = Tree::with(&[wide(), policy(&[0, 1], &[0, 1, 2, 3])]);
    let disagreeing = status(&ceiling(&mixed, &pool));
    assert_eq!(disagreeing["proposed"], json!(null));
    assert_eq!(disagreeing["allowedActions"], json!([]));
    assert_eq!(
        disagreeing["code"],
        "DOCKER_POOL_CPU_CEILING_POOL_POLICY_CHANGED"
    );
    assert_eq!(
        put(&ceiling(&mixed, &pool), &request(FIRST, None, Some(2))),
        Err(refused("DOCKER_POOL_CPU_CEILING_POOL_POLICY_CHANGED"))
    );
    assert!(!mixed.path(LEAF).exists());
    // Two employees sharing one approved pool are one pool.
    let mut softer = wide();
    softer["memoryHighBytes"] = json!(8_589_934_592u64);
    let shared = Tree::with(&[wide(), softer, json!(null)]);
    assert_eq!(
        status(&ceiling(&shared, &pool))["proposed"],
        json!({"cpuCores": 24, "poolCpus": 32})
    );
    // A company record the console's schema refuses is not read at all.
    let mut outside = wide();
    outside["allowedCpus"] = json!([0, 40]);
    let damaged = Tree::with(&[outside]);
    assert_eq!(
        ceiling(&damaged, &pool).status(&held),
        Err(Failure::Unconfirmed)
    );
    let missing = Tree::new();
    assert_eq!(
        status(&ceiling(&missing, &pool))["allowedActions"],
        json!([])
    );
}

#[test]
fn writes_the_ceiling_as_soon_as_the_owner_approves_it_and_removes_it_again_on_no_ceiling() {
    let tree = Tree::with(&[wide()]);
    let pool = Pool::writer();
    let ceiling = ceiling(&tree, &pool);
    let initial = status(&ceiling);
    assert_eq!(initial["writable"], true);
    assert_eq!(initial["allowedActions"], json!(["approve"]));
    let saved = put(&ceiling, &request(FIRST, None, Some(24))).unwrap();
    assert_eq!(
        text(&saved),
        format!(
            r#"{{"result":"written","approved":{{"revision":"{FIRST}","cpuCores":24,"cpuMax":"2400000 100000"}},"effective":{{"cpuMax":"2400000 100000","cpuCores":24,"poolCpus":32}},"state":"applied","enforcement":"observed"}}"#
        )
    );
    let applied = status(&ceiling);
    assert_eq!(applied["state"], "applied");
    assert_eq!(applied["allowedActions"], json!(["approve"]));
    assert_eq!(read(&ceiling.apply(&held).unwrap())["result"], "unchanged");
    let removed = read(&put(&ceiling, &request(SECOND, Some(FIRST), None)).unwrap());
    assert_eq!(removed["result"], "written");
    assert_eq!(
        removed["effective"],
        json!({"cpuMax": UNLIMITED, "cpuCores": null, "poolCpus": 32})
    );
    assert_eq!(removed["state"], "applied");
    assert_eq!(*pool.writes.borrow(), [Some(24), Some(24), None]);
}

#[test]
fn keeps_a_decision_it_could_not_write_says_why_and_applies_it_when_asked_again() {
    let tree = Tree::with(&[wide()]);
    let pool = Pool::writer();
    let ceiling = ceiling(&tree, &pool);
    pool.refusal.set(Some("DOCKER_RESOURCE_PROBE_DEADLINE"));
    let saved = put(&ceiling, &request(FIRST, None, Some(16))).unwrap();
    assert_eq!(
        text(&saved),
        format!(
            r#"{{"approved":{{"revision":"{FIRST}","cpuCores":16,"cpuMax":"1600000 100000"}},"state":"pending","enforcement":"not-observed","code":"DOCKER_RESOURCE_PROBE_DEADLINE"}}"#
        )
    );
    assert_eq!(tree.lines(LEAF), 1);
    let pending = status(&ceiling);
    assert_eq!(pending["state"], "pending");
    assert_eq!(pending["allowedActions"], json!(["approve", "apply"]));
    assert_eq!(
        ceiling.apply(&held),
        Err(refused("DOCKER_RESOURCE_PROBE_DEADLINE"))
    );
    pool.refusal.set(None);
    let applied = read(&ceiling.apply(&held).unwrap());
    assert_eq!(
        (&applied["result"], &applied["state"]),
        (&json!("written"), &json!("applied"))
    );
    assert_eq!(*pool.writes.borrow(), [Some(16)]);
}

#[test]
fn applies_nothing_that_was_never_approved_and_never_more_than_the_pool_has() {
    let tree = Tree::with(&[wide()]);
    let pool = Pool::writer();
    let ceiling = ceiling(&tree, &pool);
    assert_eq!(
        ceiling.apply(&held),
        Err(refused("DOCKER_POOL_CPU_CEILING_NOT_APPROVED"))
    );
    assert_eq!(ceiling.reconcile(), Ok(Reconciled::Skipped));
    put(&ceiling, &request(FIRST, None, Some(24))).unwrap();
    // The owner then approved a smaller pool CPU set for every employee.
    tree.company(&[policy(&[0, 1], &[0, 1, 2, 3])], &[]);
    assert_eq!(
        ceiling.apply(&held),
        Err(refused("DOCKER_POOL_CPU_CEILING_EXCEEDS_POOL"))
    );
    tree.company(&[json!(null)], &[]);
    assert_eq!(
        ceiling.apply(&held),
        Err(refused("DOCKER_POOL_CPU_CEILING_POOL_POLICY_REQUIRED"))
    );
    assert_eq!(*pool.writes.borrow(), [Some(24)]);
}

#[test]
fn puts_the_approved_ceiling_back_when_the_kernel_lost_it_and_never_without_a_writer() {
    let tree = Tree::with(&[wide()]);
    let pool = Pool::writer();
    let ceiling = ceiling(&tree, &pool);
    put(&ceiling, &request(FIRST, None, Some(24))).unwrap();
    assert_eq!(ceiling.reconcile(), Ok(Reconciled::Applied));
    // A host restart made the pool again with no ceiling.
    pool.show(Some(UNLIMITED));
    assert_eq!(ceiling.reconcile(), Ok(Reconciled::Written));
    let after = status(&ceiling);
    assert_eq!(
        (&after["state"], &after["effective"]["cpuCores"]),
        (&json!("applied"), &json!(24))
    );
    assert_eq!(*pool.writes.borrow(), [Some(24), Some(24)]);
    let plain_tree = Tree::with(&[wide()]);
    let plain_pool = Pool::showing(UNLIMITED);
    let plain = self::ceiling(&plain_tree, &plain_pool);
    put(&plain, &request(FIRST, None, Some(24))).unwrap();
    assert_eq!(plain.reconcile(), Ok(Reconciled::Skipped));
}

#[test]
fn an_office_with_no_pool_controller_records_the_decision_and_leaves_it_pending() {
    let tree = Tree::with(&[wide()]);
    let ceiling = ceiling(&tree, &Unconnected);
    assert_eq!(
        ceiling.apply(&held),
        Err(refused("DOCKER_POOL_CPU_CEILING_NOT_APPROVED"))
    );
    let saved = put(&ceiling, &request(FIRST, None, Some(24))).unwrap();
    assert_eq!(read(&saved)["state"], "approval-saved");
    assert_eq!(
        text(&ceiling.status(&held).unwrap()),
        format!(
            r#"{{"boxId":"{BOX}","scope":"all-employees","approved":{{"revision":"{FIRST}","cpuCores":24,"cpuMax":"2400000 100000"}},"proposed":{{"cpuCores":24,"poolCpus":32}},"effective":null,"state":"unobserved","code":"DOCKER_POOL_CPU_OBSERVATION_UNCONFIRMED","enforcement":"not-observed","writable":false,"allowedActions":["approve"]}}"#
        )
    );
    assert_eq!(
        ceiling.apply(&held),
        Err(refused("DOCKER_POOL_CPU_HELPER_REQUIRED"))
    );
    assert_eq!(ceiling.reconcile(), Ok(Reconciled::Skipped));
    assert_eq!(tree.lines(LEAF), 1);
}
