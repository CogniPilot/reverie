use super::*;

fn id(name: &str) -> Option<Vec<u16>> {
    Some(name.encode_utf16().collect())
}

fn admit_creation_dispatch(launches: &mut LaunchFlights, claim: &LaunchClaim, now: f64) {
    let driver = launches.reserve_session_creation(claim, now).unwrap();
    for turn in driver.take_turns().unwrap().take(3) {
        assert!(launches.authorize_launch_turn(claim, &turn, true, now));
        assert!(!launches.authorize_launch_turn(claim, &turn, true, now));
    }
}

#[test]
fn refusing_one_key_does_not_reserve_the_other() {
    let mut launches = LaunchFlights::default();
    let first = launches.claim(id("A"), id("thread"), 0.0).unwrap();
    assert!(matches!(
        launches.claim(id("B"), id("thread"), 0.0),
        Err(Refusal::ThreadBusy)
    ));
    assert!(matches!(
        launches.claim(id("A"), id("free"), 0.0),
        Err(Refusal::EmployeeBusy)
    ));
    assert!(launches.claim(id("B"), id("free"), 0.0).is_ok());
    assert!(launches.release(&first));
}

#[test]
fn expired_preparation_cannot_dispatch_or_erase_successor_keys() {
    let mut launches = LaunchFlights::default();
    let old = launches.claim(id("A"), id("old"), 0.0).unwrap();
    assert!(
        launches
            .reserve_session_creation(&old, PREPARATION_MS)
            .is_none()
    );
    let next = launches.claim(id("A"), id("new"), PREPARATION_MS).unwrap();
    assert!(!launches.release(&old));
    assert_eq!(launches.retain_unconfirmed(&old), Retention::OwnershipLost);
    assert!(launches.claim(None, id("old"), PREPARATION_MS).is_ok());
    admit_creation_dispatch(&mut launches, &next, PREPARATION_MS);
    assert!(
        launches
            .reserve_session_creation(&next, PREPARATION_MS)
            .is_none()
    );
}

#[test]
fn stopping_dispatch_and_unknown_results_survive_preparation_deadline() {
    let mut launches = LaunchFlights::default();
    let later = PREPARATION_MS + 1.0;
    let claim = launches.claim(id("A"), id("thread"), 0.0).unwrap();
    assert!(launches.begin_stop(&claim, 1.0));
    assert!(!launches.release(&claim));
    assert!(launches.reserve_session_creation(&claim, later).is_none());
    assert!(matches!(
        launches.claim(None, id("thread"), later),
        Err(Refusal::ThreadBusy)
    ));
    assert!(launches.finish_stop(&claim));
    admit_creation_dispatch(&mut launches, &claim, later);
    assert!(matches!(
        launches.claim(id("A"), None, later),
        Err(Refusal::EmployeeBusy)
    ));
    assert_eq!(launches.retain_unconfirmed(&claim), Retention::Held);
    assert!(!launches.release(&claim));
    assert!(matches!(
        launches.claim(None, id("thread"), later * 2.0),
        Err(Refusal::ThreadBusy)
    ));
}

#[test]
fn unkeyed_dispatch_is_single_use_and_registry_bound() {
    let mut first = LaunchFlights::default();
    let mut second = LaunchFlights::default();
    let one = first.claim(None, None, 0.0).unwrap();
    let two = second.claim(None, None, 0.0).unwrap();
    assert!(second.reserve_session_creation(&one, 0.0).is_none());
    assert!(!first.release(&two));
    admit_creation_dispatch(&mut first, &one, 0.0);
    assert!(first.reserve_session_creation(&one, 0.0).is_none());
    assert_eq!(first.retain_unconfirmed(&one), Retention::NotApplicable);
    assert!(!first.current(&one, 0.0));
    assert!(second.release(&two));
}

#[test]
fn only_an_owner_can_stop_the_sole_original_holder_once() {
    let mut launches = LaunchFlights::default();
    let claim = launches.claim(id("A"), id("thread"), 0.0).unwrap();
    let original = id("original").unwrap();
    let mut holders = vec![Holder {
        session: original.clone(),
        thread: None,
    }];
    assert_eq!(
        launches.plan_holder(&claim, &holders, Some(&original), true, 0.0),
        HolderDecision::Blocked {
            index: 0,
            owner_only: true
        }
    );
    assert_eq!(
        launches.plan_holder(&claim, &holders, Some(&original), false, 0.0),
        HolderDecision::Stop(0)
    );
    holders.push(Holder {
        session: id("other").unwrap(),
        thread: id("thread"),
    });
    assert_eq!(
        launches.plan_holder(&claim, &holders, Some(&original), false, 0.0),
        HolderDecision::Blocked {
            index: 0,
            owner_only: false
        }
    );
    holders.pop();
    assert!(launches.begin_stop(&claim, 0.0));
    assert!(launches.finish_stop(&claim));
    assert_eq!(
        launches.plan_holder(&claim, &holders, Some(&original), false, 0.0),
        HolderDecision::Blocked {
            index: 0,
            owner_only: false
        }
    );
    assert_eq!(
        launches.plan_holder(&claim, &[], Some(&original), false, 0.0),
        HolderDecision::Ready
    );
}
