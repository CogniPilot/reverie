use super::{Displacement, ModelSweep, ModelUse, peer, running};
use crate::live_sessions::{LiveSessions, test_session};

fn selected(model: u16) -> ModelUse {
    ModelUse {
        owner: None,
        ..peer(10, model)
    }
}

fn live() -> LiveSessions {
    let mut sessions = LiveSessions::default();
    sessions.register(test_session(vec![10]), false).unwrap();
    sessions
}

fn finish(sessions: &mut LiveSessions, sweep: ModelSweep, model: u16) -> Vec<Displacement> {
    let readings = [(vec![20], vec![running(9, false), running(model, true)])];
    sessions.finish_model_sweep(sweep, readings.into(), &[selected(30)])
}

fn check(sessions: &mut LiveSessions, model: u16) -> Vec<Displacement> {
    let sweep = sessions.begin_model_sweep(vec![selected(30)]);
    finish(sessions, sweep, model)
}

#[test]
fn a_new_eviction_requires_a_return_to_the_selected_model() {
    let mut sessions = live();
    let first = check(&mut sessions, 40);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].loaded, [40]);
    assert_eq!(first[0].previous, [30]);
    let sweep = sessions.begin_model_sweep(vec![selected(30)]);
    assert!(
        sessions
            .finish_model_sweep(sweep, [].into(), &[selected(30)])
            .is_empty()
    );
    assert!(check(&mut sessions, 45).is_empty());
    assert!(check(&mut sessions, 30).is_empty());
    assert_eq!(check(&mut sessions, 40).len(), 1);
    sessions.begin_model_sweep(vec![]);
    assert_eq!(check(&mut sessions, 40).len(), 1);
}

#[test]
fn replacements_and_owner_round_trips_start_with_fresh_notifications() {
    let mut sessions = live();
    assert_eq!(check(&mut sessions, 40).len(), 1);
    let pending = sessions.begin_model_sweep(vec![selected(30)]);
    let replacement = test_session(vec![10]);
    sessions.register(replacement.clone(), true).unwrap();
    assert!(finish(&mut sessions, pending, 40).is_empty());
    assert_eq!(check(&mut sessions, 40).len(), 1);
    let pending = sessions.begin_model_sweep(vec![selected(30)]);
    replacement.set_owner(Some(vec![1]));
    replacement.set_owner(None);
    assert!(finish(&mut sessions, pending, 40).is_empty());
    assert_eq!(check(&mut sessions, 40).len(), 1);
}

#[test]
fn a_late_read_cannot_clear_a_newer_notice_or_cross_registries() {
    let mut sessions = live();
    let old = sessions.begin_model_sweep(vec![selected(30)]);
    assert_eq!(check(&mut sessions, 40).len(), 1);
    assert!(finish(&mut sessions, old, 30).is_empty());
    assert!(check(&mut sessions, 40).is_empty());
    let pending = sessions.begin_model_sweep(vec![selected(30)]);
    assert!(finish(&mut live(), pending, 40).is_empty());
}

#[test]
fn changing_the_model_or_claiming_cleanup_invalidates_a_pending_read() {
    let mut sessions = live();
    let sweep = sessions.begin_model_sweep(vec![selected(30)]);
    let readings = [(vec![20], vec![running(40, true)])];
    assert!(
        sessions
            .finish_model_sweep(sweep, readings.into(), &[selected(31)])
            .is_empty()
    );
    let pending = sessions.begin_model_sweep(vec![selected(30)]);
    sessions.claim_cleanup(vec![10], true).unwrap();
    assert!(finish(&mut sessions, pending, 40).is_empty());
    let cleaning = sessions.begin_model_sweep(vec![selected(30)]);
    assert_eq!(cleaning.endpoints().count(), 0);
}
