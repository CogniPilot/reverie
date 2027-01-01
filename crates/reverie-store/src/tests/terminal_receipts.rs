use super::Tree;
use crate::terminal_receipts::{
    Admission, GoalAction, GoalDraft, InputOwner, Reservation, START_CLIENT, SettledEffect,
    StagedGoal, State, Tag, claim_goal_enter, goal_history, input_hold, latest_confirmed, lookup,
    reserve, reserve_after, retire, save_staged_goal, settle, settle_effect, staged_goal,
};
use reverie_contracts::terminal_api::receipt_query::ReceiptQuery;

const SESSION: &str = "session-1";

#[test]
fn a_busy_terminal_receipt_does_not_hold_another_terminal() {
    let tree = Tree::new();
    let subject = "a".repeat(64);
    let first = reservation(reserve(&tree.root, SESSION, tag(1), subject.clone()).unwrap());
    let directory =
        crate::private_fs::Directory::open(&tree.root.join("terminal-input-receipts")).unwrap();
    let lock = directory
        .lock_named(".terminal-input-session-1.json.lock")
        .unwrap();
    assert!(settle(&tree.root, SESSION, &first, true).is_err());
    let second = reservation(reserve(&tree.root, "session-2", tag(1), subject.clone()).unwrap());
    settle(&tree.root, "session-2", &second, true).unwrap();
    assert_eq!(
        lookup(&tree.root, "session-2", &tag(1), &subject).unwrap(),
        State::Confirmed
    );
    drop(lock);
    settle(&tree.root, SESSION, &first, true).unwrap();
}

fn tag(seq: u64) -> Tag {
    Tag {
        client_id: "receipt-client".into(),
        seq,
        fingerprint: "e".repeat(64),
    }
}

#[test]
fn retirement_spends_only_the_original_attempt_and_leaves_a_successor_reserved() {
    let tree = Tree::new();
    let root = &tree.root;
    let subject = "a".repeat(64);
    let original = reservation(reserve(root, SESSION, tag(1), subject.clone()).unwrap());
    let operation = original.operation_id().unwrap();
    assert_eq!(
        input_hold(root, SESSION).unwrap().pending.as_ref(),
        Some(&original)
    );
    retire(root, SESSION, &original).unwrap();

    let after = input_hold(root, SESSION).unwrap();
    assert!(after.pending.is_none());
    assert_eq!(after.last_retired.as_deref(), Some(operation));
    assert_eq!(
        lookup(root, SESSION, &tag(1), &subject).unwrap(),
        State::Held
    );
    assert!(matches!(
        reserve(root, SESSION, tag(1), subject.clone()).unwrap(),
        Admission::Held
    ));
    let successor = reservation(reserve(root, SESSION, tag(2), subject).unwrap());
    assert!(retire(root, SESSION, &original).is_err());
    assert!(settle(root, SESSION, &original, true).is_err());
    assert_eq!(input_hold(root, SESSION).unwrap().pending, Some(successor));
}

fn reservation(admission: Admission) -> Reservation {
    let Admission::Reserved(reservation) = admission else {
        panic!("Expected a fresh reservation");
    };
    reservation
}

#[test]
fn internal_mux_inputs_order_retries_without_spending_client_sequences() {
    let tree = Tree::new();
    let root = &tree.root;
    let owner = InputOwner::acquire(root).unwrap();
    let flight = owner.begin_input(SESSION).unwrap();
    let tagged = reservation(owner.reserve_mux_input(&flight, tag(1)).unwrap());
    owner
        .settle_input(&flight, &tagged, SettledEffect::Confirmed)
        .unwrap();
    let internal = reservation(
        owner
            .reserve_internal_mux_input(&flight, tag(1).fingerprint)
            .unwrap(),
    );
    assert!(matches!(
        owner
            .reserve_internal_mux_input(&flight, tag(1).fingerprint)
            .unwrap(),
        Admission::Busy
    ));
    owner
        .settle_input(&flight, &internal, SettledEffect::Confirmed)
        .unwrap();

    assert!(owner.reserve_mux_retry(&flight, &tagged).unwrap().is_none());
    let retry = owner
        .reserve_mux_retry(&flight, &internal)
        .unwrap()
        .unwrap();
    owner
        .settle_input(&flight, &retry, SettledEffect::Confirmed)
        .unwrap();
    let raw = reservation(
        owner
            .reserve_internal_attachment_input(&flight, tag(1).fingerprint)
            .unwrap(),
    );
    owner
        .settle_input(&flight, &raw, SettledEffect::Confirmed)
        .unwrap();
    assert!(owner.reserve_mux_retry(&flight, &retry).unwrap().is_none());
    let ledger: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("terminal-input-receipts").join("session-1.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        ledger["watermarks"],
        serde_json::json!({ "receipt-client": 1 })
    );
    assert_eq!(ledger["recent"].as_array().unwrap().len(), 3);
}

