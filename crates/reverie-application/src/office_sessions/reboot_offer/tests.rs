use super::*;
use reverie_store::main_state::SessionFragments;

fn id(s: &str) -> Id {
    s.encode_utf16().collect()
}

fn saved() -> SavedBootOffer {
    let mut store = SessionFragments::default();
    let row = |key: &str, owner: serde_json::Value| {
        serde_json::json!({
            "id": key, "owner": owner, "pid": 14, "status": "idle",
            "workingDir": std::env::current_dir().unwrap(), "lastActivityAt": "1",
            "legacy": { "preserve": [1, null] }
        })
        .to_string()
    };
    store
        .set(id("valid"), row("valid", "owner".into()))
        .unwrap();
    store
        .set(id("malformed"), row("malformed", 7.into()))
        .unwrap();
    store.capture_boot_offer(vec![
        id("valid"),
        id("malformed"),
        id("missing"),
        id("valid"),
    ])
}

fn observation() -> Observation {
    Observation {
        live_pane_count: 0.0,
        dead_session_count: 4.0,
        uptime_seconds: 10.0,
    }
}

fn stock(mode: Id) -> Result<RebootProtocol, &'static str> {
    assert_eq!(mode, id("claude"));
    serde_json::from_str(r#"{"reboot":"persistent-record"}"#).map_err(|_| "invalid protocol")
}

fn prepare(plan: &Plan<OfferSnapshot>) -> BootOffer {
    BootScan::begin(plan)
        .prepare(&saved(), observation(), stock)
        .unwrap()
        .unwrap()
}

#[test]
fn failed_rows_are_local_and_legacy_state_survives_install() {
    let mut plan = Plan::default();
    let offer = prepare(&plan);
    let receipt = offer.install(&mut plan, 1.0).unwrap();
    assert_eq!(receipt.offered, 1);
    assert_eq!(
        receipt.skipped,
        vec![
            (id("malformed"), Rejection::WrongRecord),
            (id("missing"), Rejection::WrongRecord),
        ]
    );
    let (key, entry) = plan.rows(false).next().unwrap();
    assert_eq!(*key, id("valid"));
    let wire: serde_json::Value = serde_json::from_str(entry.wire()).unwrap();
    assert_eq!(
        wire["state"]["legacy"]["preserve"],
        serde_json::json!([1, null])
    );
    assert_eq!(wire["state"]["lastActivityAt"], "1");
}

#[test]
fn duplicate_scan_replacement_dismissal_and_foreign_plans_revoke_publication() {
    let mut plan = Plan::default();
    let old = prepare(&plan);
    let current = prepare(&plan);
    assert!(current.install(&mut plan, 10.0).is_some());
    assert!(old.install(&mut plan, 11.0).is_none());
    let waiting = prepare(&plan);
    plan.dismiss(vec![id("valid")]);
    assert!(waiting.install(&mut plan, 12.0).is_none());
    assert!(plan.rows(true).next().is_none());
    let foreign = prepare(&Plan::default());
    assert!(foreign.install(&mut plan, 13.0).is_none());
}

#[test]
fn a_scan_cannot_cancel_a_reservation_or_steal_a_held_row() {
    let mut plan = Plan::default();
    prepare(&plan).install(&mut plan, 1.0).unwrap();
    let waiting = prepare(&plan);
    let flight = plan.begin(None).unwrap();
    assert!(waiting.install(&mut plan, 2.0).is_none());
    assert_eq!(plan.take(&flight, vec![id("valid")], |_| true).len(), 1);
    assert!(prepare(&plan).install(&mut plan, 3.0).is_none());
    assert!(plan.current(&flight, &id("valid")));
    plan.finish(&flight, 4.0);
    assert_eq!(plan.rows(false).count(), 1);
}

#[test]
fn a_lookup_error_cannot_publish_a_partial_offer() {
    let mut plan = Plan::default();
    prepare(&plan).install(&mut plan, 1.0).unwrap();
    let stamp = plan.stamp();
    let scan = BootScan::begin(&plan);
    let saved = saved();
    let mut calls = 0;
    let result = scan.prepare(&saved, observation(), |mode| {
        calls += 1;
        if calls == 2 {
            return Err("lookup failed");
        }
        stock(mode)
    });
    assert!(matches!(result, Err("lookup failed")));
    assert!(plan.matches_stamp(&stamp));
    assert_eq!(plan.rows(false).count(), 1);
}
