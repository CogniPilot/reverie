use super::*;

#[test]
fn a_poisoned_observation_owner_refuses_without_recovering_uncertain_state() {
    let owner = std::sync::Arc::new(Mutex::new(SessionActivities::default()));
    let copy = std::sync::Arc::clone(&owner);
    assert!(
        std::thread::spawn(move || {
            let _guard = copy.lock().unwrap();
            panic!("synthetic owner interruption");
        })
        .join()
        .is_err()
    );
    assert_eq!(
        answer(&owner, Request::Read { handle: id(1) }),
        Err(Refusal::UNAVAILABLE)
    );
}

fn id(value: u64) -> RequestId {
    RequestId::try_new(value).unwrap()
}

fn exchange(owner: &mut SessionActivities, request: Request) -> Reply {
    let bytes = serde_json::to_vec(&request).unwrap();
    assert!(bytes.len() < 1024);
    let reply = owner.read(serde_json::from_slice(&bytes).unwrap()).unwrap();
    serde_json::from_slice(&serde_json::to_vec(&reply).unwrap()).unwrap()
}

fn create(owner: &mut SessionActivities, handle: RequestId) {
    assert_eq!(
        exchange(
            owner,
            Request::Create {
                handle,
                now: 100_000.0.into(),
                restored: Some(1_000.0.into())
            }
        ),
        Reply::Created
    );
}

fn snapshot(owner: &mut SessionActivities, handle: RequestId) -> (f64, f64, Option<f64>) {
    let Reply::Snapshot {
        observed_at,
        published_at,
        output_at,
    } = exchange(owner, Request::Read { handle })
    else {
        panic!()
    };
    (
        observed_at.value(),
        published_at.value(),
        output_at.map(|value| value.value()),
    )
}

#[test]
fn restored_repaint_and_explicit_activity_keep_the_original_ordering_rules() {
    let mut owner = SessionActivities::default();
    let handle = id(1);
    create(&mut owner, handle);
    assert_eq!(snapshot(&mut owner, handle), (100_000.0, 1_000.0, None));
    exchange(
        &mut owner,
        Request::Output {
            handle,
            now: 114_998.0.into(),
        },
    );
    exchange(
        &mut owner,
        Request::Activity {
            handle,
            now: 114_999.0.into(),
            explicit: false,
        },
    );
    assert_eq!(
        snapshot(&mut owner, handle),
        (114_999.0, 1_000.0, Some(114_998.0))
    );
    exchange(
        &mut owner,
        Request::Activity {
            handle,
            now: 115_000.0.into(),
            explicit: false,
        },
    );
    assert_eq!(snapshot(&mut owner, handle).1, 115_000.0);
    create(&mut owner, id(2));
    exchange(
        &mut owner,
        Request::Activity {
            handle: id(2),
            now: 100_001.0.into(),
            explicit: true,
        },
    );
    assert_eq!(snapshot(&mut owner, id(2)).1, 100_001.0);
    assert_eq!(snapshot(&mut owner, handle).1, 115_000.0);
}

#[test]
fn sustained_output_respects_quietness_cli_observation_and_clear() {
    let mut owner = SessionActivities::default();
    let handle = id(1);
    create(&mut owner, handle);
    for (now, expected) in [(100_000.0, false), (101_000.0, false), (102_000.0, true)] {
        assert_eq!(
            exchange(
                &mut owner,
                Request::RecordStreak {
                    handle,
                    now: now.into()
                }
            ),
            Reply::Flag { value: expected }
        );
    }
    for (working, now, expected) in [
        (None, 102_000.0, true),
        (Some(false), 102_000.0, false),
        (Some(true), 104_500.0, false),
    ] {
        assert_eq!(
            exchange(
                &mut owner,
                Request::CanMarkWorking {
                    handle,
                    last_activity_at: 102_000.0.into(),
                    now: now.into(),
                    working
                }
            ),
            Reply::Flag { value: expected }
        );
    }
    exchange(&mut owner, Request::ClearStreak { handle });
    assert_eq!(
        exchange(
            &mut owner,
            Request::CanMarkWorking {
                handle,
                last_activity_at: 102_000.0.into(),
                now: 102_001.0.into(),
                working: None
            }
        ),
        Reply::Flag { value: false }
    );
}

#[test]
fn released_handles_cannot_be_reassigned_or_change_other_sessions() {
    let mut owner = SessionActivities::default();
    create(&mut owner, id(1));
    create(&mut owner, id(2));
    exchange(&mut owner, Request::Release { handle: id(1) });
    assert_eq!(
        owner.read(Request::Read { handle: id(1) }),
        Err(Refusal::INVALID)
    );
    assert_eq!(
        owner.read(Request::Create {
            handle: id(1),
            now: 0.0.into(),
            restored: None
        }),
        Err(Refusal::INVALID)
    );
    exchange(&mut owner, Request::Release { handle: id(1) });
    assert_eq!(snapshot(&mut owner, id(2)), (100_000.0, 1_000.0, None));
}

#[test]
fn the_owner_crosses_threads_and_retains_exact_number_observations() {
    let result = std::thread::spawn(|| {
        let mut owner = SessionActivities::default();
        exchange(
            &mut owner,
            Request::Create {
                handle: id(1),
                now: (-0.0).into(),
                restored: Some(f64::NAN.into()),
            },
        );
        exchange(
            &mut owner,
            Request::Output {
                handle: id(1),
                now: f64::INFINITY.into(),
            },
        );
        snapshot(&mut owner, id(1))
    })
    .join()
    .unwrap();
    assert_eq!(result.0.to_bits(), (-0.0_f64).to_bits());
    assert_eq!(result.1.to_bits(), (-0.0_f64).to_bits());
    assert_eq!(result.2, Some(f64::INFINITY));
}
