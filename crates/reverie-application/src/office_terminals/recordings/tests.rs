use super::*;
use std::{
    future::{Future, poll_fn},
    pin::pin,
    task::Poll,
};

#[tokio::test]
async fn startup_wait_respects_a_pending_write_and_keeps_the_published_snapshot() {
    let recordings = Recordings::default();
    let waits = super::super::waits::WaitLane::new();
    let RecordingReply::Opened { id } = recordings
        .answer(
            RecordingRequest::Open {
                max_units: 40,
                trim_units: 20,
            },
            &waits,
        )
        .unwrap()
    else {
        panic!("recording did not open");
    };
    let append = |offset, total, text: &str| {
        recordings.answer(
            RecordingRequest::Write {
                id,
                offset,
                total,
                replace: false,
                live: false,
                part: RecordingPart::try_new(text.encode_utf16().collect()).unwrap(),
            },
            &waits,
        )
    };
    assert_eq!(append(0, 5, " \x1b[H❯"), Ok(RecordingReply::Done));
    let RecordingReply::Snapshot { id: snapshot, .. } = recordings
        .answer(RecordingRequest::Snapshot { id }, &waits)
        .unwrap()
    else {
        panic!("recording snapshot did not open");
    };
    assert_eq!(append(0, 2, "x"), Ok(RecordingReply::Done));
    let attempt = arm_startup(&recordings, id, &waits);
    let mut startup = pin!(recordings.await_claude_startup(id, attempt));
    poll_fn(|cx| {
        assert!(startup.as_mut().poll(cx).is_pending());
        Poll::Ready(())
    })
    .await;
    assert_eq!(
        recordings.await_claude_startup(id, attempt).await,
        Err(Refusal::BUSY)
    );
    assert_eq!(append(1, 2, "y"), Ok(RecordingReply::Done));
    assert_eq!(startup.await, Ok(true));
    assert_eq!(
        recordings.answer(RecordingRequest::Size { id }, &waits),
        Ok(RecordingReply::Size {
            length: 3,
            revision: 3,
        })
    );
    let read = |request| match recordings.answer(request, &waits).unwrap() {
        RecordingReply::Read { part } => String::from_utf16(&part.into_units()).unwrap(),
        other => panic!("expected recording read, got {other:?}"),
    };
    assert_eq!(
        read(RecordingRequest::Read {
            id,
            offset: 0,
            limit: 20,
            revision: 3
        }),
        "❯xy"
    );
    assert_eq!(
        read(RecordingRequest::ReadSnapshot {
            id: snapshot,
            offset: 0
        }),
        " \x1b[H❯"
    );
}

fn arm_startup(
    recordings: &Recordings,
    id: RequestId,
    waits: &super::super::waits::WaitLane,
) -> RequestId {
    let RecordingReply::ClaudeStartupArmed { attempt } = recordings
        .answer(RecordingRequest::ArmClaudeStartup { id }, waits)
        .unwrap()
    else {
        panic!("startup wait did not arm");
    };
    attempt
}

#[tokio::test]
async fn startup_replacement_cancels_the_old_wait_and_keeps_new_authority() {
    let recordings = Recordings::default();
    let waits = super::super::waits::WaitLane::new();
    let RecordingReply::Opened { id } = recordings
        .answer(
            RecordingRequest::Open {
                max_units: 40,
                trim_units: 20,
            },
            &waits,
        )
        .unwrap()
    else {
        panic!("recording did not open");
    };
    let first = arm_startup(&recordings, id, &waits);
    let mut startup = pin!(recordings.await_claude_startup(id, first));
    poll_fn(|cx| {
        assert!(startup.as_mut().poll(cx).is_pending());
        Poll::Ready(())
    })
    .await;
    let next = arm_startup(&recordings, id, &waits);
    assert_eq!(startup.await, Err(Refusal::REPLACED));
    assert_eq!(
        recordings.answer(
            RecordingRequest::CancelClaudeStartup { id, attempt: first },
            &waits
        ),
        Ok(RecordingReply::Done)
    );
    assert_eq!(
        recordings.answer(
            RecordingRequest::Write {
                id,
                offset: 0,
                total: 2,
                replace: false,
                live: false,
                part: RecordingPart::try_new(" ❯".encode_utf16().collect()).unwrap(),
            },
            &waits
        ),
        Ok(RecordingReply::Done)
    );
    assert_eq!(recordings.await_claude_startup(id, next).await, Ok(true));
    assert_eq!(
        recordings.await_claude_startup(id, next).await,
        Err(Refusal::REPLACED)
    );
}

