mod change;
mod conversation;
mod environment;

use super::*;
use reverie_contracts::terminal_lane_v1::{
    RequestId,
    document::PART_UNITS,
    session_graph::{self as wire, Request, SelectionId, SessionHandle},
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

fn text(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}
fn handle(value: u64) -> SessionHandle {
    SessionHandle::try_new(value).unwrap()
}

fn config(id: &str) -> wire::Creation {
    wire::Creation {
        launch: wire::InitialLaunchSettings::default(),
        identity: wire::Identity {
            id: text(id),
            working_dir: None,
            remote: false,
            docker_hooks: None,
            worker_attach_only: false,
            history_limit: f64::INFINITY.into(),
            created_at: (-0.0).into(),
            parent_session_id: None,
            owner: Some(text("owner")),
        },
        runtime: wire::Runtime {
            mode: text("claude"),
            accepts_prompts: true,
            resume_id: Some(text("original-thread")),
            priority: None,
        },
        placement: wire::Placement {
            use_mux: false,
            docker: false,
            remote: false,
            worker_socket: None,
            resource_launch: false,
            remote_viewer: false,
            discovered: false,
            docker_continuation: false,
            restored_hold: false,
            restored_unconfirmed_input: false,
        },
        tab: wire::Tab {
            name: vec![0xd800],
            source: None,
        },
        conversation: wire::Conversation {
            omp_resume: None,
            codex_resume: None,
            configured_resume: None,
            chain: Vec::new(),
            pending: false,
            threads: Vec::new(),
        },
    }
}

fn upload(lane: &GraphLane, request: &Request) -> RequestId {
    let units: Vec<u16> = serde_json::to_string(request)
        .unwrap()
        .encode_utf16()
        .collect();
    let TransferReply::Upload { handle } = lane
        .read(Transfer::Begin {
            units: units.len() as u64,
        })
        .unwrap()
    else {
        panic!()
    };
    for (part, chunk) in units.chunks(PART_UNITS).enumerate() {
        lane.read(Transfer::Append {
            handle,
            offset: (part * PART_UNITS) as u64,
            units: chunk.to_vec(),
        })
        .unwrap();
    }
    handle
}

fn download(lane: &GraphLane, document: RequestId, accepted: bool) -> wire::Reply {
    let TransferReply::Download { handle, units } =
        lane.read(Transfer::Inspect { handle: document }).unwrap()
    else {
        panic!()
    };
    assert_eq!(handle, document);
    let mut text = Vec::new();
    for offset in (0..units).step_by(PART_UNITS) {
        let TransferReply::Part { units } = lane.read(Transfer::Part { handle, offset }).unwrap()
        else {
            panic!()
        };
        text.extend(units);
    }
    let reply = serde_json::from_str(&String::from_utf16(&text).unwrap()).unwrap();
    lane.read(Transfer::Release { handle, accepted }).unwrap();
    reply
}

fn exchange(lane: &GraphLane, request: Request) -> wire::Reply {
    let document = upload(lane, &request);
    lane.read(Transfer::Commit { handle: document }).unwrap();
    download(lane, document, true)
}

fn create(lane: &GraphLane, value: u64) {
    assert_eq!(
        exchange(
            lane,
            Request::Create {
                handle: handle(value),
                config: Box::new(config("original"))
            }
        ),
        wire::Reply::Created
    );
}
#[test]
fn refused_initialization_never_exposes_a_partially_seeded_graph() {
    let lane = GraphLane::start().unwrap();
    let mut invalid = config("original");
    invalid.launch.content_key = Some(text("CUSTOM_CONTENT"));
    invalid.launch.overrides.push(wire::InitialOverride {
        key: text("CUSTOM_CONTENT"),
        value: Some(text("null")),
    });
    let document = upload(
        &lane,
        &Request::Create {
            handle: handle(1),
            config: Box::new(invalid),
        },
    );
    assert_eq!(
        lane.read(Transfer::Commit { handle: document }),
        Err(Refusal::INVALID)
    );
    let read = upload(&lane, &Request::Read { handle: handle(1) });
    assert_eq!(
        lane.read(Transfer::Commit { handle: read }),
        Err(Refusal::REPLACED)
    );
    create(&lane, 2);
}

fn capture(lane: &GraphLane, owner: SessionHandle) -> SelectionId {
    let wire::Reply::Selection { id } = exchange(lane, Request::CaptureSelection { handle: owner })
    else {
        panic!()
    };
    id
}

fn tab(lane: &GraphLane, owner: u64, request: wire::TabRequest) -> wire::Reply {
    exchange(
        lane,
        Request::Tab {
            handle: handle(owner),
            request,
        },
    )
}

#[test]
fn tab_changes_reach_the_original_graph_without_reselecting_its_runtime() {
    let lane = GraphLane::start().unwrap();
    create(&lane, 1);
    create(&lane, 2);
    let selection = capture(&lane, handle(1));
    let name = vec![0xd800, 0, 0xdc00];
    assert_eq!(
        tab(&lane, 1, wire::TabRequest::Rename { name: name.clone() }),
        wire::Reply::Done
    );
    let wire::Reply::Snapshot { value } = exchange(&lane, Request::Read { handle: handle(1) })
    else {
        panic!()
    };
    assert_eq!((value.name, value.name_source), (name, "manual".into()));
    assert_eq!(
        exchange(
            &lane,
            Request::SelectionCurrent {
                handle: handle(1),
                selection
            }
        ),
        wire::Reply::Current { value: true }
    );
    assert_eq!(
        tab(
            &lane,
            1,
            wire::TabRequest::SetColor {
                color: "blue".into()
            }
        ),
        wire::Reply::Changed { value: true }
    );
    assert_eq!(
        tab(
            &lane,
            1,
            wire::TabRequest::SetColor {
                color: "BLUE".into()
            }
        ),
        wire::Reply::Changed { value: false }
    );
    let wire::Reply::Tab { value } = tab(&lane, 1, wire::TabRequest::Read) else {
        panic!()
    };
    assert_eq!(value.color, "blue");
    let wire::Reply::Tab { value } = tab(&lane, 2, wire::TabRequest::Read) else {
        panic!()
    };
    assert_eq!(
        (value.color.as_str(), value.name),
        ("default", vec![0xd800])
    );
}

#[test]
fn pin_timestamps_keep_ieee_bits_and_unpin_clears_only_the_original_tab() {
    let lane = GraphLane::start().unwrap();
    create(&lane, 1);
    for bits in [
        (-0.0_f64).to_bits(),
        f64::INFINITY.to_bits(),
        0x7ff8_0000_0000_0042,
    ] {
        tab(
            &lane,
            1,
            wire::TabRequest::SetPin {
                pinned: true,
                at: f64::from_bits(bits).into(),
            },
        );
        let wire::Reply::Tab { value } = tab(&lane, 1, wire::TabRequest::Read) else {
            panic!()
        };
        assert_eq!(value.pinned_at.unwrap().value().to_bits(), bits);
    }
    tab(
        &lane,
        1,
        wire::TabRequest::SetImageWatcher { enabled: true },
    );
    tab(
        &lane,
        1,
        wire::TabRequest::SetFlickerFilter { enabled: true },
    );
    tab(
        &lane,
        1,
        wire::TabRequest::SetPin {
            pinned: false,
            at: 123.0.into(),
        },
    );
    let wire::Reply::Tab { value } = tab(&lane, 1, wire::TabRequest::Read) else {
        panic!()
    };
    assert!(value.pinned_at.is_none());
    assert!(value.image_watcher && value.flicker_filter);
}

#[test]
fn lost_tab_mutation_reply_inspects_the_original_change_without_replaying_it() {
    let lane = GraphLane::start().unwrap();
    create(&lane, 1);
    let document = upload(
        &lane,
        &Request::Tab {
            handle: handle(1),
            request: wire::TabRequest::RenameIfChanged {
                name: text("changed"),
            },
        },
    );
    // Discard the commit reply, then inspect the same retained result. Repeating
    // the mutation would instead produce false and lose the original outcome.
    lane.read(Transfer::Commit { handle: document }).unwrap();
    assert_eq!(
        download(&lane, document, true),
        wire::Reply::Changed { value: true }
    );
    assert_eq!(
        tab(
            &lane,
            1,
            wire::TabRequest::RenameIfChanged {
                name: text("changed")
            }
        ),
        wire::Reply::Changed { value: false }
    );
}

#[test]
fn original_graphs_and_selection_fences_stay_on_the_owner_across_calling_threads() {
    let lane = Arc::new(GraphLane::start().unwrap());
    create(&lane, 1);
    create(&lane, 2);
    let selected = capture(&lane, handle(1));
    let caller = Arc::clone(&lane);
    std::thread::spawn(move || {
        exchange(
            &caller,
            Request::SelectRuntime {
                handle: handle(1),
                mode: text("shell"),
                accepts_prompts: false,
            },
        );
        exchange(
            &caller,
            Request::AssignOwner {
                handle: handle(1),
                owner: Some(text("next-owner")),
            },
        );
    })
    .join()
    .unwrap();
    assert_eq!(
        exchange(
            &lane,
            Request::SelectionCurrent {
                handle: handle(1),
                selection: selected
            }
        ),
        wire::Reply::Current { value: false }
    );
    let wire::Reply::Snapshot { value } = exchange(&lane, Request::Read { handle: handle(1) })
    else {
        panic!()
    };
    assert_eq!(
        (value.mode, value.owner, value.name),
        (text("shell"), Some(text("next-owner")), vec![0xd800])
    );
    assert_eq!(value.created_at.value().to_bits(), (-0.0_f64).to_bits());
    assert_eq!(value.history_limit.value(), f64::INFINITY);
    assert_eq!(value.conversation, Some(text("original-thread")));
    let wire::Reply::Snapshot { value } = exchange(&lane, Request::Read { handle: handle(2) })
    else {
        panic!()
    };
    assert_eq!(value.mode, text("claude"));
    let same_value = capture(&lane, handle(2));
    exchange(
        &lane,
        Request::SelectRuntime {
            handle: handle(2),
            mode: text("claude"),
            accepts_prompts: true,
        },
    );
    assert_eq!(
        exchange(
            &lane,
            Request::SelectionCurrent {
                handle: handle(2),
                selection: same_value
            }
        ),
        wire::Reply::Current { value: false }
    );
}

#[test]
fn a_lost_commit_reader_can_inspect_the_original_without_repeating_creation() {
    let lane = GraphLane::start().unwrap();
    let document = upload(
        &lane,
        &Request::Create {
            handle: handle(1),
            config: Box::new(config("original")),
        },
    );
    let (sender, receiver) = mpsc::sync_channel(1);
    drop(receiver);
    lane.offer(
        Transfer::Commit { handle: document },
        Reply::Synchronous(sender),
    )
    .unwrap();
    assert!(matches!(
        lane.read(Transfer::Inspect { handle: document }).unwrap(),
        TransferReply::Download { .. }
    ));
    assert_eq!(
        lane.read(Transfer::Commit { handle: document }),
        Err(Refusal::INVALID)
    );
    assert_eq!(download(&lane, document, true), wire::Reply::Created);
    assert!(matches!(
        exchange(&lane, Request::Read { handle: handle(1) }),
        wire::Reply::Snapshot { .. }
    ));
}

#[test]
fn lost_usage_acknowledgement_cannot_apply_the_same_prompt_charge_twice() {
    let lane = GraphLane::start().unwrap();
    create(&lane, 1);
    create(&lane, 2);
    let document = upload(
        &lane,
        &Request::Usage {
            handle: handle(1),
            request: wire::UsageRequest::FinishPrompt {
                cost: Some(0.75.into()),
            },
        },
    );
    lane.read(Transfer::Commit { handle: document }).unwrap();
    assert_eq!(
        lane.read(Transfer::Commit { handle: document }),
        Err(Refusal::INVALID)
    );
    assert_eq!(
        download(&lane, document, false),
        wire::Reply::Usage {
            value: wire::UsageReply::Finished { cost: 0.75.into() },
        }
    );
    for (owner, cost) in [(1, 0.75), (2, 0.0)] {
        let reply = exchange(
            &lane,
            Request::Usage {
                handle: handle(owner),
                request: wire::UsageRequest::Read,
            },
        );
        assert_eq!(
            reply,
            wire::Reply::Usage {
                value: wire::UsageReply::Read {
                    input_tokens: 0.0.into(),
                    output_tokens: 0.0.into(),
                    total_cost: cost.into(),
                    total_tokens: 0.0.into(),
                    pending: None,
                },
            }
        );
    }
}

#[test]
fn rejected_selections_retire_only_their_original_handle() {
    let lane = GraphLane::start().unwrap();
    create(&lane, 1);
    create(&lane, 2);
    let selected = capture(&lane, handle(1));
    assert_eq!(
        exchange(
            &lane,
            Request::SelectionCurrent {
                handle: handle(2),
                selection: selected
            }
        ),
        wire::Reply::Current { value: false }
    );
    exchange(
        &lane,
        Request::ReleaseSelection {
            handle: handle(2),
            selection: selected,
        },
    );
    assert_eq!(
        exchange(
            &lane,
            Request::SelectionCurrent {
                handle: handle(1),
                selection: selected
            }
        ),
        wire::Reply::Current { value: true }
    );
    let document = upload(&lane, &Request::CaptureSelection { handle: handle(1) });
    lane.read(Transfer::Commit { handle: document }).unwrap();
    let wire::Reply::Selection { id } = download(&lane, document, false) else {
        panic!()
    };
    assert_eq!(
        exchange(
            &lane,
            Request::SelectionCurrent {
                handle: handle(1),
                selection: id
            }
        ),
        wire::Reply::Current { value: false }
    );
    assert_eq!(
        exchange(
            &lane,
            Request::SelectionCurrent {
                handle: handle(1),
                selection: selected
            }
        ),
        wire::Reply::Current { value: true }
    );
}

#[test]
fn unreceived_graphs_are_retired_without_reusing_their_identity() {
    let lane = GraphLane::start().unwrap();
    create(&lane, 1);
    let document = upload(
        &lane,
        &Request::Create {
            handle: handle(3),
            config: Box::new(config("abandoned")),
        },
    );
    lane.read(Transfer::Commit { handle: document }).unwrap();
    download(&lane, document, false);
    let read = upload(&lane, &Request::Read { handle: handle(3) });
    assert_eq!(
        lane.read(Transfer::Commit { handle: read }),
        Err(Refusal::REPLACED)
    );
    let retry = upload(
        &lane,
        &Request::Create {
            handle: handle(3),
            config: Box::new(config("replacement")),
        },
    );
    assert_eq!(
        lane.read(Transfer::Commit { handle: retry }),
        Err(Refusal::INVALID)
    );
    assert!(matches!(
        exchange(&lane, Request::Read { handle: handle(1) }),
        wire::Reply::Snapshot { .. }
    ));
}

#[test]
fn a_refused_constructor_does_not_poison_or_replace_an_existing_graph() {
    let lane = GraphLane::start().unwrap();
    create(&lane, 1);
    let mut conflict = config("invalid");
    conflict.placement.remote = true;
    let document = upload(
        &lane,
        &Request::Create {
            handle: handle(2),
            config: Box::new(conflict),
        },
    );
    assert_eq!(
        lane.read(Transfer::Commit { handle: document }),
        Err(Refusal::INVALID)
    );
    assert!(matches!(
        exchange(&lane, Request::Read { handle: handle(1) }),
        wire::Reply::Snapshot { .. }
    ));
    create(&lane, 3);
}

#[tokio::test]
async fn both_lanes_observe_the_same_original_document_and_graph() {
    let lane = GraphLane::start().unwrap();
    let document = upload(
        &lane,
        &Request::Create {
            handle: handle(1),
            config: Box::new(config("original")),
        },
    );
    assert!(matches!(
        lane.read_async(Transfer::Commit { handle: document })
            .await
            .unwrap(),
        TransferReply::Download { .. }
    ));
    assert_eq!(download(&lane, document, true), wire::Reply::Created);
    assert!(matches!(
        exchange(&lane, Request::Read { handle: handle(1) }),
        wire::Reply::Snapshot { .. }
    ));
}

#[test]
fn an_interrupted_owner_never_reconstructs_uncertain_state_or_repeats_its_effect() {
    let (sender, receiver) = mpsc::sync_channel(QUEUED);
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&calls);
    let worker = std::thread::spawn(move || {
        serve(receiver, |_| {
            observed.fetch_add(1, Ordering::SeqCst);
            panic!("synthetic interrupted state change");
        })
    });
    let lane = GraphLane(sender);
    assert_eq!(
        lane.read(Transfer::Begin { units: 1 }),
        Err(Refusal::UNKNOWN)
    );
    assert_eq!(
        lane.read(Transfer::Begin { units: 1 }),
        Err(Refusal::UNAVAILABLE)
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    drop(lane);
    worker.join().unwrap();
}
