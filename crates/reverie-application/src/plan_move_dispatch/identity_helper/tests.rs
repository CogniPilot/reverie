use super::*;
use reverie_contracts::plan_install_receipt::Provider;
use serde_json::json;
use std::{collections::VecDeque, future::ready};

fn pending() -> Task {
    Task {
        role: Role::IdentityHelper,
        name: format!("reverie-boxed-identity-{}", "1".repeat(64)),
        image_id: format!("sha256:{}", "2".repeat(64)),
        configuration_digest: "3".repeat(64),
        phase: Phase::CreateIssued,
        container_id: None,
        result_digest: None,
    }
}

fn initial() -> Receipt {
    Receipt {
        version: 1,
        purpose: Mode::Initial.purpose().into(),
        operation_id: "12345678-1234-4123-8123-123456789abc".into(),
        session_id: "12345678-1234-4123-8123-123456789abd".into(),
        container_id: "a".repeat(64),
        projection_digest: "b".repeat(64),
        account_id: "plan".into(),
        provider: Provider::Openai,
        context_input_digest: "c".repeat(64),
        read_mode: Mode::Initial,
        installed_auth_digest: "d".repeat(64),
        observed_auth_digest: "d".repeat(64),
        token_digest: "e".repeat(64),
        context_digest: "f".repeat(64),
        observed_context_digest: "f".repeat(64),
        home_dev: "1".into(),
        home_ino: "2".into(),
        config_dev: "1".into(),
        config_ino: "3".into(),
    }
}

fn request(retained: Option<Task>) -> String {
    let original = initial();
    json!({
        "pending": pending(),
        "retained": retained,
        "scope": {
            "operationId": original.operation_id,
            "sessionId": original.session_id,
            "containerId": original.container_id,
            "projectionDigest": original.projection_digest,
            "accountId": original.account_id,
            "provider": original.provider,
            "contextInputDigest": original.context_input_digest,
        },
        "homeDev": "1",
        "homeIno": "2",
    })
    .to_string()
}

fn allocated(phase: Phase) -> Task {
    Task {
        phase,
        container_id: Some("4".repeat(64)),
        result_digest: (phase == Phase::Completed).then(|| initial().digest().unwrap()),
        ..pending()
    }
}

enum Response {
    Fixed(Reply),
    Echo,
    Lost,
}

fn observed(receipt: &Receipt) -> Response {
    Response::Fixed(Reply::Observed {
        wire: serde_json::to_string(receipt).unwrap(),
    })
}

async fn run(
    request: String,
    script: impl IntoIterator<Item = (&'static str, Response)>,
) -> Result<Receipt, Refusal<&'static str>> {
    let mut script: VecDeque<_> = script.into_iter().collect();
    let result = install(&request, |step| {
        let (label, response) = script.pop_front().expect("unexpected installer effect");
        let wire = serde_json::to_value(&step).unwrap();
        assert_eq!(wire["action"], label);
        if let Some(id) = wire["containerId"].as_str() {
            assert_eq!(id, "4".repeat(64));
        }
        ready(match response {
            Response::Fixed(reply) => Ok(reply),
            Response::Echo => {
                let Step::Write { before, after } = step else {
                    panic!("only a write has a task acknowledgement");
                };
                let before = before.map(|t| serde_json::to_string(&t).unwrap());
                assert!(reverie_contracts::plan_move_transition::task_allowed(
                    before.as_deref(),
                    &serde_json::to_string(&after).unwrap()
                ));
                Ok(Reply::Written { task: Some(*after) })
            }
            Response::Lost => Err("lost Docker reply"),
        })
    })
    .await;
    assert!(script.is_empty());
    result
}

#[tokio::test]
async fn allocates_and_starts_only_after_durable_intents() {
    let initial = initial();
    let actual = run(
        request(None),
        [
            ("write", Response::Echo),
            ("find", Response::Fixed(Reply::Absent)),
            (
                "create",
                Response::Fixed(Reply::Container { id: "4".repeat(64) }),
            ),
            ("verify-fixed", Response::Fixed(Reply::Acknowledged)),
            ("write", Response::Echo),
            ("verify-created", Response::Fixed(Reply::Acknowledged)),
            ("write", Response::Echo),
            ("start", Response::Fixed(Reply::Acknowledged)),
            ("read-initial", observed(&initial)),
            ("write", Response::Echo),
        ],
    )
    .await;
    assert_eq!(actual, Ok(initial));
}

#[tokio::test]
async fn a_lost_create_needs_positive_evidence_of_the_original_helper() {
    let task = pending();
    assert_eq!(
        run(
            request(Some(task.clone())),
            [("find", Response::Fixed(Reply::Absent))]
        )
        .await,
        Err(Refusal::Evidence("DOCKER_PLAN_INSTALL_CREATE_UNCONFIRMED"))
    );
    assert_eq!(
        run(
            request(Some(task)),
            [
                (
                    "find",
                    Response::Fixed(Reply::Container { id: "4".repeat(64) })
                ),
                ("verify-fixed", Response::Fixed(Reply::Acknowledged)),
                ("write", Response::Echo),
                ("verify-created", Response::Lost),
            ]
        )
        .await,
        Err(Refusal::Effect("lost Docker reply"))
    );
}

#[tokio::test]
async fn a_lost_start_or_completed_task_only_reads_its_own_acknowledgement() {
    let initial = initial();
    assert_eq!(
        run(
            request(Some(allocated(Phase::StartIssued))),
            [
                ("read-initial", observed(&initial)),
                ("write", Response::Echo)
            ]
        )
        .await,
        Ok(initial.clone())
    );
    assert_eq!(
        run(
            request(Some(allocated(Phase::Completed))),
            [("read-initial", observed(&initial))]
        )
        .await,
        Ok(initial.clone())
    );
    let changed = Receipt {
        token_digest: "0".repeat(64),
        ..initial
    };
    assert_eq!(
        run(
            request(Some(allocated(Phase::Completed))),
            [("read-initial", observed(&changed))]
        )
        .await,
        Err(Refusal::Evidence("DOCKER_PLAN_INSTALL_ACK_CHANGED"))
    );
}

#[tokio::test]
async fn changed_journal_receipts_stop_before_effects_and_foreign_installs_cannot_complete() {
    let wrong = allocated(Phase::Created);
    assert_eq!(
        run(
            request(None),
            [(
                "write",
                Response::Fixed(Reply::Written { task: Some(wrong) })
            )]
        )
        .await,
        Err(Refusal::Evidence(TASK_CHANGED))
    );
    assert_eq!(
        run(
            request(None),
            [("write", Response::Fixed(Reply::Written { task: None }))]
        )
        .await,
        Err(Refusal::Evidence(TASK_CHANGED))
    );
    let changed = Task {
        configuration_digest: "0".repeat(64),
        ..pending()
    };
    assert_eq!(
        run(request(Some(changed)), []).await,
        Err(Refusal::Evidence(TASK_CHANGED))
    );
    let foreign = Receipt {
        home_ino: "9".into(),
        ..initial()
    };
    assert_eq!(
        run(
            request(Some(allocated(Phase::StartIssued))),
            [("read-initial", observed(&foreign))]
        )
        .await,
        Err(Refusal::Evidence(UNCONFIRMED))
    );
}
