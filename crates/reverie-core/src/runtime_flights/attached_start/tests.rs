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
fn prompt_excludes_other_starts_and_changes_through_settlement() {
    let id = vec![0xd800, 42];
    let mut flights = SessionRuntimeFlights::default();
    let first = flights.claim_prompt(id.clone(), &ready()).unwrap();
    assert!(flights.reserve_start_driver(&id, first).is_none());
    for dispatched in [false, true] {
        assert_eq!(
            flights.claim_prompt(id.clone(), &ready()),
            Err(StartStatus::Busy)
        );
        assert_eq!(
            flights.claim_start(id.clone(), &ready()),
            Err(StartStatus::Busy)
        );
        assert!(flights.claim_change(id.clone()).is_none());
        assert!(
            flights
                .claim_recipe(id.clone(), RuntimeAction::RecoverDead)
                .is_none()
        );
        assert!(
            flights
                .claim_selection(id.clone(), SelectionKind::Model)
                .is_none()
        );
        assert_eq!(flights.authorize_prompt(&id, first, &ready()), !dispatched);
    }
    let active = StartEvidence {
        busy: true,
        ..ready()
    };
    assert_eq!(
        flights.observe_start(&id, first, &active),
        StartStatus::Ready
    );
    assert!(flights.release(&id, first));
    let second = flights.claim_start(id.clone(), &ready()).unwrap();
    assert!(!flights.authorize_prompt(&id, second, &ready()));
    assert!(!flights.release(&id, first));
    assert!(flights.reserve_start_driver(&id, second).is_some());
}

