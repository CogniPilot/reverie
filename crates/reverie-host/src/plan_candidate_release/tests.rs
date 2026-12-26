use super::*;
use serde_json::json;
use std::{collections::VecDeque, future::ready};

const EMPLOYEE: &str = "candidate-employee";
const DEPLOYMENT: &str = "fixture-office";
const BOX: &str = "fixture-box";
const CID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

type Script = Vec<(Effect, Result<Evidence, &'static str>)>;

fn candidate() -> Candidate {
    Candidate {
        employee: EMPLOYEE.into(),
        candidate_employee: Some(EMPLOYEE.into()),
        container: Some(CID.into()),
        recorded_container: None,
        deployment: DEPLOYMENT.into(),
        box_id: BOX.into(),
    }
}

fn id() -> ContainerId {
    ContainerId::parse(CID).unwrap()
}

fn inspection(running: bool, employee: &str) -> String {
    json!([{
        "Id": CID,
        "State": {"Running": running, "Paused": false, "Restarting": false},
        "Config": {"Labels": {
            "reverie.boxed.employee": employee,
            "reverie.boxed.instance": DEPLOYMENT,
            "reverie.boxed.box": BOX,
        }},
    }])
    .to_string()
}

fn running() -> Script {
    vec![
        (Effect::List(id()), Ok(Evidence::Engine(format!("{CID}\n")))),
        (
            Effect::Inspect(id()),
            Ok(Evidence::Engine(inspection(true, EMPLOYEE))),
        ),
    ]
}

async fn run(candidate: &Candidate, script: Script) -> Result<Outcome, ReleaseError<&'static str>> {
    let mut expected = VecDeque::from(script);
    let outcome = release(candidate, |action| {
        let (next, reply) = expected.pop_front().expect("unexpected native action");
        assert_eq!(action, next);
        ready(reply)
    })
    .await;
    assert!(expected.is_empty());
    outcome
}

#[tokio::test]
async fn stop_requires_an_exact_listed_and_unoccupied_candidate_then_confirms_the_same_laptop() {
    let mut script = running();
    script.extend([
        (
            Effect::Provider,
            Ok(Evidence::Provider {
                running: true,
                kind: Some("exited".into()),
            }),
        ),
        (Effect::Stop(id()), Ok(Evidence::Engine(String::new()))),
        (
            Effect::Inspect(id()),
            Ok(Evidence::Engine(inspection(false, EMPLOYEE))),
        ),
    ]);
    assert_eq!(run(&candidate(), script).await, Ok(Outcome::Stopped));
    assert_eq!(
        Effect::Stop(id()).arguments().unwrap(),
        ["container", "stop", "--time", "20", CID]
    );
}

#[tokio::test]
async fn recorded_or_foreign_laptops_and_failed_listings_never_dispatch_stop() {
    let mut recorded = candidate();
    recorded.recorded_container = Some(CID.into());
    assert_eq!(run(&recorded, vec![]).await, Ok(Outcome::Occupied));
    let mut foreign = running();
    foreign[1].1 = Ok(Evidence::Engine(inspection(true, "other")));
    assert_eq!(run(&candidate(), foreign).await, Ok(Outcome::Occupied));
    assert_eq!(
        run(
            &candidate(),
            vec![(Effect::List(id()), Err("Engine unavailable"))]
        )
        .await,
        Err(ReleaseError::Effect("Engine unavailable"))
    );
    assert_eq!(
        run(
            &candidate(),
            vec![(Effect::List(id()), Ok(Evidence::Engine("\n".into())))]
        )
        .await,
        Ok(Outcome::Absent)
    );
}

#[tokio::test]
async fn unknown_provider_requires_the_specific_missing_tools_observation() {
    let mut script = running();
    script.extend([
        (Effect::Provider, Ok(Evidence::ProviderUnavailable)),
        (Effect::CheckTools, Ok(Evidence::WithoutTools(false))),
    ]);
    assert_eq!(run(&candidate(), script).await, Ok(Outcome::Occupied));
    let mut revoked = running();
    revoked.push((Effect::Provider, Err("move revoked")));
    assert_eq!(
        run(&candidate(), revoked).await,
        Err(ReleaseError::Effect("move revoked"))
    );
}

#[tokio::test]
async fn unconfirmed_stop_fails_without_retrying_or_accepting_a_rebound_observation() {
    let mut script = running();
    script.extend([
        (
            Effect::Provider,
            Ok(Evidence::Provider {
                running: true,
                kind: Some("absent".into()),
            }),
        ),
        (Effect::Stop(id()), Ok(Evidence::Engine(String::new()))),
        (
            Effect::Inspect(id()),
            Ok(Evidence::Engine(inspection(false, "other"))),
        ),
    ]);
    assert_eq!(
        run(&candidate(), script).await,
        Err(ReleaseError::StopUnconfirmed)
    );
}
