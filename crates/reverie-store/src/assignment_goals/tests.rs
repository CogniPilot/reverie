use super::*;
use crate::worker_storage::instruction_temporary_name;
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    sync::Barrier,
    thread,
};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(instruction_temporary_name().unwrap());
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        Self(root)
    }

    fn store(&self) -> AssignmentGoals {
        AssignmentGoals::new(Some(self.0.clone()))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

const STORED: &str = r#"{"text":"Goal \ud83d","items":["i-1"],"at":1,"state":"typed","previous":{"text":"Previous \udc00","items":["i-2"],"at":0}}"#;
const NEXT: &str = r#"{"text":"Next","items":["i-3"],"at":2,"key":"","state":"set"}"#;

fn units(name: &str) -> Vec<u16> {
    name.encode_utf16().collect()
}

#[test]
fn existing_records_reopen_with_lone_utf16_units_and_keep_peer_records() {
    let fixture = Fixture::new();
    let file = fixture.0.join(GOALS.name);
    fs::write(
        &file,
        format!(
            r#"{{"version":1,"purpose":"assignment-goals-v1","employees":{{"ada":{STORED}}}}}"#
        ),
    )
    .unwrap();
    let ada = units("ada");
    let rex = units("rex");
    let reader = fixture.store();
    assert_eq!(reader.get(&ada).unwrap().as_deref(), Some(STORED));
    fixture.store().update(rex.clone(), Some(NEXT)).unwrap();
    assert_eq!(reader.get(&ada).unwrap().as_deref(), Some(STORED));
    assert_eq!(reader.get(&rex).unwrap().as_deref(), Some(NEXT));
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    fixture.store().update(ada.clone(), None).unwrap();
    assert_eq!(reader.get(&ada).unwrap(), None);
    assert_eq!(reader.get(&rex).unwrap().as_deref(), Some(NEXT));
}

#[test]
fn concurrent_writers_preserve_each_others_employee_records() {
    let fixture = Fixture::new();
    let barrier = Barrier::new(2);
    thread::scope(|scope| {
        for employee in ["ada", "rex"] {
            let store = fixture.store();
            let ready = &barrier;
            scope.spawn(move || {
                ready.wait();
                store.update(units(employee), Some(NEXT)).unwrap();
            });
        }
    });
    let store = fixture.store();
    for employee in ["ada", "rex"] {
        assert_eq!(store.get(&units(employee)).unwrap().as_deref(), Some(NEXT));
    }
}

#[test]
fn invalid_ownership_document_is_preserved_byte_for_byte() {
    let fixture = Fixture::new();
    let file = fixture.0.join(GOALS.name);
    let raw =
        r#"{"version":1,"purpose":"assignment-goals-v1","employees":{"ada":{"state":"set"}}}"#;
    fs::write(&file, raw).unwrap();
    let store = fixture.store();
    assert!(store.get(&units("ada")).is_err());
    assert!(store.update(units("rex"), Some(NEXT)).is_err());
    assert_eq!(fs::read_to_string(file).unwrap(), raw);
}

#[test]
fn witnessed_goal_end_publishes_and_stale_ownership_is_ignored() {
    use reverie_contracts::boxed_provider::GoalObservation;
    use reverie_core::assignment_goal::Indicator;

    let fixture = Fixture::new();
    let store = fixture.store();
    let id = units("ada");
    let first = r#"{"text":"Assigned","items":["i-1"],"at":2,"state":"set"}"#;
    let proposed = first.replace("set", "typed");
    store.update(id.clone(), Some(&proposed)).unwrap();
    assert!(store.pending(id.clone()).unwrap().is_none());

    store.update(id.clone(), Some(first)).unwrap();
    let selected = store.pending(id.clone()).unwrap().unwrap();
    let absent = GoalObservation::new(Indicator::Absent).unwrap();
    assert!(
        store
            .reconcile_observed(&selected, &absent, 400_000.0, || false)
            .is_err()
    );
    assert_eq!(store.get(&id).unwrap().as_deref(), Some(first));

    store.update(id.clone(), Some(NEXT)).unwrap();
    assert!(
        !store
            .reconcile_observed(&selected, &absent, 400_000.0, || true)
            .unwrap()
    );
    assert_eq!(store.get(&id).unwrap().as_deref(), Some(NEXT));

    let current = store.pending(id.clone()).unwrap().unwrap();
    assert!(
        store
            .reconcile_observed(&current, &absent, 400_000.0, || true)
            .unwrap()
    );
    let expected = NEXT.replace("\"set\"", "\"ended\"");
    assert_eq!(
        fixture.store().get(&id).unwrap().as_deref(),
        Some(expected.as_str())
    );
}

#[test]
fn confirmed_clear_requires_the_original_record_and_unchanged_authority() {
    let fixture = Fixture::new();
    let store = fixture.store();
    let employee = units("ada");
    store.update(employee.clone(), Some(NEXT)).unwrap();
    let pending = store.pending(employee.clone()).unwrap().unwrap();
    assert!(!store.no_open_assignments(&pending).unwrap());
    fs::write(
        fixture.0.join("board.json"),
        r#"{"version":1,"rev":1,"issues":[],"milestones":[],"wins":[],"blockers":[],"decisions":[],"agents":{},"marks":[],"plans":{}}"#,
    )
    .unwrap();
    assert!(store.no_open_assignments(&pending).unwrap());
    assert!(store.confirm_clear(&pending, 3, || false).is_err());
    assert_eq!(store.get(&employee).unwrap().as_deref(), Some(NEXT));
    assert!(store.confirm_clear(&pending, 3, || true).unwrap());
    let actual = store.get(&employee).unwrap().unwrap();
    assert_eq!(
        actual,
        NEXT.replace("\"at\":2", "\"at\":3")
            .replace("\"set\"", "\"cleared\"")
    );
    assert!(!store.confirm_clear(&pending, 4, || true).unwrap());
    assert!(!store.pending_current(&pending).unwrap());
}

#[test]
fn goal_attempts_are_tied_to_the_board_and_restore_the_original_on_refusal() {
    use reverie_core::assignment_goal::Indicator;
    let fixture = Fixture::new();
    let store = fixture.store();
    let board = fixture.0.join("board.json");
    let contents = |title: &str| {
        serde_json::json!({
            "version": 1, "rev": 1,
            "issues": [
                {"id":"i-1","owner":"ada","status":"doing","title":title,"createdAt":1,"updatedAt":1},
                {"id":"i-2","owner":"rex","status":"todo","title":"Peer","createdAt":2,"updatedAt":2}
            ],
            "milestones":[],"wins":[],"blockers":[],"decisions":[],"agents":{},"marks":[],"plans":{}
        }).to_string()
    };
    fs::write(&board, contents("First")).unwrap();
    let at = 1_800_000_000_000;
    let first = store
        .propose_goal(units("ada"), at, Indicator::Absent)
        .unwrap()
        .unwrap();
    fs::write(&board, contents("Replacement")).unwrap();
    assert!(store.record_attempt(&first, || true).is_err());
    assert!(store.get(&units("ada")).unwrap().is_none());

    let first = store
        .propose_goal(units("ada"), at, Indicator::Absent)
        .unwrap()
        .unwrap();
    let peer = store
        .propose_goal(units("rex"), at, Indicator::Absent)
        .unwrap()
        .unwrap();
    assert!(store.record_attempt(&first, || true).unwrap());
    assert!(!store.record_attempt(&peer, || true).unwrap());
    assert!(store.attempt_current(&first).unwrap());
    assert!(
        store
            .propose_goal(units("ada"), at + 900_000, Indicator::Absent)
            .unwrap()
            .is_none()
    );
    let pending = fixture.store().typed_goal(units("ada")).unwrap().unwrap();
    assert!(store.confirm_goal(&pending, || false).is_err());
    assert!(store.typed_goal(units("ada")).unwrap().is_some());
    assert!(store.confirm_goal(&pending, || true).unwrap());
    assert!(store.pending(units("ada")).unwrap().is_some());
    assert!(!store.forget_unissued(&first).unwrap());

    let original = store.get(&units("ada")).unwrap().unwrap();
    let later = at + 600_000;
    let observed = Indicator::Active {
        max_age_ms: Some(660_000.0),
    };
    assert!(
        store
            .propose_goal(units("ada"), later, observed)
            .unwrap()
            .is_none()
    );
    fs::write(&board, contents("Changed after confirmation")).unwrap();
    let unrelated = Indicator::Active {
        max_age_ms: Some(2_000.0),
    };
    assert!(
        store
            .propose_goal(units("ada"), later, unrelated)
            .unwrap()
            .is_none()
    );
    let next = store
        .propose_goal(units("ada"), later, observed)
        .unwrap()
        .unwrap();
    assert!(store.record_attempt(&next, || true).unwrap());
    let replacement = fixture.store().typed_goal(units("ada")).unwrap().unwrap();
    assert_eq!(
        replacement.predecessor(),
        Some((at, first.typed().command()))
    );
    assert_eq!(
        replacement
            .pending_clear()
            .unwrap()
            .visible_start(later, observed),
        Some(at)
    );
    assert!(store.forget_unissued(&next).unwrap());
    assert_eq!(
        store.get(&units("ada")).unwrap().as_deref(),
        Some(original.as_str())
    );

    assert!(store.record_attempt(&next, || true).unwrap());
    let replacement = store.typed_goal(units("ada")).unwrap().unwrap();
    confirm_delayed_replacement(&store, &replacement, unrelated);
}

fn confirm_delayed_replacement(
    store: &AssignmentGoals,
    replacement: &TypedGoal,
    unrelated: reverie_core::assignment_goal::Indicator,
) {
    let later = replacement.at();
    let submitted = later + 600_000;
    assert!(store.retime_goal(replacement, submitted, || false).is_err());
    let replacement = store
        .retime_goal(replacement, submitted, || true)
        .unwrap()
        .unwrap();
    assert_eq!(replacement.at(), later);
    assert_eq!(replacement.started_at(), submitted);
    assert!(store.confirm_goal(&replacement, || true).unwrap());
    let settled = store.pending(units("ada")).unwrap().unwrap();
    assert_eq!(settled.start_command().unwrap().0, later);
    assert_eq!(
        settled.visible_start(submitted + 100, unrelated),
        Some(submitted)
    );
}
