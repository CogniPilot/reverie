use super::{MainStatePublication, SaveDecision};

fn writer() -> MainStatePublication {
    MainStatePublication::new("state.json".into())
}

fn edit(owner: &mut MainStatePublication, now: f64) {
    let wake = owner.request_save(now).unwrap();
    assert!(!wake.retry);
    assert!((wake.delay_ms - 500.).abs() < f64::EPSILON);
}

fn delayed(owner: &mut MainStatePublication, now: f64, expected: f64) {
    let SaveDecision::Wait(wake) = owner.take_save(now, true) else {
        panic!("expected a pending save at {now}");
    };
    assert!((wake.delay_ms - expected).abs() < f64::EPSILON);
}

#[test]
fn checked_refusal_preserves_the_first_edit_and_never_saves_the_proposed_edit() {
    let mut owner = writer();
    edit(&mut owner, 100.);
    assert!(owner.request_save(250.).is_none());
    owner.stage_checked(None).unwrap();
    assert!(owner.stage_checked(None).is_err());
    assert!(owner.request_save(300.).is_none());
    assert!(matches!(owner.take_save(320., false), SaveDecision::Idle));
    owner.seal_checked(None).unwrap();
    assert!(owner.seal_checked(None).is_err());
    assert!(owner.decline_checked(500.).is_some());
    delayed(&mut owner, 599.9, 1.);
    assert!(matches!(owner.take_save(600., true), SaveDecision::Write));
    assert!(matches!(owner.take_save(600., true), SaveDecision::Idle));

    owner.stage_checked(None).unwrap();
    assert!(owner.request_save(900.).is_none());
    assert!(owner.decline_checked(901.).is_none());
    assert!(matches!(owner.take_save(1_500., false), SaveDecision::Idle));
}

#[test]
fn accepted_checked_snapshot_keeps_only_edits_that_arrived_after_sealing() {
    let mut owner = writer();
    assert!(owner.seal_checked(None).is_err());
    edit(&mut owner, 100.);
    owner.stage_checked(None).unwrap();
    assert!(owner.request_save(400.).is_none());
    owner.seal_checked(None).unwrap();
    assert!(owner.request_save(450.).is_none());
    assert!(!owner.record_acknowledged("{}".into()));
    delayed(&mut owner, 600., 350.);
    assert!(matches!(owner.take_save(950., true), SaveDecision::Write));
}

#[test]
fn a_late_ordinary_result_cannot_erase_a_new_batch_or_let_an_old_timer_flush_it() {
    for accepted in [true, false] {
        let mut owner = writer();
        edit(&mut owner, 0.);
        assert!(matches!(owner.take_save(10., false), SaveDecision::Write));
        edit(&mut owner, 400.);
        if accepted {
            assert!(!owner.record_acknowledged("{}".into()));
        } else {
            let retry = owner.record_failure(450.);
            assert!(!retry.wake.retry);
        }
        delayed(&mut owner, 500., 400.);
        assert!(matches!(owner.take_save(900., true), SaveDecision::Write));
    }
}

#[test]
fn reset_reschedules_a_pending_failure_and_cancellation_revokes_the_entire_batch() {
    let mut owner = writer();
    for now in [100., 200., 300.] {
        assert!(owner.record_failure(now).wake.retry);
    }
    assert!(matches!(
        owner.take_save(301., false),
        SaveDecision::Wait(_)
    ));
    assert!(!owner.reset_retry(400.).unwrap().retry);
    delayed(&mut owner, 401., 499.);
    owner.stage_checked(None).unwrap();
    owner.seal_checked(None).unwrap();
    owner.cancel_saves();
    assert!(owner.reset_retry(402.).is_none());
    assert!(matches!(owner.take_save(4_000., true), SaveDecision::Idle));
}

#[test]
fn no_storm_of_fresh_edits_or_timer_callbacks_can_shorten_the_backoff() {
    let mut owner = writer();
    for now in [0., 10., 20.] {
        assert!(owner.record_failure(now).wake.retry);
    }
    let wake = owner.request_save(30.).unwrap();
    assert!((wake.delay_ms - 1_990.).abs() < f64::EPSILON);
    assert!(owner.request_save(50.).is_none());
    delayed(&mut owner, 530., 1_490.);
    assert!(matches!(
        owner.take_save(540., false),
        SaveDecision::Wait(_)
    ));
    assert!(matches!(owner.take_save(2_020., true), SaveDecision::Write));
}
