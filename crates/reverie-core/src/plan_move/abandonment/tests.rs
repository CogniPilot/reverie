use super::*;
use std::{
    future::{Future, ready},
    pin::pin,
    task::{Context, Poll, Waker},
};

fn key() -> Key {
    Key {
        id: "move".into(),
        employee: "employee".into(),
        owner: Some("owner".into()),
    }
}

fn held() -> Record {
    Record {
        key: key(),
        request_digest: Some("original-request".into()),
        phase: Phase::RecoveryRequired,
        docker: true,
        resource: false,
        owner_abandoned: false,
    }
}

fn closed() -> Record {
    Record {
        phase: Phase::Failed,
        owner_abandoned: true,
        ..held()
    }
}

fn finish_now<F: Future>(future: F) -> F::Output {
    let Poll::Ready(output) = pin!(future).poll(&mut Context::from_waker(Waker::noop())) else {
        panic!("the synthetic effects must settle in the first poll");
    };
    output
}

#[test]
fn holds_the_move_until_a_same_cursor_commit_is_published() {
    let activity = Activity::default();
    let mut ordered = Vec::new();
    let outcome = finish_now(abandon(&activity, &key(), Some(held()), true, |step| {
        ordered.push(step);
        assert!(activity.busy("move"));
        assert!(
            activity
                .reserve("move".into(), "employee".into(), false)
                .is_none()
        );
        ready(Ok::<_, ()>(match step {
            Effect::Read => Evidence::Record(Record {
                phase: Phase::Checking,
                ..held()
            }),
            Effect::ReleaseCandidate | Effect::Publish => Evidence::Acknowledged,
            Effect::Commit => Evidence::Record(closed()),
        }))
    }));
    assert_eq!(outcome, Ok(()));
    assert_eq!(
        ordered,
        [
            Effect::Read,
            Effect::ReleaseCandidate,
            Effect::Commit,
            Effect::Publish
        ]
    );
    assert!(!activity.busy("move"));
}

#[test]
fn reuses_a_durable_lost_acknowledgement_without_stopping_the_candidate_again() {
    let activity = Activity::default();
    let mut ordered = Vec::new();
    let outcome = finish_now(abandon(&activity, &key(), Some(held()), true, |step| {
        ordered.push(step);
        ready(Ok::<_, ()>(match step {
            Effect::Read => Evidence::Record(closed()),
            Effect::Publish => Evidence::Acknowledged,
            _ => panic!("a closed journal cannot authorize a repeat effect"),
        }))
    }));
    assert_eq!(outcome, Ok(()));
    assert_eq!(ordered, [Effect::Read, Effect::Publish]);
}

#[test]
fn replay_of_an_already_published_result_needs_no_effect() {
    let activity = Activity::default();
    let outcome = finish_now(abandon(
        &activity,
        &key(),
        Some(closed()),
        false,
        |_| -> std::future::Ready<Result<Evidence, ()>> {
            panic!("published replay must be read-only")
        },
    ));
    assert_eq!(outcome, Ok(()));
}

#[test]
fn changed_or_terminal_journal_never_reaches_a_candidate() {
    let activity = Activity::default();
    let wrong_request = Record {
        request_digest: Some("other".into()),
        ..held()
    };
    let terminal = Record {
        phase: Phase::Completed,
        ..held()
    };
    let resource = Record {
        resource: true,
        ..held()
    };
    for record in [wrong_request, terminal, resource] {
        let mut evidence = Some(record);
        let outcome = finish_now(abandon(&activity, &key(), Some(held()), true, |step| {
            assert_eq!(step, Effect::Read);
            ready(Ok::<_, ()>(Evidence::Record(evidence.take().unwrap())))
        }));
        assert_eq!(outcome, Err(Failure::JournalChanged));
        assert!(!activity.busy("move"));
    }
}

#[test]
fn uncertain_stop_and_bad_commit_do_not_publish() {
    let activity = Activity::default();
    for stops in [false, true] {
        let outcome = finish_now(abandon(&activity, &key(), Some(held()), true, |step| {
            ready(match step {
                Effect::Read => Ok(Evidence::Record(held())),
                Effect::ReleaseCandidate if !stops => Err("Stop unconfirmed"),
                Effect::ReleaseCandidate => Ok(Evidence::Acknowledged),
                Effect::Commit if stops => Ok(Evidence::Record(held())),
                _ => panic!("a failed stop or unconfirmed commit cannot publish"),
            })
        }));
        assert_eq!(
            outcome,
            if stops {
                Err(Failure::Unconfirmed)
            } else {
                Err(Failure::Effect("Stop unconfirmed"))
            }
        );
        assert!(!activity.busy("move"));
    }
}

#[test]
fn another_owner_and_a_busy_move_are_refused_before_any_effect() {
    let activity = Activity::default();
    let _lease = activity
        .reserve("move".into(), "employee".into(), false)
        .unwrap();
    let wrong = Key {
        owner: Some("other-owner".into()),
        ..key()
    };
    let effect = |_| -> std::future::Ready<Result<Evidence, ()>> {
        panic!("refused request must have no effects")
    };
    assert_eq!(
        finish_now(abandon(&activity, &wrong, Some(held()), true, effect)),
        Err(Failure::Unknown)
    );
    assert_eq!(
        finish_now(abandon(&activity, &key(), Some(held()), true, effect)),
        Err(Failure::Busy)
    );
}