#[test]
fn attachment_recovery_spends_only_the_interrupted_lease_and_original_tag() {
    let tree = Tree::new();
    let root = &tree.root;
    let original = {
        let owner = InputOwner::acquire(root).unwrap();
        let flight = owner.begin_input(SESSION).unwrap();
        let original = reservation(owner.reserve_attachment_input(&flight, tag(1)).unwrap());
        assert!(owner.begin_input(SESSION).is_none());
        assert!(!owner.recover_previous_attachment_input(&flight).unwrap());
        assert!(retire(root, SESSION, &original).is_err());
        original
    };

    let owner = InputOwner::acquire(root).unwrap();
    let flight = owner.begin_input(SESSION).unwrap();
    assert!(owner.recover_previous_attachment_input(&flight).unwrap());
    assert!(!owner.recover_previous_attachment_input(&flight).unwrap());
    assert!(!owner.attachment_input_held(SESSION, None).unwrap());
    assert!(owner.attachment_input_held(SESSION, Some(&tag(1))).unwrap());
    assert!(matches!(
        owner.reserve_attachment_input(&flight, tag(1)).unwrap(),
        Admission::Held
    ));
    let successor = reservation(owner.reserve_attachment_input(&flight, tag(2)).unwrap());
    assert!(owner.retire_attachment_input(&flight, &original).is_err());
    assert_eq!(
        input_hold(root, SESSION).unwrap().pending.as_ref(),
        Some(&successor)
    );
    owner.retire_attachment_input(&flight, &successor).unwrap();

    let paste = reservation(reserve(root, SESSION, tag(3), "a".repeat(64)).unwrap());
    assert!(!owner.recover_previous_attachment_input(&flight).unwrap());
    assert!(owner.retire_attachment_input(&flight, &paste).is_err());
    assert_eq!(input_hold(root, SESSION).unwrap().pending, Some(paste));
}

#[test]
fn a_staged_goal_survives_reopen_but_an_enter_claim_cannot_be_replayed() {
    let tree = Tree::new();
    let root = &tree.root;
    let subject = "a".repeat(64);
    let start = Tag {
        client_id: START_CLIENT.into(),
        ..tag(1)
    };
    let original = StagedGoal {
        reservation: reservation(reserve(root, SESSION, start.clone(), subject.clone()).unwrap()),
        draft: GoalDraft {
            action: GoalAction::Set,
            start: start.clone(),
            visible_at: None,
        },
    };
    assert!(staged_goal(root, SESSION).unwrap().is_none());
    assert!(claim_goal_enter(root, SESSION, &original).is_err());
    save_staged_goal(root, SESSION, &original).unwrap();
    let reopened = staged_goal(root, SESSION).unwrap().unwrap();
    assert_eq!(reopened.draft, original.draft);
    assert!(reopened.reservation.matches(&start, &subject));
    claim_goal_enter(root, SESSION, &reopened).unwrap();
    assert!(staged_goal(root, SESSION).unwrap().is_none());
    assert!(claim_goal_enter(root, SESSION, &original).is_err());
    assert_eq!(
        lookup(root, SESSION, &start, &subject).unwrap(),
        State::Reserved
    );
    settle(root, SESSION, &original.reservation, true).unwrap();
    assert!(save_staged_goal(root, SESSION, &original).is_err());
    assert!(latest_confirmed(root, SESSION, &start, &subject).unwrap());
}