#[test]
fn revoking_a_display_closes_subscribers_and_rejects_the_old_view() {
    let recordings = Recordings::default();
    let waits = super::super::waits::WaitLane::new();
    let RecordingReply::Opened { id } = recordings
        .answer(
            RecordingRequest::Open {
                max_units: 40,
                trim_units: 20,
            },
            &waits,
        )
        .unwrap()
    else {
        panic!("recording did not open");
    };
    let select = || match recordings
        .answer(RecordingRequest::SelectDisplay { id }, &waits)
        .unwrap()
    {
        RecordingReply::Display { id } => id,
        _ => panic!("display was not selected"),
    };
    let original = select();
    let mut receiver = recordings.subscribe(original).unwrap();
    assert_eq!(
        recordings.answer(RecordingRequest::RevokeDisplay { id }, &waits),
        Ok(RecordingReply::Done)
    );
    assert_eq!(
        receiver.try_recv(),
        Err(broadcast::error::TryRecvError::Closed)
    );
    assert!(recordings.subscribe(original).is_none());
    let successor = select();
    assert_ne!(successor, original);
    assert!(recordings.subscribe(successor).is_some());
}

#[test]
fn incomplete_write_cannot_change_the_recording_or_its_snapshot() {
    let mut registry = Registry::default();
    let RecordingReply::Opened { id } = registry.open(6, 4).unwrap() else {
        panic!("recording did not open");
    };
    let recording = registry.recording(id).unwrap();
    recording.publish(false, &[1, 2, 3]);
    let part = |units: &[u16]| RecordingPart::try_new(units.to_vec()).unwrap();
    recording
        .write(0, 3, WriteMode::Replace, part(&[4, 5]))
        .unwrap();
    assert_eq!(recording.buffer.tail(6), [1, 2, 3]);
    assert_eq!(
        recording.write(1, 3, WriteMode::Replace, part(&[6])),
        Err(Refusal::INVALID)
    );
    assert_eq!(recording.buffer.tail(6), [1, 2, 3]);
    let RecordingReply::Snapshot {
        id: snapshot,
        length,
    } = registry.snapshot(id).unwrap()
    else {
        panic!("recording snapshot did not open");
    };
    assert_eq!(length, 3);
    let recording = registry.recording(id).unwrap();
    recording
        .write(0, 3, WriteMode::Replace, part(&[4, 5]))
        .unwrap();
    recording
        .write(2, 3, WriteMode::Replace, part(&[6]))
        .unwrap();
    assert_eq!(recording.buffer.tail(6), [4, 5, 6]);
    assert_eq!(recording.read(0, 3, 1), Err(Refusal::REPLACED));
    assert_eq!(
        registry.answer(
            RecordingRequest::ReadSnapshot {
                id: snapshot,
                offset: 0
            },
            |_, _, _| panic!("reading a snapshot cannot observe output")
        ),
        Ok(RecordingReply::Read {
            part: part(&[1, 2, 3])
        })
    );
}

#[test]
fn a_live_write_observes_the_full_chunk_only_at_commit() {
    let mut registry = Registry::default();
    let RecordingReply::Opened { id } = registry.open(3, 2).unwrap() else {
        panic!("recording did not open");
    };
    let recording = registry.recording(id).unwrap();
    let part = |units: &[u16]| RecordingPart::try_new(units.to_vec()).unwrap();
    assert_eq!(
        recording.write(0, 6, WriteMode::Live, part(&[1, 2, 3])),
        Ok(None)
    );
    assert!(recording.buffer.is_empty());
    assert_eq!(
        recording.write(3, 6, WriteMode::Live, part(&[4, 5, 6])),
        Ok(Some(vec![1, 2, 3, 4, 5, 6])),
    );
    assert_eq!(recording.buffer.tail(3), [5, 6]);
}
