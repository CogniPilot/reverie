use super::*;

const ROW: &str = include_str!("tests/legacy-row.json");

#[test]
fn preserves_the_previous_journal_budget_and_both_maximum_states() {
    // Captured against the previous TypeScript witness and protected journal writer.
    let cases = [
        (
            "anthropic",
            false,
            951291,
            [924795, 925323],
            [
                "ef80663d0c67bd6a049ba842e02da016e878e092f9b887e6764b539ce164a780",
                "d7aebc1ad7ad6f50be77718308f9480df4403635cddfc4fe906961bef13f1b6f",
            ],
        ),
        (
            "anthropic",
            true,
            951355,
            [924859, 925387],
            [
                "dc71f2fbc9195e2d5f51f8a7db98c7f4c79aac5195cf7175e658f961bae6ff3d",
                "c9df2667d1ed74298719c8706b8f229dabc9bfe88f103dd55ee284b94659b890",
            ],
        ),
        (
            "openai",
            false,
            951211,
            [924715, 925243],
            [
                "3d07b77c068ef12a2161ca04329905d2a7e35470f73e99c6fed0f5c18d36a46b",
                "67b6f9eaec4c18f7bc072372020c7f3a610dd42387522bb130cb108c0210a22f",
            ],
        ),
        (
            "openai",
            true,
            951275,
            [924779, 925307],
            [
                "87a2b0eb3f43e39761e512a62f0a2b6cbba23f5296439da7a332ee488ad680b9",
                "054ee311a14fc2b0ad5672c7fb075c4630b0c35a902a71305a9ce1f641b6fd9f",
            ],
        ),
    ];
    let capacity = SettlementCapacity::default();
    for (provider, namespaced, budget, sizes, hashes) in cases {
        let row = variant(provider, namespaced);
        let cursor = child(&row, CURSOR).unwrap();
        let states = Witness::new(child(cursor, "seed").unwrap(), cursor.get("epoch").unwrap())
            .unwrap()
            .states()
            .unwrap();
        for ((state, expected_size), expected_hash) in states.iter().zip(sizes).zip(hashes) {
            assert_eq!(
                status::encode(state).len(),
                expected_size,
                "{provider}/{namespaced}"
            );
            assert_eq!(
                digest_value(state),
                expected_hash,
                "{provider}/{namespaced}"
            );
        }
        assert_eq!(capacity.budget_record(&row), Ok(Some(budget)));
    }
}

#[test]
fn a_cached_cursor_never_reuses_the_bound_for_a_different_outer_row() {
    let capacity = SettlementCapacity::default();
    let row = decode(ROW).unwrap();
    let original = capacity.budget_record(&row).unwrap().unwrap();
    let mut changed = row.clone();
    changed.set("owner", text("synthetic-owner-with-longer-name"));
    let updated = capacity.budget_record(&changed).unwrap().unwrap();
    assert!(updated > original);
    assert_eq!(
        updated,
        SettlementCapacity::default()
            .budget_record(&changed)
            .unwrap()
            .unwrap()
    );
    assert_eq!(capacity.0.lock().unwrap().len(), 1);
    assert_eq!(capacity.budget_record(&row), Ok(Some(original)));
    changed.set("at", number(0.5));
    assert_eq!(
        capacity.budget_record(&changed),
        Err("Native plan timestamps require safe integers")
    );
}

fn variant(provider: &str, namespaced: bool) -> Object {
    let mut row = decode(ROW).unwrap();
    let mut cursor = child(&row, CURSOR).unwrap().clone();
    let mut seed = child(&cursor, "seed").unwrap().clone();
    let mut target = child(&seed, "target").unwrap().clone();
    target.set("provider", text(provider));
    if namespaced {
        target.set("runtimeNamespace", text("session-v1"));
    }
    if provider == "openai" {
        let mut source = child(&seed, "source").unwrap().clone();
        source.set(
            "observation",
            value!("kind" => text("stopped"), "terminalStateDigest" => text(&"c".repeat(64))),
        );
        seed.set("forceBusy", Value::Bool(true));
        seed.set("source", Value::Object(source));
    }
    seed.set("target", Value::Object(target));
    cursor.set("seed", Value::Object(seed));
    row.set(CURSOR, Value::Object(cursor));
    row
}
