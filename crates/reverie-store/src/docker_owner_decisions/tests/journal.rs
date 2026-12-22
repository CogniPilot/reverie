//! The console's cases for the private decision journal, through the ceiling's own journal.
use super::super::{CeilingInput, PoolCpuCeiling};
use super::*;
use crate::private_fs::Directory;
use std::{
    os::unix::fs::symlink,
    sync::{Arc, atomic::AtomicBool},
    thread,
    time::Duration,
};

const LEAF: &str = "docker-pool-cpu-ceiling.jsonl";
const LOCK: &str = "docker-pool-cpu-ceiling.jsonl.lock";
const CHANGED: &str = "DOCKER_POOL_CPU_CEILING_CHANGED";

fn request(revision: &str, expected: Option<&str>, cores: Option<u64>) -> CeilingInput {
    CeilingInput {
        revision: revision.to_owned(),
        expected_revision: expected.map(str::to_owned),
        cpu_cores: cores.map(|cores| CpuCores::new(cores).unwrap()),
    }
}

/// The line the console writes for this approval.
fn line(revision: &str, owner: &str, box_id: &str, cores: &str) -> String {
    format!(
        r#"{{"version":1,"purpose":"reverie-boxed-pool-cpu-ceiling-v1","revision":"{revision}","owner":{owner},"boxId":"{box_id}","scope":"all-employees","cpuCores":{cores},"poolCpus":32}}"#
    ) + "\n"
}

fn approved(ceiling: &PoolCpuCeiling<'_>) -> serde_json::Value {
    read(&ceiling.status(&held).unwrap())["approved"].clone()
}

#[test]
fn appends_only_the_decision_the_owner_saw_in_the_console_line_format() {
    let tree = Tree::with(&[wide()]);
    let pool = Pool::showing(UNLIMITED);
    let ceiling = PoolCpuCeiling::new(&tree.0, BOX, &pool, &held).unwrap();
    let approve = |revision, expected, cores| {
        ceiling
            .approve(&request(revision, expected, cores), None, &held)
            .map(|saved| read(&saved)["approved"]["revision"].clone())
    };
    assert_eq!(approved(&ceiling), json!(null));
    assert!(ceiling.accepted_cpu_max().is_empty());
    assert_eq!(
        approve(FIRST, Some(SECOND), Some(24)),
        Err(refused(CHANGED))
    );
    assert!(!tree.path(LEAF).exists());
    assert_eq!(approve(FIRST, None, Some(24)), Ok(json!(FIRST)));
    // A repeated identical request is the same decision, not a second one.
    assert_eq!(approve(FIRST, None, Some(24)), Ok(json!(FIRST)));
    assert_eq!(tree.text(LEAF), line(FIRST, "null", BOX, "24"));
    assert_eq!((tree.mode(LEAF), tree.mode(LOCK)), (0o600, 0o600));
    // A stale view, a reused revision and a changed value under one revision all refuse.
    assert_eq!(approve(SECOND, None, Some(16)), Err(refused(CHANGED)));
    assert_eq!(approve(FIRST, Some(FIRST), Some(16)), Err(refused(CHANGED)));
    assert_eq!(approve(SECOND, Some(FIRST), Some(16)), Ok(json!(SECOND)));
    let reopened = PoolCpuCeiling::new(&tree.0, BOX, &pool, &held).unwrap();
    assert_eq!(approved(&reopened)["cpuCores"], 16);
    assert_eq!(ceiling.accepted_cpu_max(), [TWENTY_FOUR, SIXTEEN]);
    assert_eq!(approve(THIRD, Some(SECOND), None), Ok(json!(THIRD)));
    assert_eq!(approved(&ceiling)["cpuCores"], json!(null));
    // Removing the ceiling approves no new quota; the earlier ones stay explainable.
    assert_eq!(ceiling.accepted_cpu_max(), [TWENTY_FOUR, SIXTEEN]);
    assert_eq!(
        tree.text(LEAF),
        line(FIRST, "null", BOX, "24")
            + &line(SECOND, "null", BOX, "16")
            + &line(THIRD, "null", BOX, "null")
    );
}

