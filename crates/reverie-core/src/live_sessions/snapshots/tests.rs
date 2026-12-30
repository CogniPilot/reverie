use super::{LiveSessions, SNAPSHOT_DELAY, SnapshotQueue};
use crate::live_sessions::test_session;
use std::{
    rc::Rc,
    time::{Duration, Instant},
};

#[test]
fn a_queued_callback_cannot_spend_the_replacement_even_at_the_same_deadline() {
    let mut live = LiveSessions::default();
    let id = vec![7];
    let slot = live.register(test_session(id.clone()), false).unwrap();
    let saves = SnapshotQueue::default();
    let now = Instant::now();
    let cancel = Rc::new(());
    let first = saves
        .schedule(&live, id.clone(), now, Rc::clone(&cancel))
        .unwrap();
    assert_eq!(Rc::strong_count(&cancel), 2);
    let second = saves.schedule(&live, id, now, Rc::clone(&cancel)).unwrap();
    assert_eq!(Rc::strong_count(&cancel), 2);
    let due = now + SNAPSHOT_DELAY;
    assert!(second.take(due - Duration::from_millis(1)).is_none());
    assert!(first.take(due).is_none());
    let ready = second.take(due).unwrap();
    assert_eq!(ready.slot, slot);
    assert!(live.registration_current(&ready.registration));
    assert_eq!(Rc::strong_count(&cancel), 1);
    assert!(second.take(due).is_none());
    assert!(saves.flush().is_empty());
}

#[test]
fn ownership_or_slot_reuse_and_cleanup_each_retire_the_pending_save() {
    let mut live = LiveSessions::default();
    let id = vec![3];
    let session = test_session(id.clone());
    live.register(Rc::clone(&session), false).unwrap();
    let now = Instant::now();
    let due = now + SNAPSHOT_DELAY;
    let saves = SnapshotQueue::default();
    let old = saves.schedule(&live, id.clone(), now, ()).unwrap();
    session.set_owner(Some(vec![1]));
    session.set_owner(None);
    assert!(old.take(due).is_none());
    let removed = saves.schedule(&live, id.clone(), now, ()).unwrap();
    live.remove(&id).unwrap();
    live.register(session, false).unwrap();
    assert!(removed.take(due).is_none());
    let cleaning = saves.schedule(&live, id.clone(), now, ()).unwrap();
    let cleanup = live.claim_cleanup(id.clone(), true).unwrap();
    assert!(saves.schedule(&live, id, now, ()).is_none());
    assert!(live.release_cleanup(&cleanup));
    assert!(saves.flush().is_empty());
    assert!(cleaning.take(due).is_none());
}

#[test]
fn shutdown_drains_current_sessions_once_and_cancellation_is_local() {
    let mut live = LiveSessions::default();
    let now = Instant::now();
    let saves = SnapshotQueue::default();
    let first = live.register(test_session(vec![1]), false).unwrap();
    live.register(test_session(vec![2]), false).unwrap();
    let last = live.register(test_session(vec![3]), false).unwrap();
    let alarms: Vec<_> = (1..=3)
        .map(|id| {
            saves
                .schedule(
                    &live,
                    vec![id],
                    now + Duration::from_millis(u64::from(id)),
                    (),
                )
                .unwrap()
        })
        .collect();
    saves.cancel(&[2]);
    assert_eq!(
        saves
            .flush()
            .into_iter()
            .map(|row| row.slot)
            .collect::<Vec<_>>(),
        [first, last]
    );
    let due = now + Duration::from_secs(1);
    assert!(alarms.iter().all(|alarm| alarm.take(due).is_none()));
    assert!(saves.flush().is_empty());
    let before = saves.schedule(&live, vec![1], now, ()).unwrap();
    saves.clear();
    assert!(before.take(due).is_none());
    let next = saves.schedule(&live, vec![1], now, ()).unwrap();
    drop(saves);
    assert!(next.take(due).is_none());
}
