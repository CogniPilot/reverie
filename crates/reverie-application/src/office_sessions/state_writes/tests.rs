use super::{Admission, StateWrites, Turn};
use tokio::sync::oneshot::{Receiver, error::TryRecvError};

fn queued(writes: &StateWrites) -> Receiver<Turn> {
    let Admission::Waiting(next) = writes.reserve() else {
        panic!("new writer overtook a retained turn");
    };
    next
}

#[test]
fn admission_precedes_polling_and_an_old_release_cannot_skip_a_successor() {
    let writes = StateWrites::default();
    let Admission::Now(mut first) = writes.reserve() else {
        panic!("first writer blocked");
    };
    let mut second = queued(&writes);
    let mut third = queued(&writes);
    assert_eq!(writes.pending(), 3);
    assert!(matches!(third.try_recv(), Err(TryRecvError::Empty)));
    first.release();
    assert!(writes.try_write().is_none());
    let current = second.try_recv().unwrap();
    assert_eq!(writes.pending(), 2);
    first.release();
    drop(first);
    assert!(matches!(third.try_recv(), Err(TryRecvError::Empty)));
    drop(current);
    assert!(writes.try_write().is_none());
    drop(third.try_recv().unwrap());
    assert_eq!(writes.pending(), 0);
}

#[test]
fn reset_and_backup_access_belong_to_the_current_writer_on_one_store() {
    let writes = StateWrites::default();
    let other = StateWrites::default();
    let mut first = writes.try_write().unwrap();
    let independent = other.try_write().unwrap();
    assert!(writes.owns(&first));
    assert!(!other.owns(&first));
    assert!(!writes.owns(&independent));
    assert!(writes.try_write().is_none());
    first.release();
    let current = writes.try_write().unwrap();
    assert!(!writes.owns(&first));
    assert!(writes.owns(&current));
}

#[test]
fn canceled_waiters_before_and_after_handoff_do_not_strand_or_reorder_writes() {
    let writes = StateWrites::default();
    let first = writes.try_write().unwrap();
    for _ in 0..4096 {
        drop(queued(&writes));
    }
    let abandoned = queued(&writes);
    let mut last = queued(&writes);
    drop(first);
    assert_eq!(writes.pending(), 2);
    assert!(matches!(last.try_recv(), Err(TryRecvError::Empty)));
    drop(abandoned);
    let current = last.try_recv().unwrap();
    assert_eq!(writes.pending(), 1);
    assert!(writes.owns(&current));
    drop(current);
    assert!(writes.try_write().is_some());
}