#[test]
fn pending_and_confirmed_input_fence_retries_and_successor_panes() {
    let tree = Tree::new();
    let root = &tree.root;
    let subject = "a".repeat(64);
    let next = "b".repeat(64);
    let original = {
        let _owner = InputOwner::acquire(root).unwrap();
        assert!(InputOwner::acquire(root).is_err());
        reservation(reserve(root, SESSION, tag(1), subject.clone()).unwrap())
    };
    let _owner = InputOwner::acquire(root).unwrap();
    assert_eq!(
        lookup(root, SESSION, &tag(1), &subject).unwrap(),
        State::Reserved
    );
    assert_eq!(lookup(root, SESSION, &tag(1), &next).unwrap(), State::Held);
    let mut altered = tag(1);
    altered.fingerprint = "f".repeat(64);
    assert_eq!(
        lookup(root, SESSION, &altered, &subject).unwrap(),
        State::Held
    );
    assert!(matches!(
        reserve(root, SESSION, tag(1), subject.clone()).unwrap(),
        Admission::Held
    ));
    assert!(matches!(
        reserve(root, SESSION, tag(2), next.clone()).unwrap(),
        Admission::Busy
    ));
    settle(root, SESSION, &original, true).unwrap();
    assert_eq!(
        lookup(root, SESSION, &tag(1), &subject).unwrap(),
        State::Confirmed
    );
    assert_eq!(lookup(root, SESSION, &tag(1), &next).unwrap(), State::Held);
    assert!(matches!(
        reserve(root, SESSION, tag(1), subject.clone()).unwrap(),
        Admission::Confirmed
    ));
    assert!(latest_confirmed(root, SESSION, &tag(1), &subject).unwrap());
    assert!(!latest_confirmed(root, SESSION, &tag(1), &next).unwrap());

    let successor = reservation(reserve(root, SESSION, tag(2), next.clone()).unwrap());
    assert!(!latest_confirmed(root, SESSION, &tag(1), &subject).unwrap());
    settle(root, SESSION, &successor, true).unwrap();
    assert!(!latest_confirmed(root, SESSION, &tag(1), &subject).unwrap());
    assert!(latest_confirmed(root, SESSION, &tag(2), &next).unwrap());
}

#[test]
fn a_definite_refusal_never_releases_a_new_reservation() {
    let tree = Tree::new();
    let root = &tree.root;
    let subject = "a".repeat(64);
    let old = reservation(reserve(root, SESSION, tag(3), subject.clone()).unwrap());
    settle(root, SESSION, &old, false).unwrap();
    let retry = reservation(reserve(root, SESSION, tag(3), subject.clone()).unwrap());
    assert!(settle(root, SESSION, &old, true).is_err());
    assert_eq!(
        lookup(root, SESSION, &tag(3), &subject).unwrap(),
        State::Reserved
    );
    settle(root, SESSION, &retry, true).unwrap();
    assert_eq!(
        lookup(root, SESSION, &tag(3), &subject).unwrap(),
        State::Confirmed
    );
}

#[test]
fn exact_utf16_receipts_for_typed_unsent_survive_reopen() {
    let tree = Tree::new();
    let root = &tree.root;
    let subject = "a".repeat(64);
    let client = |units: Vec<u16>| {
        Tag::try_from(ReceiptQuery {
            client_id: units,
            seq: 1,
            fingerprint: tag(1).fingerprint,
        })
        .unwrap()
    };
    assert_eq!(client("receipt-client".encode_utf16().collect()), tag(1));
    let original_tag = client(vec![0xd800]);
    let other_tag = client(vec![0xd801]);
    assert_ne!(original_tag, other_tag);
    {
        let _owner = InputOwner::acquire(root).unwrap();
        let original =
            reservation(reserve(root, SESSION, original_tag.clone(), subject.clone()).unwrap());
        settle_effect(root, SESSION, &original, SettledEffect::TypedUnsent).unwrap();
    }

    let _owner = InputOwner::acquire(root).unwrap();
    assert!(input_hold(root, SESSION).unwrap().pending.is_none());
    assert_eq!(
        lookup(root, SESSION, &original_tag, &subject).unwrap(),
        State::TypedUnsent
    );
    assert_eq!(
        lookup(root, SESSION, &original_tag, &"b".repeat(64)).unwrap(),
        State::Held
    );
    assert_eq!(
        lookup(root, SESSION, &other_tag, &subject).unwrap(),
        State::Unknown
    );
    assert!(!latest_confirmed(root, SESSION, &original_tag, &subject).unwrap());
    assert!(matches!(
        reserve(root, SESSION, original_tag, subject.clone()).unwrap(),
        Admission::TypedUnsent
    ));
    assert!(matches!(
        reserve(root, SESSION, other_tag, subject).unwrap(),
        Admission::Reserved(_)
    ));
}