#[test]
fn a_denied_prompt_cannot_launch_after_recovery_or_steal_a_later_claim() {
    let id = vec![7];
    let mut flights = SessionRuntimeFlights::default();
    for (evidence, status) in [
        (
            StartEvidence {
                stopped: true,
                ..ready()
            },
            StartStatus::Stopped,
        ),
        (
            StartEvidence {
                registered: false,
                ..ready()
            },
            StartStatus::Changed,
        ),
        (
            StartEvidence {
                authorized: false,
                ..ready()
            },
            StartStatus::Forbidden,
        ),
        (
            StartEvidence {
                busy: true,
                ..ready()
            },
            StartStatus::Busy,
        ),
    ] {
        assert_eq!(flights.claim_prompt(id.clone(), &evidence), Err(status));
        let original = flights.claim_prompt(id.clone(), &ready()).unwrap();
        assert!(!flights.authorize_prompt(&id, original, &evidence));
        assert_eq!(flights.observe_start(&id, original, &ready()), status);
        assert!(!flights.authorize_prompt(&id, original, &ready()));
        assert!(flights.release(&id, original));
        let next = flights.claim_prompt(id.clone(), &ready()).unwrap();
        assert!(!flights.authorize_prompt(&id, original, &ready()));
        assert!(flights.authorize_prompt(&id, next, &ready()));
        assert!(flights.release(&id, next));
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
    let (claim, launch) = flights
        .claim_recipe(id.clone(), RuntimeAction::StartDetached)
        .unwrap();
    assert!(flights.claim_start(id.clone(), &ready()).is_err());
    let driver = flights.reserve_recipe_driver(&id, claim).unwrap();
    let turns: Vec<_> = driver.take_turns().unwrap().collect();
    assert_eq!(
        turns.iter().map(Turn::effect).collect::<Vec<_>>(),
        [
            ClaimIntent,
            Configure,
            SetMuxMode,
            Pin,
            StartDetached,
            Register,
            PrepareListeners,
            Persist,
            SaveRuntime,
            Project,
            Notify,
            Complete
        ]
    );
    assert!(!flights.authorize_recipe_turn(&id, claim, &turns[4], true, None));
    for turn in &turns[..4] {
        assert!(flights.authorize_recipe_turn(&id, claim, turn, true, None));
    }
    assert!(!launch.issued());
    assert!(flights.authorize_recipe_turn(&id, claim, &turns[4], true, None));
    assert!(launch.issued());
    assert!(!flights.authorize_recipe_turn(&id, claim, &turns[4], true, None));
    assert!(flights.release(&id, claim));
    let (replacement, replacement_launch) = flights
        .claim_recipe(id.clone(), RuntimeAction::RestartAttached)
        .unwrap();
    assert!(!flights.authorize_recipe_turn(&id, replacement, &turns[5], true, None));
    assert!(!replacement_launch.issued());
    assert!(launch.issued());
}

#[test]
fn a_revoked_recipe_change_cannot_launch_or_publish_if_permission_returns() {
    use RuntimeChangeEffect::*;
    let id = vec![73];
    let mut flights = SessionRuntimeFlights::default();
    let (claim, launch) = flights
        .claim_recipe(id.clone(), RuntimeAction::RestartAttached)
        .unwrap();
    let driver = flights.reserve_recipe_driver(&id, claim).unwrap();
    let turns: Vec<_> = driver.take_turns().unwrap().collect();
    assert_eq!(turns[4].effect(), RestartAttached);
    for turn in &turns[..4] {
        assert!(flights.authorize_recipe_turn(&id, claim, turn, true, None));
    }
    assert!(!flights.authorize_recipe_turn(&id, claim, &turns[4], false, None));
    assert!(!flights.authorize_recipe_turn(&id, claim, &turns[4], true, None));
    assert!(!flights.authorize_recipe_turn(&id, claim, &turns[5], true, None));
    assert!(!launch.issued());
}

fn original_pane() -> RecoveryEvidence {
    RecoveryEvidence {
        original_pane: true,
        running_tasks: false,
        stop_pending: false,
    }
}

#[test]
fn dead_recovery_requires_the_same_unoccupied_pane_until_dispatch() {
    let mut flights = SessionRuntimeFlights::default();
    let id = vec![12];
    for invalid in [
        None,
        Some(RecoveryEvidence {
            original_pane: false,
            ..original_pane()
        }),
        Some(RecoveryEvidence {
            running_tasks: true,
            ..original_pane()
        }),
        Some(RecoveryEvidence {
            stop_pending: true,
            ..original_pane()
        }),
    ] {
        for index in 0..=1 {
            let (claim, launch) = flights
                .claim_recipe(id.clone(), RuntimeAction::RecoverDead)
                .unwrap();
            assert!(flights.claim_change(id.clone()).is_none());
            let driver = flights.reserve_recipe_driver(&id, claim).unwrap();
            assert!(flights.reserve_recipe_driver(&id, claim).is_none());
            let turns: Vec<_> = driver.take_turns().unwrap().collect();
            for turn in &turns[..index] {
                assert!(flights.authorize_recipe_turn(
                    &id,
                    claim,
                    turn,
                    true,
                    Some(&original_pane())
                ));
            }
            assert!(!flights.authorize_recipe_turn(
                &id,
                claim,
                &turns[index],
                true,
                invalid.as_ref()
            ));
            for turn in &turns[index..] {
                assert!(!flights.authorize_recipe_turn(
                    &id,
                    claim,
                    turn,
                    true,
                    Some(&original_pane())
                ));
            }
            assert!(!launch.issued());
            assert!(flights.release(&id, claim));
        }
    }
}

#[test]
fn dead_recovery_never_reconfigures_and_a_successful_respawn_can_replace_the_dead_process() {
    use RuntimeChangeEffect::*;
    let mut flights = SessionRuntimeFlights::default();
    let (claim, launch) = flights
        .claim_recipe(vec![4], RuntimeAction::RecoverDead)
        .unwrap();
    let driver = flights.reserve_recipe_driver(&[4], claim).unwrap();
    let turns: Vec<_> = driver.take_turns().unwrap().collect();
    assert_eq!(
        turns.iter().map(Turn::effect).collect::<Vec<_>>(),
        [
            ClaimIntent,
            RecoverDead,
            Persist,
            SaveRuntime,
            Project,
            Notify,
            Complete
        ]
    );
    for (index, turn) in turns.iter().enumerate() {
        let evidence = (index < 2).then(original_pane);
        assert!(flights.authorize_recipe_turn(&[4], claim, turn, true, evidence.as_ref()));
        assert_eq!(launch.issued(), index >= 1);
        assert!(turn.acknowledge(true));
        assert_eq!(launch.committed(), index >= 4);
    }
}

#[test]
fn every_runtime_publication_step_rechecks_the_original_authority() {
    use RuntimeAction::*;
    for action in [StartDetached, RestartAttached, RecoverDead] {
        for remaining in 1..=5 {
            let mut flights = SessionRuntimeFlights::default();
            let (claim, launch) = flights.claim_recipe(vec![42], action).unwrap();
            let driver = flights.reserve_recipe_driver(&[42], claim).unwrap();
            let turns: Vec<_> = driver.take_turns().unwrap().collect();
            let (ok, revoked) = turns.split_at(turns.len() - remaining);
            for turn in ok {
                assert!(flights.authorize_recipe_turn(
                    &[42],
                    claim,
                    turn,
                    true,
                    Some(&original_pane())
                ));
                assert!(turn.acknowledge(true));
            }
            assert!(launch.issued());
            assert!(!flights.authorize_recipe_turn(&[42], claim, &revoked[0], false, None));
            assert_eq!(launch.committed(), remaining < 3);
            for turn in revoked {
                assert!(!flights.authorize_recipe_turn(&[42], claim, turn, true, None));
            }
        }
    }
}

#[test]
fn an_unconfirmed_dispatch_can_only_preserve_the_attempt_once() {
    use RuntimeChangeEffect::*;
    for action in [
        RuntimeAction::StartDetached,
        RuntimeAction::RestartAttached,
        RuntimeAction::RecoverDead,
    ] {
        let mut flights = SessionRuntimeFlights::default();
        let (claim, launch) = flights.claim_recipe(vec![8], action).unwrap();
        let driver = flights.reserve_recipe_driver(&[8], claim).unwrap();
        let mut turns = driver.take_turns().unwrap();
        assert!(flights.retain_recipe_dispatch(&[8], claim).is_none());
        for turn in turns.by_ref() {
            assert!(flights.authorize_recipe_turn(
                &[8],
                claim,
                &turn,
                true,
                Some(&original_pane())
            ));
            assert!(flights.retain_recipe_dispatch(&[8], claim).is_none());
            if launch.issued() {
                assert!(turn.acknowledge(false));
                break;
            }
            assert!(turn.acknowledge(true));
        }
        let hold = flights.retain_recipe_dispatch(&[8], claim).unwrap();
        assert!(flights.retain_recipe_dispatch(&[8], claim).is_none());
        assert!(!flights.authorize_recipe_turn(&[8], claim, &turns.next().unwrap(), true, None));
        let retained: Vec<_> = hold.take_turns().unwrap().collect();
        let expected: &[_] = if action == RuntimeAction::RecoverDead {
            &[Persist, Complete]
        } else {
            &[Persist, Project, Notify, Complete]
        };
        assert_eq!(
            retained.iter().map(Turn::effect).collect::<Vec<_>>(),
            expected
        );
        assert!(flights.authorize_recipe_turn(&[8], claim, &retained[0], true, None));
        assert!(!launch.committed());
        assert!(!flights.authorize_recipe_turn(&[8], claim, &retained[1], false, None));
        assert!(!flights.authorize_recipe_turn(&[8], claim, &retained[1], true, None));
        assert!(flights.retain_recipe_dispatch(&[8], claim).is_none());
    }
}

#[test]
fn confirmed_launch_cannot_be_reclassified_by_a_later_failed_save() {
    let mut flights = SessionRuntimeFlights::default();
    let (claim, _) = flights
        .claim_recipe(vec![2], RuntimeAction::RestartAttached)
        .unwrap();
    let driver = flights.reserve_recipe_driver(&[2], claim).unwrap();
    for turn in driver.take_turns().unwrap() {
        assert!(flights.authorize_recipe_turn(&[2], claim, &turn, true, None));
        if turn.effect() == RuntimeChangeEffect::Persist {
            assert!(turn.acknowledge(false));
            break;
        }
        assert!(turn.acknowledge(true));
    }
    assert!(flights.retain_recipe_dispatch(&[2], claim).is_none());
}

#[test]
fn a_failed_or_missing_save_cannot_commit_or_reach_observers() {
    use RuntimeChangeEffect::*;
    for reply in [None, Some(false)] {
        let mut flights = SessionRuntimeFlights::default();
        let (claim, launch) = flights
            .claim_recipe(vec![55], RuntimeAction::RestartAttached)
            .unwrap();
        let driver = flights.reserve_recipe_driver(&[55], claim).unwrap();
        for turn in driver.take_turns().unwrap() {
            let allowed = flights.authorize_recipe_turn(&[55], claim, &turn, true, None);
            let expected = match turn.effect() {
                SaveRuntime => reply,
                Project | Notify | Complete => {
                    assert!(!allowed && !launch.committed());
                    continue;
                }
                _ => Some(true),
            };
            assert!(allowed);
            if let Some(value) = expected {
                assert!(turn.acknowledge(value));
            }
            assert!(!launch.committed());
        }
    }
}
