use super::*;
use crate::engine_metadata::boxed_provider::{
    live_pane,
    recovery::tests::{Fixture, launch},
    tests::{container, pane},
};
use reverie_store::{
    boxed_recovery::{StopClaim, input_held},
    main_state,
};

fn stopped(fixture: &Fixture) -> Attempt {
    let scope = fixture.scope();
    let input = InputOwner::acquire(scope.root).unwrap();
    let journal = scope.journal();
    let reserved = input
        .reserve_boxed_recovery(
            &scope.target.probe.session,
            &fixture.original("original"),
            None,
        )
        .unwrap();
    let recipe = launch(reserved.fresh_conversation(), "sonnet");
    let StopClaim::Dispatch(ticket) = journal.claim_stop(&reserved, &recipe).unwrap() else {
        panic!("Expected a stop ticket");
    };
    journal.confirm_stopped(ticket.attempt()).unwrap();
    journal.inspect().unwrap().unwrap()
}

#[test]
fn a_lost_launch_reply_reopens_with_the_original_generation_and_no_second_ticket() {
    let fixture = Fixture::new();
    let stopped = stopped(&fixture);
    let scope = fixture.scope();
    let journal = scope.journal();
    let recipe = launch(stopped.fresh_conversation(), "sonnet")
        .encode()
        .unwrap();
    let binding: [u8; 32] = Sha256::digest(recipe.as_bytes()).into();
    let result = claim_and_start(&journal, &stopped, |ticket| {
        let saved = journal.inspect().unwrap().unwrap();
        assert_eq!(saved, *ticket.attempt());
        assert_eq!(saved.phase(), Phase::StartIssued);
        assert_eq!(saved.start_record().unwrap().launch_binding(), &binding);
        assert_ne!(
            saved.start_record().unwrap().generation(),
            saved.fresh_conversation()
        );
        false
    })
    .unwrap();
    assert!(matches!(
        result,
        StartProgress::AwaitingProof {
            spawn_acknowledged: false
        }
    ));

    let reopened = scope.journal();
    let issued = reopened.inspect().unwrap().unwrap();
    assert_eq!(issued.launch().unwrap().encode().unwrap(), recipe);
    let result = claim_and_start(&reopened, &stopped, |_| panic!("duplicate launch")).unwrap();
    assert!(matches!(
        result,
        StartProgress::AwaitingProof {
            spawn_acknowledged: false
        }
    ));
    assert!(input_held(scope.root, scope.target.probe.session.as_str()));
}

#[test]
fn fresh_worker_evidence_stays_held_and_cannot_be_replaced_by_a_different_process() {
    let fixture = Fixture::new();
    let stopped = stopped(&fixture);
    let scope = fixture.scope();
    let journal = scope.journal();
    claim_and_start(&journal, &stopped, |_| true).unwrap();
    let issued = journal.inspect().unwrap().unwrap();
    let generation = issued.start_record().unwrap().generation();
    let engine = scope
        .target
        .inspect(&container(scope.target).to_string())
        .unwrap();
    let mut fresh = LiveBoxedProvider {
        container: engine.clone(),
        pane: live_pane(scope.target, pane(generation.as_str())).unwrap(),
    };
    fresh.pane.pid += 1;
    let binding = scope
        .fresh_binding(&issued, &fresh.container, &fresh.pane)
        .unwrap();
    let found = journal
        .record_fresh_provider(
            &issued,
            binding,
            &fresh.pane,
            &fresh.container,
            scope.provider_source_digest,
        )
        .unwrap();
    assert_eq!(found.phase(), Phase::FreshObserved);
    assert!(input_held(scope.root, scope.target.probe.session.as_str()));
    assert!(
        scope
            .adopted_binding(&found, &fresh.container, &fresh.pane)
            .is_none()
    );
    let session = &scope.target.probe.session;
    let row = serde_json::json!({"id":session.as_str(),"docker":{"continuation":{
        "operationId":scope.target.probe.operation.as_str()}},
        "claudeSessionChain":[issued.fresh_conversation().as_str()],
        "__boxedRecoveryAdoptionV1":{"conversation":issued.fresh_conversation().as_str(),
            "generation":generation.as_str(),"providerBinding":binding},
    })
    .to_string();
    let bytes = format!(r#"{{"sessions":{{"{session}":{row}}}}}"#);
    main_state::publish(
        &scope.root.join("state.json"),
        None,
        bytes.as_bytes(),
        main_state::SaveKind::Acknowledged,
        || true,
    )
    .unwrap();
    let adopted = journal.record_adoption(&found, &binding).unwrap();
    assert_eq!(
        scope.adopted_binding(&adopted, &fresh.container, &fresh.pane),
        Some(binding)
    );
    let mut replacement = fresh;
    replacement.pane.pid += 1;
    let different = scope
        .fresh_binding(&issued, &replacement.container, &replacement.pane)
        .unwrap();
    assert_ne!(binding, different);
    assert!(
        journal
            .record_fresh_provider(
                &issued,
                different,
                &replacement.pane,
                &replacement.container,
                scope.provider_source_digest
            )
            .is_err()
    );
    assert!(
        scope
            .adopted_binding(&adopted, &replacement.container, &replacement.pane)
            .is_none()
    );
}
