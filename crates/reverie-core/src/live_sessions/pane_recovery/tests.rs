use super::*;
use crate::live_sessions::{AdoptionEffect, test_session};

fn boot(sessions: &mut LiveSessions, ids: &[Id], plan: impl Fn(usize) -> Plan) -> Recovery {
    Recovery::begin(sessions, ids, ids, plan).unwrap()
}

fn publish(slot: &mut PaneAdoption, sessions: &mut LiveSessions, id: Id, confirm: bool) {
    let driver = slot.reserve_driver().unwrap();
    for turn in driver.take_turns().unwrap() {
        assert!(slot.authorize(&turn, sessions, true, true));
        if turn.effect() == AdoptionEffect::Publish {
            slot.publish(sessions, true, test_session(id.clone()))
                .unwrap();
        }
        if turn.effect() != AdoptionEffect::Complete || confirm {
            assert!(turn.acknowledge(true));
        }
    }
}

#[test]
fn reserves_all_panes_before_the_offer_and_requires_each_final_reply() {
    for acknowledged in [true, false] {
        let mut sessions = LiveSessions::default();
        let ids = [vec![1], vec![2], vec![3]];
        let mut batch = boot(&mut sessions, &ids, |index| match index {
            1 => Plan::Excluded,
            _ => Plan::Restore { saved: index == 0 },
        });
        for id in &ids {
            assert!(sessions.claim_vacancy(id.clone()).is_none());
        }
        let driver = batch.reserve_driver().unwrap();
        assert!(batch.reserve_driver().is_none());
        let mut observed = Vec::new();
        for turn in driver.take_turns().unwrap() {
            assert!(batch.authorize(&turn, &sessions));
            assert!(!batch.authorize(&turn, &sessions));
            observed.push(turn.effect());
            if let Effect::Restore(index) = turn.effect() {
                let slot = batch.adoption_mut(&turn).unwrap();
                publish(
                    slot,
                    &mut sessions,
                    ids[index as usize].clone(),
                    acknowledged || index == 2,
                );
            }
            assert!(turn.acknowledge(true));
            assert!(batch.adoption(&turn).is_none());
        }
        assert_eq!(
            observed,
            [
                Effect::Offer,
                Effect::Restore(0),
                Effect::Restore(2),
                Effect::Hooks,
                Effect::Statistics,
                Effect::Watch,
                Effect::Complete,
            ]
        );
        assert_eq!(batch.finish(&mut sessions, 3, true), acknowledged);
        assert!(!batch.finish(&mut sessions, 3, true));
        assert!(sessions.claim_vacancy(vec![2]).is_some());
        assert!(sessions.get(&[3]).is_some());
    }
}

#[test]
fn a_disputed_pane_blocks_cleanup_but_does_not_hold_its_neighbour() {
    let mut sessions = LiveSessions::default();
    let mut batch = boot(&mut sessions, &[vec![1], vec![2]], |index| {
        if index == 0 {
            Plan::Disputed
        } else {
            Plan::Restore { saved: false }
        }
    });
    let driver = batch.reserve_driver().unwrap();
    for turn in driver.take_turns().unwrap() {
        assert!(batch.authorize(&turn, &sessions));
        match turn.effect() {
            Effect::Restore(0) => assert!(batch.adoption(&turn).is_none()),
            Effect::Restore(1) => publish(
                batch.adoption_mut(&turn).unwrap(),
                &mut sessions,
                vec![2],
                true,
            ),
            _ => {}
        }
        assert!(turn.acknowledge(true));
    }
    assert!(!batch.finish(&mut sessions, 2, true));
    assert!(!sessions.protects_saved_record(&[1]));
    assert!(sessions.get(&[2]).is_some());
}

#[test]
fn the_offer_must_return_before_start_and_a_cancel_releases_only_the_original_slots() {
    let mut sessions = LiveSessions::default();
    let mut batch = boot(&mut sessions, &[vec![1]], |_| Plan::Restore {
        saved: false,
    });
    let driver = batch.reserve_driver().unwrap();
    let mut turns = driver.take_turns().unwrap();
    let first = turns.next().unwrap();
    let next = turns.next().unwrap();
    assert!(batch.authorize(&first, &sessions));
    assert!(!batch.authorize(&next, &sessions));
    assert!(first.acknowledge(true));
    assert!(!batch.authorize(&next, &sessions));
    assert!(batch.adoption(&next).is_none());
    assert!(!batch.finish(&mut LiveSessions::default(), 1, true));
    assert!(sessions.protects_saved_record(&[1]));
    assert!(!batch.finish(&mut sessions, 1, true));
    assert!(!sessions.protects_saved_record(&[1]));
}

#[test]
fn a_new_registration_or_closed_listener_gate_revokes_a_completed_census() {
    for change in 0..5 {
        let mut sessions = LiveSessions::default();
        sessions.register(test_session(vec![1]), true).unwrap();
        let mut batch = boot(&mut sessions, &[vec![1]], |_| {
            panic!("live rows do not restore")
        });
        let driver = batch.reserve_driver().unwrap();
        for turn in driver.take_turns().unwrap() {
            assert!(batch.authorize(&turn, &sessions));
            if change != 3 || turn.effect() != Effect::Complete {
                assert!(turn.acknowledge(true));
            }
        }
        match change {
            0 => {
                sessions.register(test_session(vec![1]), true).unwrap();
            }
            1 => sessions.stop_listener_setup(),
            _ => {}
        }
        assert!(!batch.finish(&mut sessions, if change == 2 { 2 } else { 1 }, change != 4));
        assert!(sessions.get(&[1]).is_some());
    }
}