#[test]
fn reads_the_lines_the_console_wrote_and_keeps_each_box_to_itself() {
    let tree = Tree::with(&[wide()]);
    let pool = Pool::showing(UNLIMITED);
    let written = line(FIRST, r#""casey""#, OTHER_BOX, "8") + &line(SECOND, "null", BOX, "24.0");
    tree.write(LEAF, &written, 0o600);
    let ceiling = PoolCpuCeiling::new(&tree.0, BOX, &pool, &held).unwrap();
    let other = PoolCpuCeiling::new(&tree.0, OTHER_BOX, &pool, &held).unwrap();
    assert_eq!(
        approved(&ceiling),
        json!({"revision": SECOND, "cpuCores": 24, "cpuMax": TWENTY_FOUR})
    );
    assert_eq!(approved(&other)["revision"], FIRST);
    assert_eq!(other.accepted_cpu_max(), ["800000 100000"]);
    // The other box's revision is not this box's to expect, and its owner is kept as written.
    let third = request(THIRD, Some(FIRST), Some(4));
    assert_eq!(
        other.approve(&third, Some("casey"), &held).map(|_| ()),
        Ok(())
    );
    assert_eq!(
        tree.text(LEAF),
        written + &line(THIRD, r#""casey""#, OTHER_BOX, "4")
    );
    assert_eq!(approved(&ceiling)["revision"], SECOND);
    let long = "o".repeat(201);
    let fourth = request(FOURTH, Some(SECOND), Some(4));
    assert_eq!(
        ceiling.approve(&fourth, Some(&long), &held),
        Err(Failure::Invalid)
    );
    assert_eq!(
        ceiling.approve(&fourth, Some(""), &held),
        Err(Failure::Invalid)
    );
    assert_eq!(tree.lines(LEAF), 3);
}

const FOURTH: &str = "44444444-4444-4444-8444-444444444444";

#[test]
fn refuses_an_ended_standing_before_writing() {
    let tree = Tree::with(&[wide()]);
    let pool = Pool::showing(UNLIMITED);
    let ceiling = PoolCpuCeiling::new(&tree.0, BOX, &pool, &held).unwrap();
    // The standing ends as the request arrives, under the lock, or just before the line is written.
    for last in [0, 1, 2] {
        let asked = Cell::new(0);
        let ending = || {
            asked.set(asked.get() + 1);
            if asked.get() > last {
                revoked()
            } else {
                held()
            }
        };
        let input = request(FIRST, None, Some(24));
        assert_eq!(
            ceiling.approve(&input, None, &ending),
            Err(Failure::Forbidden)
        );
        assert!(!tree.path(LEAF).exists(), "{last}");
    }
    // One that ends after the line is durable is still refused its answer; the decision stands.
    let asked = Cell::new(0);
    let late = || {
        asked.set(asked.get() + 1);
        if asked.get() > 3 { revoked() } else { held() }
    };
    let input = request(FIRST, None, Some(24));
    assert_eq!(
        ceiling.approve(&input, None, &late),
        Err(Failure::Forbidden)
    );
    assert_eq!(tree.lines(LEAF), 1);
}

#[test]
fn approves_nothing_from_a_journal_that_is_shared_truncated_or_malformed() {
    let good = line(FIRST, "null", BOX, "24");
    let unconfirmed = refused("DOCKER_POOL_CPU_CEILING_JOURNAL_UNCONFIRMED");
    let cases = [
        (good.clone(), 0o644, unconfirmed.clone()),
        (good.clone(), 0o660, unconfirmed.clone()),
        (good.trim_end().to_owned(), 0o600, unconfirmed.clone()),
        ("{\"cpuCores\":24}\n".to_owned(), 0o600, Failure::Invalid),
        (line(FIRST, "null", BOX, "33"), 0o600, Failure::Invalid),
        (line(FIRST, "7", BOX, "24"), 0o600, Failure::Invalid),
        (
            good.replace("\"version\":1", "\"version\":2"),
            0o600,
            Failure::Invalid,
        ),
        (
            good.replace("\"scope\"", "\"extra\":1,\"scope\""),
            0o600,
            Failure::Invalid,
        ),
        ("not json\n".to_owned(), 0o600, Failure::Unconfirmed),
        ("\n".to_owned(), 0o600, Failure::Unconfirmed),
        (good.clone() + "\n", 0o600, Failure::Unconfirmed),
        ("x".repeat(512 * 1024 + 1), 0o600, unconfirmed.clone()),
    ];
    for (index, (text, mode, failure)) in cases.into_iter().enumerate() {
        let tree = Tree::with(&[wide()]);
        let pool = Pool::showing(UNLIMITED);
        tree.write(LEAF, &text, mode);
        let ceiling = PoolCpuCeiling::new(&tree.0, BOX, &pool, &held).unwrap();
        assert_eq!(ceiling.status(&held), Err(failure.clone()), "{index}");
        assert!(ceiling.accepted_cpu_max().is_empty(), "{index}");
        let input = request(SECOND, None, Some(16));
        assert_eq!(
            ceiling.approve(&input, None, &held),
            Err(failure),
            "{index}"
        );
        assert_eq!(tree.text(LEAF), text, "{index}");
    }
}

#[test]
fn follows_no_link_and_accepts_an_empty_or_read_only_private_file() {
    let tree = Tree::with(&[wide()]);
    let pool = Pool::showing(UNLIMITED);
    let ceiling = PoolCpuCeiling::new(&tree.0, BOX, &pool, &held).unwrap();
    tree.write("elsewhere.jsonl", &line(FIRST, "null", BOX, "24"), 0o600);
    symlink(tree.path("elsewhere.jsonl"), tree.path(LEAF)).unwrap();
    assert_eq!(ceiling.status(&held), Err(Failure::Unconfirmed));
    assert!(ceiling.accepted_cpu_max().is_empty());
    let input = request(SECOND, Some(FIRST), Some(16));
    assert_eq!(
        ceiling.approve(&input, None, &held),
        Err(Failure::Unconfirmed)
    );
    assert_eq!(tree.lines("elsewhere.jsonl"), 1);
    fs::remove_file(tree.path(LEAF)).unwrap();
    // An existing file that is empty holds no decision.
    tree.write(LEAF, "", 0o600);
    assert_eq!(approved(&ceiling), json!(null));
    tree.write(LEAF, &line(FIRST, "null", BOX, "24"), 0o400);
    assert_eq!(approved(&ceiling)["revision"], FIRST);
}

#[test]
fn refuses_a_line_that_would_not_fit_and_leaves_the_file_as_it_was() {
    let tree = Tree::with(&[wide()]);
    let pool = Pool::showing(UNLIMITED);
    let ceiling = PoolCpuCeiling::new(&tree.0, BOX, &pool, &held).unwrap();
    let one = line(FIRST, "null", OTHER_BOX, "24");
    let full = one.repeat(512 * 1024 / one.len());
    tree.write(LEAF, &full, 0o600);
    let input = request(SECOND, None, Some(16));
    assert_eq!(
        ceiling.approve(&input, None, &held),
        Err(refused("DOCKER_POOL_CPU_CEILING_JOURNAL_FULL"))
    );
    assert_eq!(tree.text(LEAF), full);
}

#[test]
fn remembers_only_the_eight_most_recent_approvals_as_explainable_kernel_values() {
    let tree = Tree::with(&[wide()]);
    let pool = Pool::showing(UNLIMITED);
    let ceiling = PoolCpuCeiling::new(&tree.0, BOX, &pool, &held).unwrap();
    let mut previous: Option<String> = None;
    for cores in 1..=10 {
        let revision = format!("aaaaaaaa-aaaa-4aaa-8aaa-{cores:012}");
        let input = request(&revision, previous.as_deref(), Some(cores));
        ceiling.approve(&input, None, &held).unwrap();
        previous = Some(revision);
    }
    let expected: Vec<String> = (3..=10)
        .map(|cores| cpu_max(CpuCores::new(cores)))
        .collect();
    assert_eq!(ceiling.accepted_cpu_max(), expected);
}

#[test]
fn waits_for_the_console_lock_and_appends_once_it_is_released() {
    let tree = Tree::with(&[wide()]);
    let pool = Pool::showing(UNLIMITED);
    let ceiling = PoolCpuCeiling::new(&tree.0, BOX, &pool, &held).unwrap();
    let directory = Directory::open_owner_writable(&tree.0).unwrap();
    let lock = directory.lock_named(LOCK).unwrap();
    let released = Arc::new(AtomicBool::new(false));
    let releasing = released.clone();
    let holder = thread::spawn(move || {
        thread::sleep(Duration::from_millis(150));
        releasing.store(true, Ordering::SeqCst);
        drop(lock);
    });
    let input = request(FIRST, None, Some(24));
    ceiling.approve(&input, None, &held).unwrap();
    // The line was appended only once the lock was this writer's own.
    assert!(released.load(Ordering::SeqCst));
    holder.join().unwrap();
    assert_eq!(tree.lines(LEAF), 1);
    directory.close().unwrap();
}