#[test]
fn a_following_goal_command_requires_the_latest_input_and_exact_pane() {
    let tree = Tree::new();
    let root = &tree.root;
    let pane = "a".repeat(64);
    let start = reservation(reserve(root, SESSION, tag(1), pane.clone()).unwrap());
    settle(root, SESSION, &start, true).unwrap();
    assert!(matches!(
        reserve_after(root, SESSION, tag(2), "b".repeat(64), &tag(1)).unwrap(),
        Admission::Held
    ));
    let clear = reservation(reserve_after(root, SESSION, tag(2), pane.clone(), &tag(1)).unwrap());
    settle(root, SESSION, &clear, false).unwrap();
    assert!(latest_confirmed(root, SESSION, &tag(1), &pane).unwrap());

    let uncertain = reservation(reserve(root, SESSION, tag(3), pane.clone()).unwrap());
    assert!(matches!(
        reserve_after(root, SESSION, tag(4), pane.clone(), &tag(1)).unwrap(),
        Admission::Busy
    ));
    retire(root, SESSION, &uncertain).unwrap();
    assert!(!latest_confirmed(root, SESSION, &tag(1), &pane).unwrap());
    assert!(matches!(
        reserve_after(root, SESSION, tag(4), pane, &tag(1)).unwrap(),
        Admission::Held
    ));
}

#[test]
fn goal_resumes_keep_ownership_until_another_input_or_retirement() {
    let tree = Tree::new();
    let root = &tree.root;
    let subject = "a".repeat(64);
    let original = tag(1);
    let start = reservation(reserve(root, SESSION, original.clone(), subject.clone()).unwrap());
    settle(root, SESSION, &start, true).unwrap();
    let history = goal_history(root, SESSION, &original, &subject)
        .unwrap()
        .unwrap();
    assert_eq!(history.latest, original);
    assert!(history.resumed.is_none());
    let next = history.next_resume(100);
    let resumed = reservation(
        reserve_after(
            root,
            SESSION,
            next.clone(),
            subject.clone(),
            &history.latest,
        )
        .unwrap(),
    );
    assert!(
        goal_history(root, SESSION, &original, &subject)
            .unwrap()
            .is_none()
    );
    settle(root, SESSION, &resumed, true).unwrap();

    let history = goal_history(root, SESSION, &original, &subject)
        .unwrap()
        .unwrap();
    assert_eq!(history.latest, next);
    assert_eq!(history.resumed.unwrap().count, 1);
    assert!(
        goal_history(root, SESSION, &tag(2), &subject)
            .unwrap()
            .is_none()
    );
    assert!(
        goal_history(root, SESSION, &original, &"b".repeat(64))
            .unwrap()
            .is_none()
    );
    let again = history.next_resume(200);
    let resumed_again =
        reservation(reserve_after(root, SESSION, again, subject.clone(), &history.latest).unwrap());
    settle(root, SESSION, &resumed_again, true).unwrap();
    let history = goal_history(root, SESSION, &original, &subject)
        .unwrap()
        .unwrap();
    assert_eq!(history.resumed.unwrap().count, 2);
    let uncertain = reservation(
        reserve_after(root, SESSION, tag(300), subject.clone(), &history.latest).unwrap(),
    );
    retire(root, SESSION, &uncertain).unwrap();
    assert!(
        goal_history(root, SESSION, &original, &subject)
            .unwrap()
            .is_none()
    );
}
