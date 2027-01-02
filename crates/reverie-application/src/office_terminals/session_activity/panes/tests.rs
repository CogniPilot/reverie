use super::*;
mod submitted;
use reverie_contracts::terminal_lane_v1::{
    document::{PART_UNITS, TransferReply},
    session_activity,
};

fn subject() -> (RequestId, Mutex<SessionActivities>) {
    let handle = RequestId::try_new(1).unwrap();
    let mut subjects = SessionActivities::default();
    subjects
        .read(session_activity::Request::Create {
            handle,
            now: 0.0.into(),
            restored: None,
        })
        .unwrap();
    (handle, Mutex::new(subjects))
}
fn run(subjects: &Mutex<SessionActivities>, handle: RequestId, action: Action) -> Reply {
    dispatch(subjects.lock().unwrap().subject(handle).unwrap(), action).unwrap()
}
fn original(subjects: &Mutex<SessionActivities>, handle: RequestId) -> u32 {
    let Reply::Probe { id: Some(id) } =
        run(subjects, handle, Action::BeginProbe { now: 100.0.into() })
    else {
        panic!()
    };
    id
}
fn outcome(reply: TerminalReply) -> TransferReply {
    let TerminalReply::SessionPane { outcome } = reply else {
        panic!()
    };
    outcome
}
fn unreceived(
    documents: &Mutex<PaneDocuments>,
    subjects: &Mutex<SessionActivities>,
    handle: RequestId,
    action: Action,
) {
    let units: Vec<u16> = serde_json::to_string(&Request { handle, action })
        .unwrap()
        .encode_utf16()
        .collect();
    assert!(
        units.len() <= PART_UNITS,
        "this fixture sends one bounded request part"
    );
    let TransferReply::Upload { handle: document } = outcome(
        answer(
            documents,
            subjects,
            Transfer::Begin {
                units: units.len() as u64,
            },
        )
        .unwrap(),
    ) else {
        panic!()
    };
    answer(
        documents,
        subjects,
        Transfer::Append {
            handle: document,
            offset: 0,
            units,
        },
    )
    .unwrap();
    answer(documents, subjects, Transfer::Commit { handle: document }).unwrap();
    answer(
        documents,
        subjects,
        Transfer::Release {
            handle: document,
            accepted: false,
        },
    )
    .unwrap();
}

#[tokio::test]
async fn rejecting_a_join_result_cannot_cancel_an_already_shared_original() {
    let (handle, subjects) = subject();
    let id = original(&subjects, handle);
    run(&subjects, handle, Action::ShareProbe { id });
    unreceived(&Mutex::default(), &subjects, handle, Action::JoinProbe);
    assert_eq!(
        subjects
            .lock()
            .unwrap()
            .subject(handle)
            .unwrap()
            .pane
            .join_probe(),
        Some(id)
    );
    run(
        &subjects,
        handle,
        Action::ResolveProbe {
            id,
            current: true,
            working: Some(false),
        },
    );
    assert_eq!(
        probe(&subjects, handle, id).await.unwrap(),
        ProbePoll::Complete {
            result: ProbeResult::Observed {
                working: Some(false)
            }
        }
    );
}

#[tokio::test]
async fn unreceived_new_shared_probes_are_canceled_without_reassigning_their_identity() {
    let (handle, subjects) = subject();
    let id = original(&subjects, handle);
    unreceived(
        &Mutex::default(),
        &subjects,
        handle,
        Action::ShareProbe { id },
    );
    assert!(
        !subjects
            .lock()
            .unwrap()
            .subject(handle)
            .unwrap()
            .pane
            .probe_in_flight()
    );
    assert_eq!(
        probe(&subjects, handle, id).await.unwrap(),
        ProbePoll::Complete {
            result: ProbeResult::Unknown
        }
    );
    let Reply::Probe { id: Some(next) } =
        run(&subjects, handle, Action::BeginProbe { now: 2000.0.into() })
    else {
        panic!()
    };
    assert_ne!(next, id);
    run(&subjects, handle, Action::ShareProbe { id: next });
    run(&subjects, handle, Action::CancelProbe { id });
    assert_eq!(
        subjects
            .lock()
            .unwrap()
            .subject(handle)
            .unwrap()
            .pane
            .join_probe(),
        Some(next)
    );
}

#[tokio::test]
async fn late_waiters_read_the_original_verdict_until_its_exact_receipt_is_released() {
    let (handle, subjects) = subject();
    let id = original(&subjects, handle);
    run(&subjects, handle, Action::ShareProbe { id });
    run(
        &subjects,
        handle,
        Action::ResolveProbe {
            id,
            current: true,
            working: None,
        },
    );
    assert_eq!(
        run(&subjects, handle, Action::RejectProbe { id }),
        Reply::Settled { value: false }
    );
    for _ in 0..2 {
        assert_eq!(
            probe(&subjects, handle, id).await.unwrap(),
            ProbePoll::Complete {
                result: ProbeResult::Observed { working: None }
            }
        );
    }
    run(&subjects, handle, Action::ReleaseProbeResult { id });
    assert_eq!(
        probe(&subjects, handle, id).await.unwrap(),
        ProbePoll::Complete {
            result: ProbeResult::Unknown
        }
    );
}
