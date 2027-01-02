use super::*;
use reverie_contracts::session_runtime_api::change::{AccountRefresh, RecipeRequest};
use wire::{ChangeId, ChangeRequest as Action};

fn begin(lane: &GraphLane) -> ChangeId {
    let wire::Reply::Change { id } = exchange(lane, Request::BeginChange { handle: handle(1) })
    else {
        panic!()
    };
    id
}

fn apply(lane: &GraphLane, id: ChangeId, request: Action) -> wire::Reply {
    exchange(
        lane,
        Request::Change {
            handle: handle(1),
            id,
            request,
        },
    )
}

fn replace() -> Action {
    Action::ReplaceRecipe {
        recipe: Box::new(RecipeRequest {
            mode: text("codex"),
            accepts_prompts: true,
            source: text("subscription:"),
            previous_legacy_field: None,
            legacy: None,
            subscription: None,
            custom_model: None,
            model: None,
            effort: None,
            effort_field: None,
            environment: vec![(text("CODEX_HOME"), text("new"))],
        }),
    }
}

fn refresh(value: &str) -> Action {
    Action::RefreshAccount {
        account: AccountRefresh {
            mode: text("claude"),
            source: text("subscription:"),
            subscription: None,
            environment: vec![(text("CODEX_HOME"), text(value))],
        },
    }
}

fn account(lane: &GraphLane) -> Option<Vec<u16>> {
    let reply = exchange(
        lane,
        Request::Environment {
            handle: handle(1),
            request: wire::EnvironmentRequest::Read {
                query: wire::EnvironmentRead::Get {
                    key: text("CODEX_HOME"),
                },
            },
        },
    );
    let wire::Reply::Environment {
        value: wire::EnvironmentReply::Value { value },
    } = reply
    else {
        panic!()
    };
    value
}

fn reject(lane: &GraphLane, owner: u64, id: ChangeId, request: Action) {
    let document = upload(
        lane,
        &Request::Change {
            handle: handle(owner),
            id,
            request,
        },
    );
    assert_eq!(
        lane.read(Transfer::Commit { handle: document }),
        Err(Refusal::REPLACED)
    );
}

#[test]
fn rollback_restores_the_same_conversation_and_account_exactly_once() {
    let lane = GraphLane::start().unwrap();
    create(&lane, 1);
    let snapshot = || exchange(&lane, Request::Read { handle: handle(1) });
    let before = snapshot();
    let id = begin(&lane);
    assert_eq!(apply(&lane, id, replace()), wire::Reply::Done);
    assert_ne!(snapshot(), before);
    assert_eq!(account(&lane), Some(text("new")));
    assert_eq!(
        apply(&lane, id, Action::Rollback),
        wire::Reply::Changed { value: true }
    );
    assert_eq!(snapshot(), before);
    assert_eq!(account(&lane), None);
    assert_eq!(
        apply(&lane, id, Action::Rollback),
        wire::Reply::Changed { value: false }
    );
}

#[test]
fn lost_application_reply_keeps_the_original_change_for_recovery() {
    let lane = GraphLane::start().unwrap();
    create(&lane, 1);
    let id = begin(&lane);
    let document = upload(
        &lane,
        &Request::Change {
            handle: handle(1),
            id,
            request: refresh("first"),
        },
    );
    lane.read(Transfer::Commit { handle: document }).unwrap();
    assert_eq!(download(&lane, document, false), wire::Reply::Done);
    assert_eq!(account(&lane), Some(text("first")));
    assert!(matches!(
        apply(&lane, id, refresh("replayed")),
        wire::Reply::Failure { .. }
    ));
    assert_eq!(account(&lane), Some(text("first")));
    assert_eq!(
        apply(&lane, id, Action::Rollback),
        wire::Reply::Changed { value: true }
    );
}

#[test]
fn foreign_session_and_abandoned_change_cannot_reach_original() {
    let lane = GraphLane::start().unwrap();
    create(&lane, 1);
    create(&lane, 2);
    let original = begin(&lane);
    let document = upload(&lane, &Request::BeginChange { handle: handle(1) });
    lane.read(Transfer::Commit { handle: document }).unwrap();
    let wire::Reply::Change { id } = download(&lane, document, false) else {
        panic!()
    };
    reject(&lane, 1, id, replace());
    reject(&lane, 2, original, replace());
    exchange(
        &lane,
        Request::Change {
            handle: handle(2),
            id: original,
            request: Action::Release,
        },
    );
    assert_eq!(apply(&lane, original, replace()), wire::Reply::Done);
    reject(&lane, 2, original, Action::Rollback);
    apply(&lane, original, Action::Release);
    reject(&lane, 1, original, Action::Rollback);
    assert_eq!(account(&lane), Some(text("new")));
}

#[test]
fn reassignment_revokes_both_captured_and_staged_changes_even_if_the_name_returns() {
    let lane = GraphLane::start().unwrap();
    create(&lane, 1);
    let staged = begin(&lane);
    assert_eq!(apply(&lane, staged, refresh("staged")), wire::Reply::Done);
    let waiting = begin(&lane);
    for owner in ["temporary", "owner"] {
        exchange(
            &lane,
            Request::AssignOwner {
                handle: handle(1),
                owner: Some(text(owner)),
            },
        );
    }
    assert!(matches!(
        apply(&lane, waiting, replace()),
        wire::Reply::Failure { .. }
    ));
    assert_eq!(
        apply(&lane, staged, Action::Rollback),
        wire::Reply::Changed { value: false }
    );
    assert_eq!(account(&lane), Some(text("staged")));
    let fresh = begin(&lane);
    assert_eq!(apply(&lane, fresh, refresh("fresh")), wire::Reply::Done);
}

#[test]
fn an_older_rollback_cannot_undo_a_later_refresh_with_the_same_runtime() {
    let lane = GraphLane::start().unwrap();
    create(&lane, 1);
    let first = begin(&lane);
    assert_eq!(apply(&lane, first, refresh("first")), wire::Reply::Done);
    let second = begin(&lane);
    assert_eq!(apply(&lane, second, refresh("second")), wire::Reply::Done);
    assert_eq!(
        apply(&lane, first, Action::Rollback),
        wire::Reply::Changed { value: false }
    );
    assert_eq!(account(&lane), Some(text("second")));
    assert_eq!(
        apply(&lane, second, Action::Rollback),
        wire::Reply::Changed { value: true }
    );
    assert_eq!(account(&lane), Some(text("first")));
}
