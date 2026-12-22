use super::*;
use crate::engine_metadata::boxed_provider::{
    live_pane,
    tests::{container, pane, worker},
};
use reverie_contracts::{boxed_provider::DecisionSelection, office_hook::boxed_claude_settings};
use reverie_store::boxed_recovery::input_held;
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

pub(super) struct Fixture {
    root: PathBuf,
    target: BoxedProviderTarget,
    cancellation: CancellationToken,
}

impl Fixture {
    pub(super) fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "rv-stop-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        Self {
            root,
            target: worker(),
            cancellation: CancellationToken::new(),
        }
    }

    pub(super) fn scope(&self) -> BoxedRecoveryScope<'_> {
        BoxedRecoveryScope {
            target: &self.target,
            root: &self.root,
            provider_source_digest: "b7c9bd720ae50e3c656cc95a2810841269c970a95b54b71c76eadbf5cb60be3a",
            cancellation: &self.cancellation,
            deadline: Instant::now() + Duration::from_secs(1),
        }
    }

    pub(super) fn original(&self, generation: &str) -> OriginalProvider {
        let choice = decision(&self.target, generation);
        let container = self
            .target
            .inspect(&container(&self.target).to_string())
            .unwrap();
        OriginalProvider::for_stop(
            self.target.probe.operation.clone(),
            None,
            self.scope().binding(&container, &choice),
            choice,
        )
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

fn decision(target: &BoxedProviderTarget, generation: &str) -> OriginalDecision {
    OriginalDecision::new(
        &live_pane(target, pane(generation)).unwrap(),
        DecisionSelection::Copy,
    )
    .unwrap()
}

pub(super) fn launch(conversation: &NativeOperationId, model: &str) -> FreshClaudeLaunch {
    let fixed = serde_json::to_string(&boxed_claude_settings()).unwrap();
    let args = [
        "claude",
        "--session-id",
        conversation.as_str(),
        "--model",
        model,
        "--settings",
        &fixed,
    ]
    .map(str::to_owned)
    .to_vec();
    FreshClaudeLaunch::checked(args, conversation).unwrap()
}

#[test]
fn a_lost_stop_reply_reopens_as_observation_with_the_original_pane() {
    let fixture = Fixture::new();
    let scope = fixture.scope();
    let journal = scope.journal();
    let input = InputOwner::acquire(&fixture.root).unwrap();
    let reserved = input
        .reserve_boxed_recovery(
            &fixture.target.probe.session,
            &fixture.original("first"),
            None,
        )
        .unwrap();
    let awaiting = StopProgress::AwaitingProof {
        signal_acknowledged: false,
    };
    let recipe = launch(reserved.fresh_conversation(), "sonnet");
    assert_eq!(
        claim_and_dispatch(&journal, &reserved, &recipe, |ticket| {
            assert_eq!(ticket.attempt().phase(), Phase::StopIssued);
            assert_eq!(
                journal.inspect().unwrap().unwrap().phase(),
                Phase::StopIssued
            );
            assert_eq!(
                ticket.attempt().launch().unwrap().encode().unwrap(),
                recipe.encode().unwrap()
            );
            false
        })
        .unwrap(),
        awaiting
    );
    drop(input);
    let _reopened_input = InputOwner::acquire(&fixture.root).unwrap();
    let reopened = scope.journal();
    let issued = reopened.inspect().unwrap().unwrap();
    assert_eq!(
        issued.original_decision(),
        Some(&decision(&fixture.target, "first"))
    );
    assert_eq!(issued.fresh_conversation(), reserved.fresh_conversation());
    let different = launch(reserved.fresh_conversation(), "opus");
    assert_eq!(
        claim_and_dispatch(&reopened, &reserved, &different, |_| panic!(
            "already dispatched"
        ))
        .unwrap(),
        awaiting
    );
    assert_eq!(
        reopened
            .inspect()
            .unwrap()
            .unwrap()
            .launch()
            .unwrap()
            .encode()
            .unwrap(),
        recipe.encode().unwrap()
    );
    assert_eq!(
        reopened.abandon_unissued(&reserved).unwrap(),
        Phase::StopIssued
    );

    for (report, allowed) in [
        (None, true),
        (Some(RecoveryStop::SignalAccepted), true),
        (Some(RecoveryStop::Stopped), false),
    ] {
        assert_eq!(
            settle_observation(&reopened, &issued, report, &|| allowed).unwrap(),
            awaiting
        );
    }
    assert_eq!(
        settle_observation(&reopened, &issued, Some(RecoveryStop::Stopped), &|| true).unwrap(),
        StopProgress::Journaled(Phase::Stopped)
    );
    assert!(input_held(
        &fixture.root,
        fixture.target.probe.session.as_str()
    ));
}

#[test]
fn only_the_exact_unissued_reservation_can_be_abandoned_and_replaced() {
    let fixture = Fixture::new();
    let scope = fixture.scope();
    let journal = scope.journal();
    let input = InputOwner::acquire(&fixture.root).unwrap();
    let original = fixture.original("first");
    let session = &fixture.target.probe.session;
    let reserved = input
        .reserve_boxed_recovery(session, &original, None)
        .unwrap();
    assert!(input_held(&fixture.root, session.as_str()));
    assert_eq!(
        journal.abandon_unissued(&reserved).unwrap(),
        Phase::Abandoned
    );
    assert!(!input_held(&fixture.root, session.as_str()));
    assert_eq!(
        claim_and_dispatch(
            &journal,
            &reserved,
            &launch(reserved.fresh_conversation(), "sonnet"),
            |_| panic!("abandoned")
        )
        .unwrap(),
        StopProgress::Journaled(Phase::Abandoned)
    );
    let archived = journal.inspect().unwrap().unwrap();
    let next = input
        .reserve_boxed_recovery(session, &original, Some(&archived))
        .unwrap();
    assert_ne!(next.fresh_conversation(), reserved.fresh_conversation());
    assert!(journal.abandon_unissued(&reserved).is_err());
}

#[test]
fn stop_evidence_binds_the_retained_decision_and_docker_incarnation() {
    let fixture = Fixture::new();
    let scope = fixture.scope();
    let mut engine = container(&fixture.target);
    let incarnation = fixture.target.inspect(&engine.to_string()).unwrap();
    let original = decision(&fixture.target, "first");
    let binding = scope.binding(&incarnation, &original);
    engine["State"]["StartedAt"] = serde_json::json!("replacement");
    let replacement = fixture.target.inspect(&engine.to_string()).unwrap();
    assert_ne!(binding, scope.binding(&replacement, &original));
    let changed_source = BoxedRecoveryScope {
        provider_source_digest: "another-source",
        ..scope
    };
    assert_ne!(binding, changed_source.binding(&incarnation, &original));
    assert_ne!(
        binding,
        scope.binding(&incarnation, &decision(&fixture.target, "second"))
    );
    let different_selection =
        OriginalDecision::new(&original.pane().unwrap(), DecisionSelection::Exit).unwrap();
    assert_ne!(binding, scope.binding(&incarnation, &different_selection));
}

#[test]
fn timed_stop_proof_requires_continuous_reads_of_the_exact_original_provider() {
    let fixture = Fixture::new();
    let scope = fixture.scope();
    let incarnation = fixture
        .target
        .inspect(&container(&fixture.target).to_string())
        .unwrap();
    let mut watch = BoxedDecisionWatch::default();
    let start = Instant::now();
    let sample = |watch: &mut BoxedDecisionWatch, minute: u64, generation| {
        let now = start + Duration::from_secs(60 * minute);
        let original = decision(&fixture.target, generation);
        let binding = scope.binding(&incarnation, &original);
        watch.observe_at(Some(BoxedDecision::new(original, binding, now)), now)
    };
    for minute in 0..15 {
        assert!(sample(&mut watch, minute, "first").is_none());
    }
    assert!(sample(&mut watch, 15, "replacement").is_none());
    for minute in 16..30 {
        assert!(sample(&mut watch, minute, "replacement").is_none());
    }
    let expired = sample(&mut watch, 30, "replacement").unwrap();
    let now = start + Duration::from_secs(30 * 60);
    let original = decision(&fixture.target, "first");
    let binding = scope.binding(&incarnation, &original);
    assert!(!expired.matches(&BoxedDecision::new(original, binding, now)));
    assert!(expired.current_at(now));
    assert!(!expired.current_at(now + Duration::from_secs(60)));
    assert!(
        watch
            .observe_at(None, now + Duration::from_secs(1))
            .is_none()
    );
    assert!(sample(&mut watch, 31, "replacement").is_none());
}
