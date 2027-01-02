use super::*;

fn text(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}

fn feed(subjects: &Mutex<SessionActivities>, handle: RequestId, input: Vec<u16>) -> Vec<Vec<u16>> {
    let Reply::Submitted { prompts } = run(
        subjects,
        handle,
        Action::FeedSubmitted { input, gap: false },
    ) else {
        panic!()
    };
    prompts
}

#[test]
fn draft_and_paste_state_follow_only_the_original_front_subject() {
    let (handle, subjects) = subject();
    assert!(feed(&subjects, handle, text("first \x1b[")).is_empty());
    assert!(feed(&subjects, handle, text("200~line\r")).is_empty());
    assert_eq!(
        feed(&subjects, handle, text("two\x1b[201~\r")),
        [text("first line two")]
    );
    assert!(feed(&subjects, handle, text("\r")).is_empty());
    assert!(feed(&subjects, handle, text("abandoned")).is_empty());
    subjects
        .lock()
        .unwrap()
        .read(session_activity::Request::Release { handle })
        .unwrap();
    assert!(subjects.lock().unwrap().subject(handle).is_err());
    let replacement = RequestId::try_new(2).unwrap();
    subjects
        .lock()
        .unwrap()
        .read(session_activity::Request::Create {
            handle: replacement,
            now: 0.0.into(),
            restored: None,
        })
        .unwrap();
    assert_eq!(
        feed(&subjects, replacement, vec![0xd800, 0x0d]),
        [vec![0xd800]]
    );
    assert!(feed(&subjects, replacement, text("history\x1b[A tail\r")).is_empty());
}

fn upload(
    documents: &Mutex<PaneDocuments>,
    subjects: &Mutex<SessionActivities>,
    request: Request,
) -> RequestId {
    let units: Vec<u16> = serde_json::to_string(&request)
        .unwrap()
        .encode_utf16()
        .collect();
    let TransferReply::Upload { handle } = outcome(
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
    for (index, part) in units.chunks(PART_UNITS).enumerate() {
        answer(
            documents,
            subjects,
            Transfer::Append {
                handle,
                offset: (index * PART_UNITS) as u64,
                units: part.to_vec(),
            },
        )
        .unwrap();
    }
    handle
}

#[test]
fn inspecting_a_committed_feed_never_repeats_input_or_reconstructs_a_new_draft() {
    let (handle, subjects) = subject();
    let documents = Mutex::default();
    let input = text(&"x".repeat(5000));
    let transfer = upload(
        &documents,
        &subjects,
        Request {
            handle,
            action: Action::FeedSubmitted {
                input: input.clone(),
                gap: false,
            },
        },
    );
    let committed =
        outcome(answer(&documents, &subjects, Transfer::Commit { handle: transfer }).unwrap());
    assert!(matches!(committed, TransferReply::Download { .. }));
    assert!(answer(&documents, &subjects, Transfer::Commit { handle: transfer }).is_err());
    for _ in 0..2 {
        assert_eq!(
            outcome(
                answer(
                    &documents,
                    &subjects,
                    Transfer::Inspect { handle: transfer }
                )
                .unwrap()
            ),
            committed
        );
    }
    answer(
        &documents,
        &subjects,
        Transfer::Release {
            handle: transfer,
            accepted: true,
        },
    )
    .unwrap();
    assert_eq!(feed(&subjects, handle, text("\r")), [input]);
    assert!(feed(&subjects, handle, text("\r")).is_empty());
}
