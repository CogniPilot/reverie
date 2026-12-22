use super::*;
use crate::plan_source_stop::{
    InstalledEffect, InstalledFailure, InstalledReply, StopFailure, observation_current,
    stop_installed,
};
use reverie_contracts::{
    docker_worker_selection::publication_binding, plan_move_transition::OriginalStop,
};
use std::cell::Cell;

fn cursor() -> String {
    let destination: Value = serde_json::from_str(&retained_for(&engine_row())).unwrap();
    let record = json!({
        "employeeId":"casey","phase":"ready","credentialId":OPERATION,
        "request":{"operationId":OPERATION,"sessionId":SESSION,"sessionGeneration":3},
        "destination":destination,"policy":{},
        "workerImage":{"imageId":format!("sha256:{MANIFEST}"),"clientManifestDigest":MANIFEST},
    });
    let binding: Value =
        serde_json::from_str(&publication_binding(&record.to_string()).unwrap()).unwrap();
    json!({"epoch":OPERATION,"seed":{"source":{
        "record":record,"binding":binding,"observation":{"kind":"running","init":{"pid":500,"startTicks":"830"}}
    }}}).to_string()
}

fn read_original(command: CommandRead, arguments: &[String], running: bool) -> Option<String> {
    match command {
        CommandRead::Inspect => {
            assert_eq!(arguments, ["container", "inspect", CONTAINER]);
            let mut engine = engine_row();
            engine[0]["State"] =
                serde_json::from_str(&state(if running { 500 } else { 0 })).unwrap();
            Some(engine.to_string())
        }
        CommandRead::WorkerClient => Some(installed()),
        CommandRead::NativeInit => Some(r#"{"startTicks":"830"}"#.into()),
        CommandRead::Provider => None,
        CommandRead::Image => panic!("image qualification is a separate effect"),
    }
}

#[tokio::test]
async fn loses_reply_after_one_verified_stop_then_publishes_closure_from_an_exact_read() {
    let journal = RefCell::new(cursor());
    let running = Cell::new(true);
    let stops = Cell::new(0);
    let effect = |step| {
        ready(match step {
            InstalledEffect::QualifyImage | InstalledEffect::RetainStorage => {
                Ok(InstalledReply::Acknowledged)
            }
            InstalledEffect::Read { command, arguments } => Ok(InstalledReply::Read(
                read_original(command, &arguments, running.get()),
            )),
            InstalledEffect::Publish { change, deadline } => {
                assert!(observation_current(deadline));
                assert_eq!(*journal.borrow(), change.before);
                *journal.borrow_mut() = change.after;
                Ok(InstalledReply::Acknowledged)
            }
            InstalledEffect::Stop {
                arguments,
                deadline,
            } => {
                assert!(observation_current(deadline));
                assert_eq!(arguments, ["container", "stop", "--time", "5", CONTAINER]);
                let record: Value = serde_json::from_str(&journal.borrow()).unwrap();
                assert_eq!(record["sourceStop"]["phase"], "issued");
                assert!(running.replace(false));
                stops.set(stops.get() + 1);
                Err("stop acknowledgment lost")
            }
        })
    };
    let first = OriginalStop::parse(&journal.borrow()).unwrap();
    assert!(matches!(
        stop_installed(first, "synthetic", MANIFEST.into(), effect).await,
        Err(StopFailure::Effect(InstalledFailure::Effect(
            "stop acknowledgment lost"
        )))
    ));
    let retry = OriginalStop::parse(&journal.borrow()).unwrap();
    stop_installed(retry, "synthetic", MANIFEST.into(), effect)
        .await
        .unwrap();
    let record: Value = serde_json::from_str(&journal.borrow()).unwrap();
    assert_eq!(record["sourceStop"]["phase"], "closed");
    assert_eq!(stops.get(), 1);
}

#[tokio::test]
async fn foreign_source_is_refused_before_any_guest_read_or_publication() {
    let changed = engine_row()
        .to_string()
        .replace("/managed/home", "/wrong/home");
    let original = OriginalStop::parse(&cursor()).unwrap();
    let result = stop_installed(original, "synthetic", MANIFEST.into(), |effect| {
        ready(Ok::<_, ()>(match effect {
            InstalledEffect::QualifyImage => InstalledReply::Acknowledged,
            InstalledEffect::Read {
                command: CommandRead::Inspect,
                ..
            } => InstalledReply::Read(Some(changed.clone())),
            _ => panic!("a foreign source cannot authorize another effect"),
        }))
    })
    .await;
    assert!(matches!(
        result,
        Err(StopFailure::Effect(InstalledFailure::Refused(
            "DOCKER_PLAN_SOURCE_UNCONFIRMED"
        )))
    ));
    assert!(!observation_current(-1.0));
    assert!(!observation_current(f64::NAN));
}
