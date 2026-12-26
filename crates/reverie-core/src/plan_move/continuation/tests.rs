use super::*;
use std::{
    cell::{Cell, RefCell},
    future::{Future, Ready as Immediate, ready},
    pin::pin,
    task::{Context, Poll, Waker},
};

fn target() -> Target {
    Target {
        old_session: "source".into(),
        new_session: Some("destination".into()),
        account: "target-plan".into(),
    }
}

fn record(phase: Phase, dispatch_issued: bool) -> Observation {
    Observation {
        original: Original {
            id: "move".into(),
            employee: "worker".into(),
            owner: Some("owner".encode_utf16().collect()),
            from_account: "source-plan".into(),
            target: target(),
            request_digest: Some("request".into()),
            seed_digest: Some("seed".into()),
        },
        phase,
        dispatch_issued,
    }
}

fn scope() -> (String, Option<Vec<u16>>) {
    ("move".into(), Some("owner".encode_utf16().collect()))
}

fn complete<F: Future>(future: F) -> F::Output {
    let Poll::Ready(result) = pin!(future).poll(&mut Context::from_waker(Waker::noop())) else {
        panic!("synthetic effects all complete synchronously");
    };
    result
}

#[test]
fn the_journal_read_excludes_laptop_preparation_and_selects_from_the_durable_receipt() {
    let activity = Activity::default();
    let first = record(Phase::RecoveryRequired, false);
    let result = complete(admit(
        &activity,
        scope(),
        target(),
        Some(first),
        false,
        true,
        || {
            assert!(activity.busy("move"));
            assert!(
                activity
                    .reserve("other".into(), "worker".into(), true)
                    .is_none()
            );
            ready(Ok::<_, ()>(record(Phase::Stopping, true)))
        },
    ))
    .unwrap();
    assert!(activity.running("move"));
    assert_eq!(result.phase, Phase::RecoveryRequired);
    assert_eq!(result.mode, Mode::Adopt);
    drop(result);
    assert!(!activity.busy("move"));
}

#[test]
fn no_scope_or_target_mismatch_reads_the_private_journal() {
    let activity = Activity::default();
    let read =
        || -> Immediate<Result<Observation, ()>> { panic!("unadmitted recovery cannot read") };
    let wrong = ("move".into(), Some("other".encode_utf16().collect()));
    let initial = || Some(record(Phase::RecoveryRequired, false));
    let result = complete(admit(
        &activity,
        wrong,
        target(),
        initial(),
        false,
        true,
        read,
    ));
    assert!(matches!(result, Err(Failure::Missing)));
    let wrong = Target {
        account: "different-plan".into(),
        ..target()
    };
    let result = complete(admit(
        &activity,
        scope(),
        wrong,
        initial(),
        false,
        true,
        read,
    ));
    assert!(matches!(result, Err(Failure::TargetChanged)));
    assert!(!activity.any());
}

#[test]
fn a_changed_seed_and_a_regressed_completed_journal_cannot_start() {
    let activity = Activity::default();
    let mut disk = record(Phase::RecoveryRequired, false);
    disk.original.seed_digest = Some("replacement-seed".into());
    let initial = record(Phase::RecoveryRequired, false);
    let result = complete(admit(
        &activity,
        scope(),
        target(),
        Some(initial),
        false,
        true,
        || ready(Ok::<_, ()>(disk)),
    ));
    assert!(matches!(result, Err(Failure::JournalChanged)));
    let initial = record(Phase::Completed, true);
    let result = complete(admit(
        &activity,
        scope(),
        target(),
        Some(initial),
        true,
        true,
        || ready(Ok::<_, ()>(record(Phase::RecoveryRequired, true))),
    ));
    assert!(matches!(result, Err(Failure::CompletionChanged)));
    assert!(!activity.any());
}

fn lost() -> Reply<()> {
    Reply::Attempt(Attempt {
        phase: Phase::RecoveryRequired,
        error: Some("DOCKER_RESOURCE_PROBE_DEADLINE".into()),
        retirement: None,
    })
}

fn done() -> Reply<()> {
    Reply::Attempt(Attempt {
        phase: Phase::Completed,
        error: None,
        retirement: Some(()),
    })
}

#[test]
fn retry_reads_the_recovery_receipt_and_never_launches_an_already_issued_provider() {
    let queue = RefCell::new(
        vec![
            (Action::Run(Mode::New), lost()),
            (Action::Backoff(3000), Reply::Waited),
            (
                Action::Read,
                Reply::Journal(record(Phase::RecoveryRequired, true)),
            ),
            (Action::Run(Mode::Adopt), done()),
        ]
        .into_iter(),
    );
    let original = record(Phase::Waiting, false).original;
    let result = complete(retry_original(
        &original,
        Mode::New,
        || true,
        |step| {
            let (wanted, reply) = queue.borrow_mut().next().unwrap();
            assert_eq!(step, wanted);
            ready(Ok::<_, ()>(reply))
        },
    ));
    assert_eq!(result, Ok(Some(())));
    assert!(queue.borrow_mut().next().is_none());
}

#[test]
fn retry_never_reads_after_revocation_and_never_dispatches_a_changed_request() {
    let active = Cell::new(true);
    let original = record(Phase::Waiting, false).original;
    let result = complete(retry_original(
        &original,
        Mode::New,
        || active.get(),
        |step| {
            ready(Ok::<_, ()>(match step {
                Action::Run(Mode::New) => lost(),
                Action::Backoff(_) => {
                    active.set(false);
                    Reply::Waited
                }
                _ => panic!("the running recovery was withdrawn during backoff"),
            }))
        },
    ));
    assert_eq!(result, Ok(None));

    let result = complete(retry_original(
        &original,
        Mode::New,
        || true,
        |step| {
            ready(Ok::<_, ()>(match step {
                Action::Run(Mode::New) => lost(),
                Action::Backoff(_) => Reply::Waited,
                Action::Read => {
                    let mut disk = record(Phase::RecoveryRequired, true);
                    disk.original.employee = "different-worker".into();
                    Reply::Journal(disk)
                }
                _ => panic!("a foreign journal is not dispatch authority"),
            }))
        },
    ));
    assert_eq!(result, Err(RetryFailure::JournalChanged));
}

#[test]
fn retry_exhaustion_performs_six_reads_and_holds_after_the_seventh_attempt() {
    let runs = Cell::new(0);
    let reads = Cell::new(0);
    let original = record(Phase::Waiting, false).original;
    let result = complete(retry_original(
        &original,
        Mode::New,
        || true,
        |step| {
            ready(Ok::<_, ()>(match step {
                Action::Run(_) => {
                    runs.set(runs.get() + 1);
                    lost()
                }
                Action::Backoff(delay) => {
                    assert_eq!(delay, 3000 * runs.get());
                    Reply::Waited
                }
                Action::Read => {
                    reads.set(reads.get() + 1);
                    Reply::Journal(record(Phase::RecoveryRequired, false))
                }
            }))
        },
    ));
    assert_eq!(result, Ok(None));
    assert_eq!((runs.get(), reads.get()), (7, 6));
}
