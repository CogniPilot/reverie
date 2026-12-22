use super::*;

const WRITER: Uuid = Uuid::from_u128(42);

fn failure(uncertain: bool) -> Failure {
    Failure {
        code: "STORE_IO".into(),
        uncertain,
        cleanup: Vec::new(),
    }
}

fn queue(json: &str) -> Queue {
    let mut queue = Queue::new(WRITER);
    queue.request(Some(json.into()));
    queue
}

fn incident(queue: &Queue) -> String {
    let StatusKind::Unconfirmed { incident_id, .. } = queue.status().kind else {
        panic!("Expected a hold")
    };
    incident_id
}

fn reserve(queue: &mut Queue, incident: &str) -> Ticket {
    let RepairAdmission::Reserved { ticket } =
        queue.begin_repair(&WRITER.to_string(), incident, true)
    else {
        panic!("Expected the current repair reservation")
    };
    ticket.parse().unwrap()
}

#[test]
fn a_definite_failure_preserves_only_the_latest_snapshot_and_requires_its_retry_ticket() {
    let mut queue = queue("first");
    let first = queue.next_write().unwrap();
    queue.request(Some("middle".into()));
    queue.request(Some("newest".into()));
    assert!(queue.next_write().is_none());
    let first_retry = queue
        .settle(first.ticket, Some(failure(false)))
        .retry
        .unwrap();
    assert_eq!(first_retry.delay_ms, 1_000);
    assert!(queue.next_write().is_none());
    assert!(queue.wake(first_retry.ticket));
    let latest = queue.next_write().unwrap();
    assert_eq!(latest.json.as_ref(), "newest");
    assert!(
        queue
            .settle(first.ticket, Some(failure(true)))
            .notice
            .is_none()
    );
    let second = queue.settle(latest.ticket, Some(failure(false)));
    let second_retry = second.retry.unwrap();
    assert_eq!(second_retry.delay_ms, 2_000);
    assert!(second.notice.is_none());
    assert!(!queue.wake(first_retry.ticket));
    assert!(queue.wake(second_retry.ticket));
    let retry = queue.next_write().unwrap();
    assert_eq!(retry.json.as_ref(), "newest");
    assert_eq!(
        queue.settle(retry.ticket, None).notice.unwrap().kind,
        StatusKind::NoHoldObserved
    );
    assert!(queue.next_write().is_none());
}

#[test]
fn an_incident_can_reserve_a_repair_but_must_join_the_original_active_write() {
    let mut queue = queue("in flight");
    let original = queue.next_write().unwrap();
    queue.request(None);
    let hold = incident(&queue);
    let ticket = reserve(&mut queue, &hold);
    assert!(!queue.capture_repair(ticket, true));
    assert_eq!(
        queue.begin_repair(&WRITER.to_string(), &hold, true),
        RepairAdmission::Busy
    );
    assert!(queue.settle(original.ticket, None).notice.is_none());
    assert!(queue.capture_repair(ticket, true));
    assert!(queue.prepare_repair(ticket, "fresh".into(), true));
    assert!(queue.repair_current(ticket, "fresh", true));
    assert!(!queue.repair_current(ticket, "changed", true));
    assert!(!queue.repair_current(ticket, "fresh", false));
    assert!(matches!(
        queue.settle_repair(ticket, true, false, None),
        RepairResult::Reconciled(_)
    ));
    assert!(queue.next_write().is_none());
}

#[test]
fn observations_during_capture_and_after_issue_fence_the_original_repair() {
    let mut queue = queue("first");
    let first = queue.next_write().unwrap();
    queue.settle(first.ticket, Some(failure(true)));
    let hold = incident(&queue);
    let capture = reserve(&mut queue, &hold);
    assert!(queue.capture_repair(capture, true));
    queue.request(Some("recorded while capturing".into()));
    assert!(!queue.prepare_repair(capture, "obsolete".into(), true));
    assert!(matches!(
        queue.settle_repair(capture, false, false, None),
        RepairResult::Changed
    ));

    let issued = reserve(&mut queue, &hold);
    assert!(queue.capture_repair(issued, true));
    assert!(queue.prepare_repair(issued, "current".into(), true));
    assert!(queue.repair_current(issued, "current", true));
    queue.request(None);
    assert!(matches!(
        queue.settle_repair(issued, true, false, None),
        RepairResult::Unconfirmed(_)
    ));
    assert_eq!(incident(&queue), hold);
    assert_eq!(queue.failure(), Some(&failure(true)));
}

#[test]
fn only_the_current_authorized_receipt_replays_and_it_preserves_the_later_hold() {
    let mut queue = queue("first");
    let first = queue.next_write().unwrap();
    queue.settle(first.ticket, Some(failure(true)));
    let first_incident = incident(&queue);
    let ticket = reserve(&mut queue, &first_incident);
    assert!(queue.capture_repair(ticket, true));
    assert!(queue.prepare_repair(ticket, "fresh".into(), true));
    let RepairResult::Reconciled(receipt) = queue.settle_repair(ticket, true, false, None) else {
        panic!("Expected a receipt")
    };
    assert_eq!(
        queue.begin_repair(&WRITER.to_string(), &first_incident, false),
        RepairAdmission::Changed
    );
    assert_eq!(
        queue.begin_repair(&WRITER.to_string(), &first_incident, true),
        RepairAdmission::Replayed { receipt }
    );
    queue.request(Some("later".into()));
    let later = queue.next_write().unwrap();
    queue.settle(later.ticket, Some(failure(true)));
    assert_ne!(incident(&queue), first_incident);
    assert_eq!(
        queue.begin_repair(&WRITER.to_string(), &first_incident, true),
        RepairAdmission::Changed
    );
    assert_eq!(queue.failure(), Some(&failure(true)));
}
