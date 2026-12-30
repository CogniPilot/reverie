use super::*;

fn ready() -> StartEvidence {
    StartEvidence {
        registered: true,
        stopped: false,
        authorized: true,
        busy: false,
    }
}

#[test]
fn a_start_excludes_changes_and_dispatches_once() {
    use AttachedStartEffect::*;
    let id = vec![0xd800, 42];
    let mut flights = SessionRuntimeFlights::default();
    let first = flights.claim_start(id.clone(), &ready()).unwrap();
    assert_eq!(
        flights.claim_start(id.clone(), &ready()),
        Err(StartStatus::Busy)
    );
    assert_eq!(flights.claim_change(id.clone()), None);
    let driver = flights.reserve_start_driver(&id, first).unwrap();
    let turns: Vec<_> = driver.take_turns().unwrap().collect();
    assert_eq!(
        turns.iter().map(Turn::effect).collect::<Vec<_>>(),
        [PrepareListeners, Launch, Record, Persist, Announce, Publish]
    );
    assert!(flights.reserve_start_driver(&id, first).is_none());
    assert!(!flights.authorize_start_turn(&id, first, &turns[1], &ready()));
    assert!(flights.authorize_start_turn(&id, first, &turns[0], &ready()));
    assert!(flights.authorize_start_turn(&id, first, &turns[1], &ready()));
    assert!(!flights.authorize_start_turn(&id, first, &turns[1], &ready()));
    let busy = StartEvidence {
        busy: true,
        ..ready()
    };
    assert_eq!(flights.observe_start(&id, first, &busy), StartStatus::Ready);
    for turn in &turns[2..] {
        assert!(flights.authorize_start_turn(&id, first, turn, &busy));
        assert!(!flights.authorize_start_turn(&id, first, turn, &busy));
    }
    assert!(flights.release(&id, first));
    let second = flights.claim_change(id.clone()).unwrap();
    assert!(!flights.authorize_start_turn(&id, second, &turns[2], &ready()));
    assert!(!flights.release(&id, first));
    assert_eq!(flights.current(&id), Some(second));
}

#[test]
fn losing_registration_after_dispatch_blocks_every_remaining_publication() {
    let id = vec![13];
    for boundary in 2..6 {
        let mut flights = SessionRuntimeFlights::default();
        let claim = flights.claim_start(id.clone(), &ready()).unwrap();
        let driver = flights.reserve_start_driver(&id, claim).unwrap();
        let turns: Vec<_> = driver.take_turns().unwrap().collect();
        for turn in &turns[..boundary] {
            assert!(flights.authorize_start_turn(&id, claim, turn, &ready()));
        }
        let changed = StartEvidence {
            registered: false,
            ..ready()
        };
        assert!(!flights.authorize_start_turn(&id, claim, &turns[boundary], &changed));
        for turn in &turns[boundary..] {
            assert!(!flights.authorize_start_turn(&id, claim, turn, &ready()));
        }
        assert_eq!(
            flights.start_outcome(&id, claim),
            Some(StartOutcome {
                status: StartStatus::Changed,
                dispatched: true
            })
        );
        assert!(flights.release(&id, claim));
    }
}

#[test]
fn a_refused_start_cannot_reacquire_authority() {
    let id = vec![12];
    let mut flights = SessionRuntimeFlights::default();
    let stopped = StartEvidence {
        stopped: true,
        ..ready()
    };
    assert_eq!(
        flights.claim_start(id.clone(), &stopped),
        Err(StartStatus::Stopped)
    );
    let claim = flights.claim_start(id.clone(), &ready()).unwrap();
    let driver = flights.reserve_start_driver(&id, claim).unwrap();
    let turns: Vec<_> = driver.take_turns().unwrap().collect();
    assert!(flights.authorize_start_turn(&id, claim, &turns[0], &ready()));
    let busy = StartEvidence {
        busy: true,
        ..ready()
    };
    assert!(!flights.authorize_start_turn(&id, claim, &turns[1], &busy));
    assert!(!flights.authorize_start_turn(&id, claim, &turns[1], &ready()));
    assert_eq!(
        flights.start_outcome(&id, claim),
        Some(StartOutcome {
            status: StartStatus::Busy,
            dispatched: false
        })
    );
    assert!(flights.release(&id, claim));
    let next = flights.claim_start(id.clone(), &ready()).unwrap();
    let driver = flights.reserve_start_driver(&id, next).unwrap();
    let next_turns: Vec<_> = driver.take_turns().unwrap().collect();
    assert!(!flights.authorize_start_turn(&id, next, &turns[0], &stopped));
    assert!(flights.authorize_start_turn(&id, next, &next_turns[0], &ready()));
    assert!(flights.authorize_start_turn(&id, next, &next_turns[1], &ready()));
    let revoked = StartEvidence {
        authorized: false,
        ..ready()
    };
    assert!(!flights.authorize_start_turn(&id, next, &next_turns[2], &revoked));
    assert!(!flights.authorize_start_turn(&id, next, &next_turns[2], &ready()));
    assert_eq!(
        flights.start_outcome(&id, next),
        Some(StartOutcome {
            status: StartStatus::Forbidden,
            dispatched: true
        })
    );
}

#[test]
fn a_recipe_change_orders_durable_intent_and_keeps_its_original_launch_receipt() {
    use RuntimeChangeEffect::*;
    let id = vec![0xd800, 67];
    let mut flights = SessionRuntimeFlights::default();
    let (claim, launch) = flights.claim_recipe(id.clone(), true).unwrap();
    assert!(flights.claim_start(id.clone(), &ready()).is_err());
    let driver = flights.reserve_recipe_driver(&id, claim).unwrap();
    let turns: Vec<_> = driver.take_turns().unwrap().collect();
    assert_eq!(
        turns.iter().map(Turn::effect).collect::<Vec<_>>(),
        [ClaimIntent, Configure, StartDetached, Persist, Notify]
    );
    assert!(!flights.authorize_recipe_turn(&id, claim, &turns[2], true));
    for turn in &turns[..2] {
        assert!(flights.authorize_recipe_turn(&id, claim, turn, true));
    }
    assert!(!launch.issued());
    assert!(flights.authorize_recipe_turn(&id, claim, &turns[2], true));
    assert!(launch.issued());
    assert!(!flights.authorize_recipe_turn(&id, claim, &turns[2], true));
    assert!(flights.release(&id, claim));
    let (replacement, replacement_launch) = flights.claim_recipe(id.clone(), false).unwrap();
    assert!(!flights.authorize_recipe_turn(&id, replacement, &turns[3], true));
    assert!(!replacement_launch.issued());
    assert!(launch.issued());
}

#[test]
fn a_revoked_recipe_change_cannot_launch_or_publish_if_permission_returns() {
    use RuntimeChangeEffect::*;
    let id = vec![73];
    let mut flights = SessionRuntimeFlights::default();
    let (claim, launch) = flights.claim_recipe(id.clone(), false).unwrap();
    let driver = flights.reserve_recipe_driver(&id, claim).unwrap();
    let turns: Vec<_> = driver.take_turns().unwrap().collect();
    assert_eq!(turns[2].effect(), RestartAttached);
    assert!(flights.authorize_recipe_turn(&id, claim, &turns[0], true));
    assert!(flights.authorize_recipe_turn(&id, claim, &turns[1], true));
    assert!(!flights.authorize_recipe_turn(&id, claim, &turns[2], false));
    assert!(!flights.authorize_recipe_turn(&id, claim, &turns[2], true));
    assert!(!flights.authorize_recipe_turn(&id, claim, &turns[3], true));
    assert!(!launch.issued());
}
