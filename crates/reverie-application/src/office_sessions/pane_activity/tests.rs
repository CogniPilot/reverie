use super::*;
use std::time::Duration;

#[test]
fn only_the_original_shared_probe_can_settle_its_listeners() {
    let mut owner = PaneOwner::default();
    let first = owner.begin_probe(100).unwrap();
    assert!(!owner.share_probe(first + 1));
    assert!(owner.share_probe(first));
    assert!(!owner.share_probe(first));
    assert_eq!(owner.join_probe(), Some(first));
    assert!(!owner.settle_probe(first + 1));
    assert_eq!(owner.join_probe(), Some(first));
    assert!(
        owner
            .complete_probe(first, Some(false), Some("watching".into()))
            .unwrap()
    );
    assert!(owner.settle_probe(first));
    assert!(!owner.probe_in_flight());
    assert_eq!(owner.probe_working(), Some(false));
    assert_eq!(owner.watching(), Some("watching"));
}

#[test]
fn discarded_and_superseded_probes_do_not_publish_into_the_replacement() {
    let mut owner = PaneOwner::default();
    let old = owner.begin_probe(100).unwrap();
    assert!(owner.share_probe(old));
    assert_eq!(owner.discard_reads(), Some(old));
    let replacement = owner.begin_probe(100).unwrap();
    assert!(owner.share_probe(replacement));
    assert_eq!(
        owner.complete_probe(old, Some(true), Some("stale".into())),
        None
    );
    assert!(!owner.settle_probe(old));
    assert_eq!(owner.join_probe(), Some(replacement));
    assert_eq!(owner.complete_probe(replacement, None, None), Some(false));
    assert!(owner.settle_probe(replacement));
}

#[tokio::test(start_paused = true)]
async fn idle_timers_keep_original_cancellation_and_require_current_quiet_evidence() {
    let mut owner = PaneOwner::default();
    assert!(owner.note_working());
    let scheduled = owner.composer_seen().unwrap();
    assert!(owner.composer_seen().is_none());
    let deadline = owner.deadline(scheduled.id()).unwrap();
    tokio::time::advance(Duration::from_millis(scheduled.delay_ms())).await;
    assert!(deadline.wait().await);
    let retry = owner.elapsed(scheduled.id(), 1500, 2000).unwrap();
    assert_eq!(retry.action, IdleAction::Recheck);
    let retry = retry.next.unwrap();
    let canceled = owner.deadline(retry.id()).unwrap();
    let _ = owner.discard_reads();
    assert!(!canceled.wait().await);
    assert!(owner.elapsed(retry.id(), 0, 3000).is_none());
    let current = owner.composer_seen().unwrap();
    assert_eq!(
        owner.elapsed(current.id(), 0, 3000).unwrap().action,
        IdleAction::Read
    );
    assert_eq!(
        owner
            .observed(current.id(), true, Some(false), 0, 3000, false)
            .unwrap()
            .action,
        IdleAction::AnnounceIdle
    );
}
