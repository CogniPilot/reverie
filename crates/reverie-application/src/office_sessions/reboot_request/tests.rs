use super::*;

fn id(text: &str) -> Id {
    text.encode_utf16().collect()
}

fn caller() -> Caller {
    Caller {
        username: id("a"),
        admin: false,
        multi_user: true,
        flight_owner: Some(id("worker")),
    }
}

fn entries() -> Vec<(Id, OfferSnapshot)> {
    [
        r#"{"sessionId":"x","owner":"a","state":{"id":"x","owner":"a","secret":"hidden"},"extra":1}"#,
        r#"{"sessionId":"z","owner":"b","state":{"id":"z","owner":"b"}}"#,
        r#"{"sessionId":"y","owner":"a","state":{"id":"y","owner":"a"}}"#,
        r#"{"sessionId":"old","state":{"id":"old"}}"#,
        r#"{"sessionId":"empty","owner":"","state":{"id":"empty","owner":""}}"#,
    ].into_iter().map(|s| OfferSnapshot::capture(s.into()).unwrap()).collect()
}

fn plan() -> Plan<OfferSnapshot> {
    let mut plan = Plan::default();
    plan.replace(entries(), 1.0);
    plan
}

fn prepare(plan: &mut Plan<OfferSnapshot>, op: &str) -> Review {
    Review::prepare(plan, caller(), op, Some("{}"), 2.0).unwrap()
}

#[test]
fn exact_body_contract_counts_raw_ids_and_utf16_units() {
    for invalid in [
        "null",
        "[]",
        "1",
        r#"{"foo":1}"#,
        r#"{"sessionIds":null}"#,
        r#"{"sessionIds":[0]}"#,
        r#"{"sessionIds":[],"sessionIds":[]}"#,
        r#"{"sessionIds":[],"x":1}"#,
    ] {
        assert!(restore(invalid, None).is_none());
    }
    let body = |s: &str, n| {
        format!(
            r#"{{"sessionIds":[{}]}}"#,
            vec![format!(r#""{s}""#); n].join(",")
        )
    };
    assert!(restore(&body("", 200), None).is_some());
    assert!(restore(&body("", 201), None).is_none());
    assert!(restore(&body(&"🚀".repeat(64), 1), None).is_some());
    assert!(restore(&body(&"🚀".repeat(65), 1), None).is_none());
    let lone = restore(r#"{"sessionIds":["\ud800"]}"#, None).unwrap();
    assert!(lone.includes(&[0xd800]));
    assert!(!lone.includes(&[0xfffd]));
    assert!(
        !restore(r#"{"sessionIds":[]}"#, None)
            .unwrap()
            .includes(&id("x"))
    );
}

#[test]
fn filters_before_company_check_and_never_widens_the_result() {
    let mut p = plan();
    let review = prepare(&mut p, "list");
    assert_eq!(review.ids(), &[id("x"), id("y")]);
    let Decision::Banner(wire) =
        review.settle(&mut p, vec![id("z"), id("x"), id("x"), id("old")], 3.0)
    else {
        panic!()
    };
    assert_eq!(
        wire,
        r#"{"sessions":[{"id":"x","owner":"a"}],"scrollbackRestored":false}"#
    );
    for user in [
        Caller {
            admin: true,
            ..caller()
        },
        Caller {
            multi_user: false,
            ..caller()
        },
    ] {
        assert_eq!(
            Review::prepare(&mut p, user, "list", None, 4.0)
                .unwrap()
                .ids()
                .len(),
            5
        );
    }
    assert!(
        !Caller {
            username: vec![],
            ..caller()
        }
        .allows(Some(&[]))
    );
}

#[test]
fn changes_and_expiry_reject_every_operation_even_with_identical_ids() {
    for op in ["list", "dismiss", "restore"] {
        let mut p = plan();
        for change in 0..4 {
            let review = prepare(&mut p, op);
            let now = match change {
                0 => {
                    p = plan();
                    3.0
                }
                1 => {
                    p.replace(entries(), 3.0);
                    3.0
                }
                2 => {
                    p.dismiss(vec![id("z")]);
                    3.0
                }
                _ => 86_400_004.0,
            };
            assert!(matches!(
                review.settle(&mut p, vec![id("x")], now),
                Decision::Changed
            ));
            assert_eq!(p.rows(true).count(), [5, 5, 4, 0][change]);
        }
    }
}

#[test]
fn busy_owner_cannot_start_another_company_check_or_claim_more_entries() {
    let mut p = plan();
    let reviewed = prepare(&mut p, "restore");
    let first = p.begin(caller().flight_owner).unwrap();
    assert!(prepare(&mut p, "restore").ids().is_empty());
    assert!(matches!(
        reviewed.settle(&mut p, vec![id("x")], 2.0),
        Decision::Busy
    ));
    p.finish(&first, 3.0);
    let review = prepare(&mut p, "restore");
    let Decision::Restore { flight, .. } = review.settle(&mut p, vec![id("x")], 4.0) else {
        panic!()
    };
    assert!(p.take(&flight, vec![id("y")], |_| true).is_empty());
    assert_eq!(prepare(&mut p, "list").ids(), &[id("y")]);
}

#[test]
fn scoped_restore_uses_flight_owner_and_dismiss_cancels_held_entries() {
    let mut p = plan();
    let review = Review::prepare(
        &mut p,
        caller(),
        "restore",
        Some(r#"{"sessionIds":["y","z","x","y"]}"#),
        2.0,
    )
    .unwrap();
    assert_eq!(review.ids(), &[id("x"), id("y")]);
    let Decision::Restore { flight, entries } =
        review.settle(&mut p, vec![id("y"), id("z"), id("x")], 2.0)
    else {
        panic!()
    };
    assert_eq!(flight.owner(), Some(id("worker").as_slice()));
    assert_eq!(entries.len(), 2);
    assert!(
        p.take(&flight, vec![id("z"), id("old")], |_| true)
            .is_empty()
    );
    assert!(entries[0].contains(r#""id":"x""#));
    assert!(matches!(
        prepare(&mut p, "restore").settle(&mut p, vec![], 3.0),
        Decision::Busy
    ));
    assert!(prepare(&mut p, "list").ids().is_empty());
    assert!(matches!(
        prepare(&mut p, "dismiss").settle(&mut p, vec![id("x"), id("z")], 4.0),
        Decision::Dismissed(1)
    ));
    assert!(!p.current(&flight, &id("x")));
    p.finish(&flight, 5.0);
    assert_eq!(prepare(&mut p, "list").ids(), &[id("y")]);
}
