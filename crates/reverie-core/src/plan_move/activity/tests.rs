use super::Activity;

#[test]
fn an_id_is_exclusive_across_employees_and_operation_types() {
    let activity = Activity::default();
    let pending = activity
        .reserve("move".into(), "first".into(), true)
        .unwrap();
    assert!(
        activity
            .reserve("move".into(), "second".into(), false)
            .is_none()
    );
    assert!(
        activity
            .reserve("other".into(), "first".into(), true)
            .is_none()
    );
    assert!(activity.taking_laptop("first", None));
    assert!(!activity.taking_laptop("first", Some("move")));
    assert!(!activity.taking_laptop("second", None));
    drop(pending);
    assert!(!activity.any());
    assert!(
        activity
            .reserve("move".into(), "second".into(), false)
            .is_some()
    );
}

#[test]
fn taking_over_an_expired_flight_cannot_leave_a_gap_or_reuse_its_ticket() {
    let activity = Activity::default();
    let intent = activity
        .reserve("move".into(), "employee".into(), true)
        .unwrap();
    assert!(intent.settle().is_none());
    let flight = intent.start().unwrap();
    assert!(!intent.current());
    assert!(intent.revoked());
    assert!(activity.running("move"));
    assert!(activity.taking_laptop("employee", Some("move")));
    drop(intent);
    assert!(flight.current());
    assert!(flight.start().is_none());
    let settlement = flight.settle().unwrap();
    assert!(activity.busy("move"));
    assert!(!activity.running("move"));
    assert!(!flight.current());
    assert!(flight.revoked());
    settlement.close();
    let successor = activity
        .reserve("move".into(), "employee".into(), false)
        .unwrap();
    drop(settlement);
    drop(flight);
    assert!(successor.current());
}

#[test]
fn a_completed_flight_can_close_without_revoking_its_published_view() {
    let activity = Activity::default();
    let intent = activity
        .reserve("move".into(), "employee".into(), false)
        .unwrap();
    let flight = intent.start().unwrap();
    flight.close();
    assert!(!flight.current());
    assert!(!flight.revoked());
    assert!(!activity.any());
}

#[test]
fn only_the_current_running_ticket_can_drive_one_flight() {
    let activity = Activity::default();
    let intent = activity
        .reserve("move".into(), "employee".into(), true)
        .unwrap();
    assert!(intent.drive().is_none());
    assert!(intent.drive_retries().is_none());
    let flight = intent.start().unwrap();
    let retry = flight.drive_retries().unwrap();
    assert!(flight.drive_retries().is_none());
    let driver = flight.drive().unwrap();
    assert!(driver.current());
    assert!(flight.drive().is_none());
    drop(driver);
    let driver = flight.drive().unwrap();
    let settlement = flight.settle().unwrap();
    assert!(!driver.current());
    assert!(!retry.current());
    assert!(settlement.drive_retries().is_none());
    assert!(settlement.drive().is_none());
    settlement.close();
    let successor_intent = activity
        .reserve("move".into(), "employee".into(), false)
        .unwrap();
    let successor = successor_intent.start().unwrap();
    let successor_driver = successor.drive().unwrap();
    drop(driver);
    assert!(flight.drive().is_none());
    assert!(successor_driver.current());
    assert!(successor.drive().is_none());
}
