use super::{RollbackEvidence, RuntimeAction, RuntimeChangeEffect, RuntimeChangeEffect::*};
use crate::live_sessions::effects::Turn;
use crate::runtime_flights::attached_start::SessionRuntimeFlights;

const ID: &[u16] = &[33];

fn running() -> RollbackEvidence {
    RollbackEvidence {
        published: false,
        originally_stopped: false,
        current: true,
        preserve_recipe: false,
    }
}

fn fail_at(
    action: RuntimeAction,
    effect: RuntimeChangeEffect,
) -> (SessionRuntimeFlights, u32, Turn<RuntimeChangeEffect>) {
    let mut flights = SessionRuntimeFlights::default();
    let (claim, _) = flights.claim_recipe(ID.to_vec(), action).unwrap();
    let driver = flights.reserve_recipe_driver(ID, claim).unwrap();
    let mut turns = driver.take_turns().unwrap();
    loop {
        let turn = turns.next().unwrap();
        assert!(flights.authorize_recipe_turn(ID, claim, &turn, true, None));
        assert!(flights.rollback_recipe(ID, claim, &running()).is_none());
        if turn.effect() == effect {
            assert!(turn.acknowledge(false));
            return (flights, claim, turns.next().unwrap());
        }
        assert!(turn.acknowledge(true));
        assert!(flights.rollback_recipe(ID, claim, &running()).is_none());
    }
}

fn plan(
    action: RuntimeAction,
    failure: RuntimeChangeEffect,
    evidence: RollbackEvidence,
) -> Vec<RuntimeChangeEffect> {
    let (mut flights, claim, pending) = fail_at(action, failure);
    let driver = flights.rollback_recipe(ID, claim, &evidence).unwrap();
    assert!(!flights.authorize_recipe_turn(ID, claim, &pending, true, None));
    assert!(flights.rollback_recipe(ID, claim, &evidence).is_none());
    let mut effects = vec![];
    for turn in driver.take_turns().unwrap() {
        assert!(flights.authorize_recipe_turn(ID, claim, &turn, true, None));
        assert!(turn.acknowledge(true));
        effects.push(turn.effect());
    }
    assert!(flights.rollback_recipe(ID, claim, &evidence).is_none());
    effects
}

#[test]
fn rollback_uses_only_the_original_launch_and_its_registration() {
    let attached = RuntimeAction::RestartAttached;
    let detached = RuntimeAction::StartDetached;
    let restore = [RestoreRecipe, RestorePin, SetMuxMode];
    let persist = [Persist, Complete];
    let expected = |effect: &[RuntimeChangeEffect]| [restore.as_slice(), effect, &persist].concat();
    assert_eq!(plan(attached, Pin, running()), expected(&[]));
    assert_eq!(
        plan(attached, RestartAttached, running()),
        expected(&[RestartOriginal])
    );
    let same = RollbackEvidence {
        preserve_recipe: true,
        ..running()
    };
    assert_eq!(plan(attached, SaveRuntime, same), expected(&[]));
    let stopped = RollbackEvidence {
        originally_stopped: true,
        ..running()
    };
    assert_eq!(
        plan(attached, RestartAttached, stopped),
        expected(&[StopLaunch])
    );
    let revoked = RollbackEvidence {
        current: false,
        ..running()
    };
    assert_eq!(
        plan(attached, SaveRuntime, revoked),
        expected(&[StopLaunch])
    );
    assert_eq!(
        plan(detached, StartDetached, running()),
        expected(&[StopLaunch])
    );
    let published = RollbackEvidence {
        published: true,
        ..running()
    };
    assert_eq!(
        plan(detached, SaveRuntime, published),
        [RestoreRecipe, RestorePin, SetMuxMode, DiscardLaunch]
    );
}

#[test]
fn a_stale_claim_or_registration_revokes_the_rest_of_the_rollback() {
    for lost_at in 0..6 {
        let (mut flights, claim, _) = fail_at(RuntimeAction::RestartAttached, RestartAttached);
        let driver = flights.rollback_recipe(ID, claim, &running()).unwrap();
        let turns: Vec<_> = driver.take_turns().unwrap().collect();
        for turn in &turns[..lost_at] {
            assert!(flights.authorize_recipe_turn(ID, claim, turn, true, None));
            assert!(turn.acknowledge(true));
        }
        assert!(!flights.authorize_recipe_turn(ID, claim, &turns[lost_at], false, None));
        for turn in &turns[lost_at..] {
            assert!(!flights.authorize_recipe_turn(ID, claim, turn, true, None));
        }
        assert!(flights.release(ID, claim));
        let replacement = flights.claim_change(ID.to_vec()).unwrap();
        assert!(!flights.authorize_recipe_turn(ID, replacement, &turns[lost_at], true, None));
    }
}

#[test]
fn a_failed_original_launch_can_only_record_the_attempt_once() {
    let (mut flights, claim, _) = fail_at(RuntimeAction::RestartAttached, RestartAttached);
    let driver = flights.rollback_recipe(ID, claim, &running()).unwrap();
    let mut turns = driver.take_turns().unwrap();
    for turn in turns.by_ref() {
        assert!(flights.authorize_recipe_turn(ID, claim, &turn, true, None));
        if turn.effect() == RestartOriginal {
            assert!(flights.retain_recipe_dispatch(ID, claim).is_none());
            assert!(turn.acknowledge(false));
            break;
        }
        assert!(turn.acknowledge(true));
    }
    assert!(flights.rollback_recipe(ID, claim, &running()).is_none());
    let hold = flights.retain_recipe_dispatch(ID, claim).unwrap();
    assert!(!flights.authorize_recipe_turn(ID, claim, &turns.next().unwrap(), true, None));
    let effects: Vec<_> = hold
        .take_turns()
        .unwrap()
        .map(|turn| turn.effect())
        .collect();
    assert_eq!(effects, [Persist, Complete]);
    assert!(flights.retain_recipe_dispatch(ID, claim).is_none());
}

#[test]
fn a_committed_start_or_a_failed_configuration_cannot_be_rolled_back() {
    for failure in [ClaimIntent, Configure, Project, Notify] {
        let (mut flights, claim, _) = fail_at(RuntimeAction::RestartAttached, failure);
        assert!(flights.rollback_recipe(ID, claim, &running()).is_none());
    }
}
