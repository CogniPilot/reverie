use super::*;
use wire::{
    EnvironmentEntry as Entry, EnvironmentId, EnvironmentRead as Read, EnvironmentReply as Reply,
    EnvironmentRequest as Env,
};

fn send(lane: &GraphLane, owner: u64, request: Env) -> Reply {
    let wire::Reply::Environment { value } = exchange(
        lane,
        Request::Environment {
            handle: handle(owner),
            request,
        },
    ) else {
        panic!()
    };
    value
}

fn launch(lane: &GraphLane) -> EnvironmentId {
    let Reply::Launch { token } = send(
        lane,
        1,
        Env::CaptureLaunch {
            recipe: text("original"),
        },
    ) else {
        panic!()
    };
    token
}

fn current(lane: &GraphLane, owner: u64, token: EnvironmentId, recipe: &str) -> bool {
    let query = Read::LaunchCurrent {
        token,
        recipe: text(recipe),
    };
    let Reply::Current { value } = send(lane, owner, Env::Read { query }) else {
        panic!()
    };
    value
}

fn update(lane: &GraphLane, owner: u64, value: Option<&str>) {
    let key = vec![0xd800];
    let (remove, assign) = match value {
        None => (vec![key], vec![]),
        Some(value) => (
            vec![],
            vec![Entry {
                key,
                value: text(value),
            }],
        ),
    };
    assert_eq!(
        send(lane, owner, Env::Update { remove, assign }),
        Reply::Done
    );
}

#[test]
fn a_foreign_check_or_release_cannot_revoke_the_original_launch() {
    let lane = GraphLane::start().unwrap();
    create(&lane, 1);
    create(&lane, 2);
    let token = launch(&lane);
    assert!(!current(&lane, 2, token, "different"));
    send(&lane, 2, Env::Release { token });
    assert!(current(&lane, 1, token, "original"));
    assert!(!current(&lane, 1, token, "different"));
    assert!(!current(&lane, 1, token, "original"));
    let fresh = launch(&lane);
    send(&lane, 1, Env::Release { token: fresh });
    assert!(!current(&lane, 1, fresh, "original"));
}

#[test]
fn launch_generation_survives_noop_but_never_revives_after_change_back() {
    let lane = GraphLane::start().unwrap();
    create(&lane, 1);
    update(&lane, 1, Some(""));
    let token = launch(&lane);
    update(&lane, 1, Some(""));
    assert!(current(&lane, 1, token, "original"));
    update(&lane, 1, Some("other"));
    update(&lane, 1, Some(""));
    assert!(!current(&lane, 1, token, "original"));
}

#[test]
fn late_removal_acknowledgements_require_original_session_kind_and_claim() {
    let lane = GraphLane::start().unwrap();
    create(&lane, 1);
    create(&lane, 2);
    update(&lane, 1, None);
    let Reply::Removals { token, keys } = send(&lane, 1, Env::CaptureRemovals) else {
        panic!()
    };
    assert_eq!(keys, Some(vec![vec![0xd800]]));
    assert!(!current(&lane, 1, token, "original"));
    send(&lane, 2, Env::AcknowledgeRemovals { token });
    send(
        &lane,
        1,
        Env::AcknowledgeRemovals {
            token: launch(&lane),
        },
    );
    let pending = || {
        send(
            &lane,
            1,
            Env::Read {
                query: Read::PendingRemovals,
            },
        )
    };
    assert_eq!(
        pending(),
        Reply::Keys {
            value: keys.clone()
        }
    );
    update(&lane, 1, Some("new"));
    update(&lane, 1, None);
    send(&lane, 1, Env::AcknowledgeRemovals { token });
    assert_eq!(pending(), Reply::Keys { value: keys });
    let Reply::Removals { token, .. } = send(&lane, 1, Env::CaptureRemovals) else {
        panic!()
    };
    send(&lane, 1, Env::AcknowledgeRemovals { token });
    assert_eq!(pending(), Reply::Keys { value: None });
}

#[test]
fn abandoned_capture_releases_only_the_unaccepted_token() {
    let lane = GraphLane::start().unwrap();
    create(&lane, 1);
    let original = launch(&lane);
    let document = upload(
        &lane,
        &Request::Environment {
            handle: handle(1),
            request: Env::CaptureLaunch {
                recipe: text("original"),
            },
        },
    );
    lane.read(Transfer::Commit { handle: document }).unwrap();
    let wire::Reply::Environment {
        value: Reply::Launch { token },
    } = download(&lane, document, false)
    else {
        panic!()
    };
    assert!(!current(&lane, 1, token, "original"));
    assert!(current(&lane, 1, original, "original"));
}

#[test]
fn persistence_and_launch_merge_respect_subscription_and_empty_values() {
    let lane = GraphLane::start().unwrap();
    create(&lane, 1);
    let entries = || {
        send(
            &lane,
            1,
            Env::Read {
                query: Read::Entries,
            },
        )
    };
    assert_eq!(entries(), Reply::Entries { value: None });
    send(&lane, 1, Env::SelectAccount { assign: vec![] });
    assert_eq!(
        entries(),
        Reply::Entries {
            value: Some(vec![])
        }
    );
    let home = || Entry {
        key: text("XDG_DATA_HOME"),
        value: vec![0xdfff],
    };
    send(
        &lane,
        1,
        Env::SelectAccount {
            assign: vec![home()],
        },
    );
    let persisted = |subscription| {
        send(
            &lane,
            1,
            Env::Read {
                query: Read::Persisted { subscription },
            },
        )
    };
    assert_eq!(persisted(false), Reply::Entries { value: None });
    assert_eq!(
        persisted(true),
        Reply::Entries {
            value: Some(vec![home()])
        }
    );
    let assign = vec![
        home(),
        Entry {
            key: text("empty"),
            value: vec![],
        },
        Entry {
            key: text("other"),
            value: text("yes"),
        },
    ];
    assert_eq!(
        send(
            &lane,
            1,
            Env::MergeLaunch {
                assign,
                subscription: true
            }
        ),
        Reply::Keys {
            value: Some(vec![text("other")])
        }
    );
    assert_eq!(
        send(
            &lane,
            1,
            Env::Read {
                query: Read::Get {
                    key: text("XDG_DATA_HOME")
                }
            }
        ),
        Reply::Value {
            value: Some(vec![0xdfff])
        }
    );
}
