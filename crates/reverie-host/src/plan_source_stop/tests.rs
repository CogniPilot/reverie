use super::*;
use std::{collections::VecDeque, future::ready};

const CID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
type Script = Vec<(Effect, Result<Evidence, &'static str>)>;

fn original() -> Init {
    Init {
        pid: 8,
        start_ticks: "123".into(),
    }
}

fn initial() -> Script {
    vec![
        (Effect::Observe, Ok(Evidence::Running(original()))),
        (Effect::RetainStorage, Ok(Evidence::Acknowledged)),
        (Effect::Observe, Ok(Evidence::Running(original()))),
        (
            Effect::PublishIntent(original()),
            Ok(Evidence::Acknowledged),
        ),
    ]
}

fn closure() -> (Effect, Result<Evidence, &'static str>) {
    (
        Effect::PublishClosure {
            original: Some(original()),
            digest: "stopped".into(),
        },
        Ok(Evidence::Acknowledged),
    )
}

async fn run(intent: StopIntent, script: Script) -> Result<(), StopFailure<&'static str>> {
    let mut expected = VecDeque::from(script);
    let outcome = stop(
        ContainerId::parse(CID).unwrap(),
        Some(original()),
        intent,
        |step| {
            let (next, reply) = expected
                .pop_front()
                .expect("unexpected native source effect");
            assert_eq!(step, next);
            ready(reply)
        },
    )
    .await;
    assert!(expected.is_empty());
    outcome
}

#[tokio::test]
async fn stops_one_original_cid_after_the_durable_intent_and_records_fresh_closure() {
    let container = ContainerId::parse(CID).unwrap();
    assert_eq!(
        stop_arguments(&container),
        ["container", "stop", "--time", "5", CID]
    );
    let command = Effect::Stop(container);
    let mut script = initial();
    script.extend([
        (Effect::Observe, Ok(Evidence::Running(original()))),
        (command, Ok(Evidence::Acknowledged)),
        (Effect::Observe, Ok(Evidence::Stopped("stopped".into()))),
        closure(),
    ]);
    assert_eq!(run(StopIntent::Unissued, script).await, Ok(()));
}

#[tokio::test]
async fn issued_and_closed_receipts_can_be_observed_without_another_stop() {
    let running = (Effect::Observe, Ok(Evidence::Running(original())));
    assert_eq!(
        run(StopIntent::Issued, vec![running]).await,
        Err(StopFailure::Evidence(
            "The original source STOP outcome is unconfirmed"
        ))
    );
    let stopped = || (Effect::Observe, Ok(Evidence::Stopped("stopped".into())));
    assert_eq!(
        run(StopIntent::Issued, vec![stopped(), closure()]).await,
        Ok(())
    );
    assert_eq!(run(StopIntent::Closed, vec![stopped()]).await, Ok(()));
}

#[tokio::test]
async fn missing_journal_acknowledgement_or_changed_incarnation_refuses_stop() {
    let mut no_intent = initial();
    no_intent[3].1 = Err("journal unavailable");
    assert_eq!(
        run(StopIntent::Unissued, no_intent).await,
        Err(StopFailure::Effect("journal unavailable"))
    );
    let mut reused = initial();
    reused.push((
        Effect::Observe,
        Ok(Evidence::Running(Init {
            start_ticks: "456".into(),
            ..original()
        })),
    ));
    assert_eq!(
        run(StopIntent::Unissued, reused).await,
        Err(StopFailure::Evidence(
            "The source changed before its original STOP"
        ))
    );
}

#[tokio::test]
async fn a_lost_stop_reply_does_not_trigger_a_second_effect_or_record_closure() {
    let mut script = initial();
    script.extend([
        (Effect::Observe, Ok(Evidence::Running(original()))),
        (
            Effect::Stop(ContainerId::parse(CID).unwrap()),
            Err("reply lost"),
        ),
    ]);
    assert_eq!(
        run(StopIntent::Unissued, script).await,
        Err(StopFailure::Effect("reply lost"))
    );
}
