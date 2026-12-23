use super::publication::adoption_offer;
use super::*;
use crate::{
    main_state,
    terminal_receipts::{Admission, InputOwner, SettledEffect, Tag, reserve},
};
use reverie_contracts::{
    boxed_provider::{DecisionSelection, Hooks, Incarnation, Pane},
    office_hook::boxed_claude_settings,
};
use reverie_core::provider_hooks::Generation;
use std::{
    fs::{self, DirBuilder},
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    sync::Barrier,
    thread,
};

struct Fixture {
    root: PathBuf,
    session: ProfileSessionId,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(private_fs::random_name("boxed-recovery-").unwrap());
        DirBuilder::new().mode(0o700).create(&root).unwrap();
        let session = ProfileSessionId::parse("33333333-3333-4333-8333-333333333333").unwrap();
        Self { root, session }
    }

    fn journal(&self) -> Journal<'_> {
        Journal::new(&self.root, &self.session)
    }

    fn publish_adoption(&self, attempt: &Attempt) {
        let previous = attempt.original.conversation.as_ref().unwrap().as_str();
        let row = serde_json::json!({
            "id": self.session.as_str(), "mode": "claude", "status": "idle",
            "docker": {"continuation": {"operationId": attempt.original.continuation.as_str()}},
            "resumeSessionId": previous,
            "claudeSessionChain": ["earlier"], "extra": {"legacy": true}
        })
        .to_string();
        let offer = adoption_offer(&self.root, &self.session).unwrap().unwrap();
        assert!(project_adoption(&self.root, &self.session, &row, "stale proof").is_err());
        let projected = project_adoption(&self.root, &self.session, &row, &offer).unwrap();
        let value: serde_json::Value = serde_json::from_str(&projected).unwrap();
        assert_eq!(value["extra"]["legacy"], true);
        assert_eq!(
            value["claudeSessionChain"],
            serde_json::json!(["earlier", previous, attempt.fresh_conversation().as_str()])
        );
        let file = self.root.join("state.json");
        let mut without_receipt = value;
        without_receipt
            .as_object_mut()
            .unwrap()
            .remove(crate::boxed_recovery::ADOPTION_RECEIPT_KEY);
        let previous = format!(r#"{{"sessions":{{"{}":{without_receipt}}}}}"#, self.session);
        main_state::publish(
            &file,
            None,
            previous.as_bytes(),
            main_state::SaveKind::Acknowledged,
            || true,
        )
        .unwrap();
        assert!(!publication_observed(&self.root, attempt).unwrap());
        let bytes = format!(r#"{{"sessions":{{"{}":{projected}}}}}"#, self.session);
        main_state::publish(
            &file,
            Some(previous.as_bytes()),
            bytes.as_bytes(),
            main_state::SaveKind::Acknowledged,
            || true,
        )
        .unwrap();
        assert!(publication_observed(&self.root, attempt).unwrap());
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

fn original(incarnation: u8) -> OriginalProvider {
    let pane = Pane {
        id: "%2".into(),
        pid: 41,
        start_ticks: "156".into(),
        hooks: Hooks::Generation(Generation::parse("old-hook".into()).unwrap()),
    };
    OriginalProvider::for_stop(
        NativeOperationId::from_random_bytes([1; 16]),
        Some(ProfileSessionId::parse("22222222-2222-4222-8222-222222222222").unwrap()),
        [incarnation; 32],
        OriginalDecision::new(&pane, DecisionSelection::Copy).unwrap(),
    )
}

fn launch(id: &NativeOperationId, model: &str) -> FreshClaudeLaunch {
    let settings = serde_json::to_string(&boxed_claude_settings()).unwrap();
    let argv = [
        "claude",
        "--session-id",
        id.as_str(),
        "--model",
        model,
        "--settings",
        &settings,
    ];
    FreshClaudeLaunch::checked(argv.map(str::to_owned).to_vec(), id).unwrap()
}

fn record_fresh(journal: &Journal<'_>, attempt: &Attempt, binding: [u8; 32]) -> Result<Attempt> {
    let generation = attempt.start_record().unwrap().generation().as_str();
    let pane = Pane {
        id: "%2".into(),
        pid: 42,
        start_ticks: "160".into(),
        hooks: Hooks::Generation(Generation::parse(generation.to_owned()).unwrap()),
    };
    let incarnation = Incarnation::decode(r#"{"Running":true,"Pid":8}"#).unwrap();
    journal.record_fresh_provider(attempt, binding, &pane, &incarnation, &"a".repeat(64))
}

fn require_durable_publication(fixture: &Fixture, observed: &Attempt) {
    let journal = fixture.journal();
    let directory = Directory::open_owner_writable(&fixture.root).unwrap();
    let lock = directory.lock_named("state.json.lock").unwrap();
    assert_eq!(
        journal
            .record_adoption(observed, &[9; 32])
            .unwrap_err()
            .code(),
        "STORE_LOCK_BUSY"
    );
    drop(lock);
    directory.close().unwrap();
    crate::faults::STATE.with(|state| {
        state.borrow_mut().hook = Some(Box::new(|point, _| {
            if point == crate::faults::Point::DirectorySync {
                Err(StoreError::io(std::io::Error::other(
                    "test recovery sync refusal",
                )))
            } else {
                Ok(())
            }
        }));
    });
    let cannot_confirm = journal.record_adoption(observed, &[9; 32]);
    crate::faults::reset();
    assert!(cannot_confirm.is_err());
    assert_eq!(journal.inspect().unwrap().as_ref(), Some(observed));
    assert!(input_held(&fixture.root, fixture.session.as_str()));
}

#[test]
fn reopening_a_dispatch_observes_the_same_attempt_without_reissuing() {
    let fixture = Fixture::new();
    let original_binding = original(4);
    let journal = fixture.journal();
    assert_eq!(journal.inspect().unwrap(), None);
    let reserved = journal.reserve(&original_binding).unwrap();
    let fresh = reserved.fresh_conversation();
    assert!(original_binding.distinct_from(&fixture.session, fresh));
    assert!(journal.claim_start(&reserved).is_err());
    let prepared = launch(fresh, "sonnet");
    assert!(matches!(
        journal.claim_stop(&reserved, &prepared).unwrap(),
        StopClaim::Dispatch(_)
    ));

    let reopened = fixture.journal();
    let stop_issued = reopened.reserve(&original_binding).unwrap();
    assert_eq!(stop_issued.fresh_conversation(), fresh);
    assert!(matches!(
        reopened
            .claim_stop(&reserved, &launch(fresh, "opus"))
            .unwrap(),
        StopClaim::Observed(Phase::StopIssued)
    ));
    assert_eq!(
        stop_issued.launch().unwrap().encode().unwrap(),
        prepared.encode().unwrap()
    );
    assert_eq!(
        reopened.confirm_stopped(&stop_issued).unwrap(),
        Outcome::Advanced
    );
    let stopped = reopened.inspect().unwrap().unwrap();
    let StartClaim::Dispatch(ticket) = reopened.claim_start(&stopped).unwrap() else {
        panic!("Expected the original start ticket");
    };
    let generation = ticket.attempt().start_record().unwrap().generation();
    assert_ne!(generation, fresh);

    let reopened = fixture.journal();
    let start_issued = reopened.inspect().unwrap().unwrap();
    assert_eq!(
        start_issued.start_record().unwrap().generation(),
        generation
    );
    assert!(matches!(
        reopened.claim_start(&stopped).unwrap(),
        StartClaim::Observed(Phase::StartIssued)
    ));
    assert!(reopened.record_adoption(&start_issued, &[9; 32]).is_err());
    let observed = record_fresh(&reopened, &start_issued, [9; 32]).unwrap();
    assert_eq!(observed.phase(), Phase::FreshObserved);
    assert!(input_held(&fixture.root, fixture.session.as_str()));
    assert!(record_fresh(&reopened, &start_issued, [8; 32]).is_err());
    assert!(reopened.confirm_cleanup(&observed, &[9; 32]).is_err());
    assert!(reopened.record_adoption(&observed, &[8; 32]).is_err());
    assert!(reopened.record_adoption(&observed, &[9; 32]).is_err());
    fixture.publish_adoption(&observed);
    require_durable_publication(&fixture, &observed);
    let adopted = reopened.record_adoption(&observed, &[9; 32]).unwrap();
    assert_eq!(adopted.phase(), Phase::Adopted);

    let reopened = fixture.journal();
    assert_eq!(reopened.inspect().unwrap(), Some(adopted.clone()));
    assert!(input_held(&fixture.root, fixture.session.as_str()));
    assert!(matches!(
        reopened.claim_start(&stopped).unwrap(),
        StartClaim::Observed(Phase::Adopted)
    ));
    assert_eq!(
        reopened.record_adoption(&observed, &[9; 32]).unwrap(),
        adopted
    );
    assert!(reopened.confirm_cleanup(&observed, &[9; 32]).is_err());
    assert!(reopened.confirm_cleanup(&adopted, &[8; 32]).is_err());
    let finished = reopened.confirm_cleanup(&adopted, &[9; 32]).unwrap();
    assert_eq!(finished.phase(), Phase::Finished);
    assert!(finished.launch().is_none());
    assert_eq!(
        reopened.confirm_cleanup(&adopted, &[9; 32]).unwrap(),
        finished
    );
    assert!(!input_held(&fixture.root, fixture.session.as_str()));
    assert_eq!(reopened.reserve(&original_binding).unwrap(), finished);
    assert_eq!(finished.fresh_conversation(), fresh);
    assert!(reopened.reserve(&original(5)).is_err());
    assert!(reopened.reserve_after(&original(5), &start_issued).is_err());
    let next = reopened.reserve_after(&original(5), &finished).unwrap();
    assert_eq!(next.phase(), Phase::Reserved);
    assert_ne!(next.fresh_conversation(), fresh);
    assert!(
        reopened
            .reserve_after(&original_binding, &finished)
            .is_err()
    );
}

#[test]
fn concurrent_dispatchers_advance_only_once_and_preserve_the_original_binding() {
    let fixture = Fixture::new();
    let reserved = fixture.journal().reserve(&original(4)).unwrap();
    let barrier = Barrier::new(2);
    thread::scope(|scope| {
        let dispatch = |model| {
            let journal = fixture.journal();
            let recipe = launch(reserved.fresh_conversation(), model);
            barrier.wait();
            let result = journal.claim_stop(&reserved, &recipe).unwrap();
            (recipe, result)
        };
        let a = scope.spawn(move || dispatch("sonnet"));
        let b = scope.spawn(move || dispatch("opus"));
        let outcomes = [a.join().unwrap(), b.join().unwrap()];
        let mut recorded = Vec::new();
        for (recipe, result) in outcomes {
            match result {
                StopClaim::Dispatch(ticket) => {
                    let expected = recipe.encode().unwrap();
                    assert_eq!(
                        ticket.attempt().launch().unwrap().encode().unwrap(),
                        expected
                    );
                    recorded.push(expected);
                }
                StopClaim::Observed(Phase::StopIssued) => {}
                _ => panic!("Expected issued stop or its observation"),
            }
        }
        assert_eq!(
            recorded,
            [fixture
                .journal()
                .inspect()
                .unwrap()
                .unwrap()
                .launch()
                .unwrap()
                .encode()
                .unwrap()]
        );
    });
    assert!(fixture.journal().reserve(&original(5)).is_err());
    let retained = fixture.journal().inspect().unwrap().unwrap();
    assert_eq!(retained.original, original(4));
    assert_eq!(retained.fresh_conversation(), reserved.fresh_conversation());
}

#[test]
fn a_mismatched_recipe_and_an_old_stopped_record_cannot_issue_dispatches() {
    let fixture = Fixture::new();
    let journal = fixture.journal();
    let mut reserved = journal.reserve(&original(4)).unwrap();
    let other = NativeOperationId::from_random_bytes([8; 16]);
    assert!(
        journal
            .claim_stop(&reserved, &launch(&other, "sonnet"))
            .is_err()
    );
    assert_eq!(journal.inspect().unwrap().as_ref(), Some(&reserved));

    reserved.phase = Phase::Stopped;
    let old = encode(&fixture.session, &reserved).unwrap();
    fs::write(fixture.root.join(&journal.leaf), &old).unwrap();
    let stopped = journal.inspect().unwrap().unwrap();
    assert!(stopped.launch().is_none());
    assert!(journal.claim_start(&stopped).is_err());
    assert_eq!(journal.inspect().unwrap(), Some(stopped));
    assert!(input_held(&fixture.root, fixture.session.as_str()));
}

#[test]
fn malformed_existing_record_cannot_admit_a_replacement() {
    let fixture = Fixture::new();
    let journal = fixture.journal();
    journal.reserve(&original(4)).unwrap();
    let file = fixture.root.join(&journal.leaf);
    let malformed = b"{\"version\":2}";
    fs::write(&file, malformed).unwrap();
    assert!(journal.inspect().is_err());
    assert!(journal.reserve(&original(4)).is_err());
    assert_eq!(fs::read(file).unwrap(), malformed);
}

#[test]
fn input_flight_and_pending_receipt_interlock_with_a_restart_safe_recovery_hold() {
    let fixture = Fixture::new();
    let session = &fixture.session;
    let original = original(4);
    let journal = fixture.journal();
    let owner = InputOwner::acquire(&fixture.root).unwrap();
    let tag = Tag {
        client_id: "boxed-guest".into(),
        seq: 1,
        fingerprint: "c".repeat(64),
    };
    let flight = owner.begin_input(session.as_str()).unwrap();
    assert!(
        owner
            .reserve_boxed_recovery(session, &original, None)
            .is_err()
    );
    let Admission::Reserved(receipt) = owner
        .reserve_attachment_input(&flight, tag.clone())
        .unwrap()
    else {
        panic!("Expected native input to reserve before recovery starts");
    };
    drop(flight);
    assert!(
        owner
            .reserve_boxed_recovery(session, &original, None)
            .is_err()
    );
    assert_eq!(journal.inspect().unwrap(), None);
    let flight = owner.begin_input(session.as_str()).unwrap();
    owner
        .settle_input(&flight, &receipt, SettledEffect::Confirmed)
        .unwrap();
    drop(flight);

    let reserved = owner
        .reserve_boxed_recovery(session, &original, None)
        .unwrap();
    drop(owner);
    let owner = InputOwner::acquire(&fixture.root).unwrap();
    assert!(owner.begin_input(session.as_str()).is_none());
    assert!(owner.begin_input("another-session").is_some());
    assert!(matches!(
        reserve(&fixture.root, session.as_str(), tag, "a".repeat(64)).unwrap(),
        Admission::Held
    ));
    assert_eq!(
        owner
            .reserve_boxed_recovery(session, &original, None)
            .unwrap(),
        reserved
    );

    let recipe = launch(reserved.fresh_conversation(), "sonnet");
    let StopClaim::Dispatch(ticket) = journal.claim_stop(&reserved, &recipe).unwrap() else {
        panic!("Expected a stop ticket");
    };
    assert_eq!(
        journal.confirm_stopped(ticket.attempt()).unwrap(),
        Outcome::Advanced
    );
    let stopped = journal.inspect().unwrap().unwrap();
    let StartClaim::Dispatch(ticket) = journal.claim_start(&stopped).unwrap() else {
        panic!("Expected a fresh start ticket");
    };
    let observed = record_fresh(&journal, ticket.attempt(), [9; 32]).unwrap();
    assert!(owner.begin_input(session.as_str()).is_none());
    fixture.publish_adoption(&observed);
    let adopted = journal.record_adoption(&observed, &[9; 32]).unwrap();
    assert!(owner.begin_input(session.as_str()).is_none());
    journal.confirm_cleanup(&adopted, &[9; 32]).unwrap();
    assert!(owner.begin_input(session.as_str()).is_some());
}
