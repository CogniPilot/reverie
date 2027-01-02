use super::*;
use reverie_contracts::terminal_lane_v1::document::PART_UNITS;
use reverie_contracts::terminal_lane_v1::run_summaries::{Number, RegistryRequest, RunRequest};
use serde_json::Value;
use std::time::{Duration, Instant};

fn number(value: f64) -> Number {
    Number(value.to_le_bytes())
}
fn text(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}

fn exchange(lane: &mut SummaryLane, request: Request) -> Reply {
    let wire: Vec<u16> = serde_json::to_string(&request)
        .unwrap()
        .encode_utf16()
        .collect();
    let TransferReply::Upload { handle } = lane
        .read(Transfer::Begin {
            units: wire.len() as u64,
        })
        .unwrap()
    else {
        panic!()
    };
    for (index, units) in wire.chunks(PART_UNITS).enumerate() {
        lane.read(Transfer::Append {
            handle,
            offset: (index * PART_UNITS) as u64,
            units: units.to_vec(),
        })
        .unwrap();
    }
    let TransferReply::Download {
        handle: returned,
        units,
    } = lane.read(Transfer::Commit { handle }).unwrap()
    else {
        panic!()
    };
    assert_eq!(returned, handle);
    assert!(
        lane.read(Transfer::Commit { handle }).is_err(),
        "a commit must never replay"
    );
    let mut answer = Vec::new();
    while answer.len() < units as usize {
        let TransferReply::Part { units } = lane
            .read(Transfer::Part {
                handle,
                offset: answer.len() as u64,
            })
            .unwrap()
        else {
            panic!()
        };
        assert!(!units.is_empty());
        assert!(units.len() <= PART_UNITS);
        answer.extend(units);
    }
    lane.read(Transfer::Release {
        handle,
        accepted: true,
    })
    .unwrap();
    serde_json::from_str(&String::from_utf16(&answer).unwrap()).unwrap()
}

fn owner(lane: &mut SummaryLane) -> RequestId {
    let Reply::Registry(owner) = exchange(lane, Request::Registry(RegistryRequest::Create)) else {
        panic!()
    };
    owner
}

fn open(lane: &mut SummaryLane, owner: RequestId, replace: bool) -> RequestId {
    let Reply::Run(Some(handle)) = exchange(
        lane,
        Request::Registry(RegistryRequest::Open {
            owner,
            id: text("session"),
            name: vec![0xd800],
            now: number(0.0),
            replace,
        }),
    ) else {
        panic!()
    };
    handle
}

#[test]
fn complete_large_payloads_and_original_handles_survive_replacement() {
    let mut lane = SummaryLane::default();
    let owner = owner(&mut lane);
    let original = open(&mut lane, owner, false);
    let payload = "x".repeat(131072);
    let reply = exchange(
        &mut lane,
        Request::Run {
            handle: original,
            request: RunRequest::Hook {
                event: text("synthetic"),
                details: None,
                metadata: serde_json::json!({"payload": payload}).to_string(),
                now: number(1.0),
            },
        },
    );
    assert!(matches!(reply, Reply::Complete));
    let replacement = open(&mut lane, owner, true);
    let Reply::Json(json) = exchange(
        &mut lane,
        Request::Run {
            handle: original,
            request: RunRequest::Summary { now: number(2.0) },
        },
    ) else {
        panic!()
    };
    assert!(json.len() > 65536);
    assert!(json.contains(r#""sessionName":"\ud800""#));
    // The browser accepts lone UTF-16 units; serde_json deliberately does not.
    let view: Value = serde_json::from_str(&json.replace(r"\ud800", "name")).unwrap();
    assert_eq!(view["events"][0]["metadata"]["payload"], payload);
    let Reply::Json(json) = exchange(
        &mut lane,
        Request::Run {
            handle: replacement,
            request: RunRequest::Summary { now: number(2.0) },
        },
    ) else {
        panic!()
    };
    let view: Value = serde_json::from_str(&json.replace(r"\ud800", "name")).unwrap();
    assert_eq!(view["events"], serde_json::json!([]));
    assert!(lane.documents.is_empty());
}

#[test]
fn incomplete_or_out_of_order_uploads_cannot_create_a_registry() {
    let mut lane = SummaryLane::default();
    let TransferReply::Upload { handle } = lane.read(Transfer::Begin { units: 10 }).unwrap() else {
        panic!()
    };
    assert!(
        lane.read(Transfer::Append {
            handle,
            offset: 1,
            units: text("bad")
        })
        .is_err()
    );
    assert!(lane.read(Transfer::Commit { handle }).is_err());
    assert!(lane.registry.owners.is_empty());
    lane.read(Transfer::Release {
        handle,
        accepted: false,
    })
    .unwrap();
    assert!(
        lane.read(Transfer::Append {
            handle,
            offset: 0,
            units: text("bad")
        })
        .is_err()
    );
    assert!(lane.registry.owners.is_empty());
}

#[test]
fn floating_point_bits_and_registry_release_do_not_retarget_a_run() {
    let mut lane = SummaryLane::default();
    let owner = owner(&mut lane);
    let run = open(&mut lane, owner, false);
    exchange(
        &mut lane,
        Request::Registry(RegistryRequest::Release { owner }),
    );
    let reply = exchange(
        &mut lane,
        Request::Run {
            handle: run,
            request: RunRequest::Tokens {
                input: number(f64::NAN),
                output: number(f64::INFINITY),
                now: number(-0.0),
            },
        },
    );
    assert!(matches!(reply, Reply::Complete));
    assert!(number(-0.0).value().is_sign_negative());
    assert!(number(f64::NAN).value().is_nan());
    assert!(number(f64::INFINITY).value().is_infinite());
    assert!(lane.registry.runs.contains_key(&run));
}

#[test]
fn an_unreceived_registry_result_does_not_leave_an_unreachable_owner() {
    let mut lane = SummaryLane::default();
    let wire: Vec<u16> = serde_json::to_string(&Request::Registry(RegistryRequest::Create))
        .unwrap()
        .encode_utf16()
        .collect();
    let TransferReply::Upload { handle } = lane
        .read(Transfer::Begin {
            units: wire.len() as u64,
        })
        .unwrap()
    else {
        panic!()
    };
    lane.read(Transfer::Append {
        handle,
        offset: 0,
        units: wire,
    })
    .unwrap();
    lane.read(Transfer::Commit { handle }).unwrap();
    assert_eq!(lane.registry.owners.len(), 1);
    lane.read(Transfer::Release {
        handle,
        accepted: false,
    })
    .unwrap();
    assert!(lane.registry.owners.is_empty());
    assert!(lane.documents.is_empty());
}

#[test]
fn abandoned_uploads_expire_without_releasing_a_retained_run() {
    let mut lane = SummaryLane::default();
    let owner = owner(&mut lane);
    let run = open(&mut lane, owner, false);
    let TransferReply::Upload { handle } = lane.read(Transfer::Begin { units: 12 }).unwrap() else {
        panic!()
    };
    lane.documents
        .expire_for_test(Instant::now() + Duration::from_secs(61));
    lane.read(Transfer::Begin { units: 0 }).unwrap();
    assert!(!lane.documents.contains_key(&handle));
    assert!(lane.registry.runs.contains_key(&run));
    assert!(lane.registry.owners.contains_key(&owner));
}
