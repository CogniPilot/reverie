use super::*;
use reverie_core::plan_move::activity::Activity;
use serde_json::{Value, json};
use std::{cell::RefCell, future::ready};

const SOURCE: &str =
    r#"{"sessionId":"source","account":"first","name":"Rex","working":true,"mode":"claude"}"#;

fn intent() -> MoveIntent {
    MoveIntent::parse(
        r#"{"id":"move","employeeId":"rex","sessionId":"source","fromAccount":"first","toAccount":"second","forceBusy":true,"handoff":"Resume the work"}"#,
    )
    .unwrap()
}

fn observed(source: &str) -> Reply {
    Reply::Source {
        snapshot: source.into(),
        stock_replacement: false,
    }
}

#[tokio::test]
async fn preparation_grants_a_flight_only_after_the_exact_waiting_record_is_published() {
    let activity = Activity::default();
    let lease = activity.reserve("move".into(), "rex".into(), true).unwrap();
    let mut published = None;
    let prepared = prepare(&lease, &intent(), None, |step| {
        assert!(!activity.running("move"));
        assert!(lease.prepare("move", "rex").is_none());
        ready(Ok::<_, ()>(match step {
            Step::Source => observed(SOURCE),
            Step::Archive => Reply::Archived { count: 99 },
            Step::Publish { record } => {
                published = Some(serde_json::from_str::<Value>(&record).unwrap());
                Reply::Published
            }
            Step::Reserve { .. } => panic!("Only boxed workers need a seed"),
        }))
    })
    .await
    .unwrap();
    let record = published.unwrap();
    assert_eq!(record["oldSession"], "source");
    assert_eq!(record["name"], "Rex");
    assert_eq!(record["phase"], "waiting");
    assert_eq!(record["requestDigest"], intent().digest());
    assert!(prepared.current());
    assert!(activity.running("move"));
    assert!(!lease.current());
}

#[tokio::test]
async fn changed_source_or_invalid_boxed_seed_never_reaches_publication() {
    let activity = Activity::default();
    let lease = activity.reserve("move".into(), "rex".into(), true).unwrap();
    let changed = SOURCE.replace("first", "different");
    let rejected = prepare(&lease, &intent(), None, |step| {
        assert!(matches!(step, Step::Source));
        ready(Ok::<_, ()>(observed(&changed)))
    })
    .await;
    assert!(matches!(rejected, Err(Failure::Refused(_))));
    let mut source: Value = serde_json::from_str(SOURCE).unwrap();
    source["backend"] = json!("docker");
    let boxed = prepare(&lease, &intent(), None, |step| {
        ready(Ok::<_, ()>(match step {
            Step::Source => observed(&source.to_string()),
            Step::Archive => Reply::Archived { count: 0 },
            Step::Reserve { request_digest } => {
                assert_eq!(request_digest, intent().digest());
                Reply::Reserved {
                    seed: "{}".into(),
                    epoch: "82439030-fd8f-43b0-9769-b2a7dcf6c2af".into(),
                }
            }
            Step::Publish { .. } => panic!("Unbound seed reached publication"),
        }))
    })
    .await;
    assert!(matches!(boxed, Err(Failure::Refused(_))));
    assert!(!activity.running("move"));
}

#[tokio::test]
async fn a_full_journal_refuses_before_writing_or_starting() {
    let activity = Activity::default();
    let lease = activity.reserve("move".into(), "rex".into(), true).unwrap();
    let result = prepare(&lease, &intent(), None, |step| {
        ready(Ok::<_, ()>(match step {
            Step::Source => observed(SOURCE),
            Step::Archive => Reply::Archived { count: 100 },
            _ => panic!("A full journal cannot reserve another move"),
        }))
    })
    .await;
    assert!(matches!(
        result,
        Err(Failure::Refused(
            "The move registry is full with retained plan history"
        ))
    ));
    assert!(!activity.running("move"));
}

#[tokio::test]
async fn revoked_or_uncertain_preparation_never_grants_a_flight() {
    let activity = Activity::default();
    let lease = activity
        .reserve("move".into(), "wrong".into(), true)
        .unwrap();
    let wrong = prepare(&lease, &intent(), None, |_| {
        ready(Err::<Reply, _>("unreachable"))
    })
    .await;
    assert!(matches!(wrong, Err(Failure::Refused(_))));
    lease.close();
    let lease = activity.reserve("move".into(), "rex".into(), true).unwrap();
    let effects = RefCell::new(Vec::new());
    let failure = prepare(&lease, &intent(), None, |step| {
        ready(match step {
            Step::Source => Ok(observed(SOURCE)),
            Step::Archive => Ok(Reply::Archived { count: 0 }),
            Step::Reserve { .. } => panic!("Unexpected reserve"),
            Step::Publish { record } => {
                effects.borrow_mut().push(record);
                Err("the durable acknowledgment was lost")
            }
        })
    })
    .await;
    assert!(matches!(
        failure,
        Err(Failure::Effect("the durable acknowledgment was lost"))
    ));
    assert_eq!(effects.into_inner().len(), 1);
    assert!(!activity.running("move"));
    let revoked = prepare(&lease, &intent(), None, |step| {
        assert!(matches!(step, Step::Source));
        lease.close();
        ready(Ok::<_, ()>(observed(SOURCE)))
    })
    .await;
    assert!(matches!(revoked, Err(Failure::Refused(_))));
    assert!(!activity.running("move"));
}
