use super::*;

const CANDIDATE: &str = include_str!("../capacity/tests/legacy-row.json");
const MOVE: &str = "synthetic-move";
const EMPLOYEE: &str = "10000000-0000-4000-8000-000000000001";

#[test]
fn refuses_duplicate_ids_and_effects_and_identifies_exact_held_employee() {
    let legacy = format!(
        r#"[{{"id":"old","employeeId":"{EMPLOYEE}","phase":"recovery-required","name":"\ud801"}}]"#
    );
    let capacity = SettlementCapacity::default();
    let reserved = Reservation::read(Some(&legacy), CANDIDATE, capacity.clone()).unwrap();
    assert!(reserved.requires_disjoint_admission());
    let prepared = reserved.project().unwrap().unwrap();
    assert!(prepared.wire.starts_with(&legacy[..legacy.len() - 1]));
    assert!(prepared.wire.ends_with(&format!(",{}]", prepared.row)));
    assert!(matches!(
        Reservation::read(Some(&prepared.wire), CANDIDATE, capacity.clone()),
        Err(DUPLICATE)
    ));
    assert!(matches!(
        Reservation::read(
            None,
            &CANDIDATE.replace("\"seed\":", "\"handoff\":{},\"seed\":"),
            capacity.clone(),
        ),
        Err(EFFECTS)
    ));
    assert!(matches!(
        Reservation::read(
            None,
            &CANDIDATE.replacen(
                "\"newSession\": \"40000000-0000-4000-8000-000000000004\"",
                "\"newSession\": \"other\"",
                1
            ),
            capacity.clone(),
        ),
        Err(INVALID)
    ));
    let completed = legacy.replace("recovery-required", "completed");
    assert!(
        !Reservation::read(Some(&completed), CANDIDATE, capacity)
            .unwrap()
            .requires_disjoint_admission()
    );
}

#[test]
fn computes_missing_and_understated_budgets_from_the_exact_rows() {
    let old = CANDIDATE
        .replace(MOVE, "another-move")
        .replace(EMPLOYEE, "other-expert");
    let Value::Object(mut understated) = js_json::parse_unique(&old, 128).unwrap() else {
        panic!("expected a journal row");
    };
    understated.set(BUDGET, budget(1));
    let installed = format!("[{}]", status::encode(&Value::Object(understated)));
    let capacity = SettlementCapacity::default();
    let prepared = Reservation::read(Some(&installed), CANDIDATE, capacity.clone())
        .unwrap()
        .project()
        .unwrap()
        .unwrap();
    let rows = read_rows(&prepared.wire).unwrap();
    for (row, expected) in rows.iter().zip([old.as_str(), CANDIDATE]) {
        assert_eq!(
            status::encode(row.get(BUDGET).unwrap()),
            capacity.budget_wire(expected).unwrap().unwrap()
        );
        assert!(row.entries().windows(2).any(|keys| {
            keys[0].0.iter().copied().eq(CURSOR.encode_utf16())
                && keys[1].0.iter().copied().eq(BUDGET.encode_utf16())
        }));
    }
    assert_eq!(wire_fits(&prepared.wire), Ok(true));

    let inflated = (0..9)
        .map(|index| old.replace("another-move", &format!("other-{index}")))
        .collect::<Vec<_>>()
        .join(",");
    let installed = format!("[{inflated}]");
    let full = Reservation::read(Some(&installed), CANDIDATE, capacity).unwrap();
    assert!(full.project().unwrap().is_none());
    assert_eq!(
        wire_fits(&prepared.wire.replace(
            "\"maxRecordBytes\":951291",
            &format!("\"maxRecordBytes\":{MAX_JOURNAL_BYTES}")
        )),
        Ok(false)
    );
}

#[test]
fn a_full_registry_refuses_without_constructing_a_new_journal() {
    let rows = (0..100)
        .map(|id| format!(r#"{{"id":"history-{id}","employeeId":"expert","phase":"completed"}}"#))
        .collect::<Vec<_>>()
        .join(",");
    let installed = format!("[{rows}]");
    let reserved =
        Reservation::read(Some(&installed), CANDIDATE, SettlementCapacity::default()).unwrap();
    assert!(!reserved.requires_disjoint_admission());
    assert!(reserved.project().unwrap().is_none());
}
