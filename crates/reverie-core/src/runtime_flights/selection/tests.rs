use super::{
    OwnerRestartEffect::*, OwnerRestartFeedback::*, SelectionDriver, SelectionEffect::*,
    SelectionKind::*, SelectionOutcome, SelectionReply,
};
use crate::runtime_flights::attached_start::SessionRuntimeFlights;
use std::{
    convert::Infallible,
    future::{Future, ready},
    pin::pin,
    task::{Context, Poll, Waker},
};

const ID: &[u16] = &[5, 7];

fn drive(
    driver: &SelectionDriver,
    mut answer: impl FnMut(super::SelectionEffect) -> SelectionReply,
) -> SelectionOutcome {
    let mut run = pin!(driver.run(|effect| ready(Ok::<_, Infallible>(answer(effect)))));
    let mut context = Context::from_waker(Waker::noop());
    let Poll::Ready(Ok(outcome)) = run.as_mut().poll(&mut context) else {
        panic!("an immediate reply must advance the operation");
    };
    outcome
}

fn inspect(
    kind: super::SelectionKind,
    at: super::SelectionEffect,
    answer: super::OwnerRestartFeedback,
) -> (SelectionOutcome, Vec<super::SelectionEffect>) {
    let mut flights = SessionRuntimeFlights::default();
    let (generation, driver) = flights.claim_selection(ID.to_vec(), kind).unwrap();
    assert!(flights.claim_selection(ID.to_vec(), Model).is_none());
    let mut seen = vec![];
    let result = drive(&driver, |effect| {
        seen.push(effect);
        SelectionReply::Observed(if at == effect { answer } else { Completed })
    });
    assert_eq!(
        drive(&driver, |_| panic!("replayed")),
        SelectionOutcome::Stale
    );
    assert!(flights.release(ID, generation));
    (result, seen)
}

#[test]
fn failed_mux_selection_restores_memory_without_dispatch_or_publication() {
    let (outcome, seen) = inspect(Mode, SetMux, Refused);
    assert_eq!(outcome, SelectionOutcome::Stale);
    assert_eq!(
        seen,
        [InspectPane, AuditRequest, SelectMode, SetMux, RestoreMode]
    );
}

#[test]
fn confirmed_and_uncertain_restarts_cannot_trigger_restoration() {
    let (outcome, seen) = inspect(Mode, Restart(Launch), Completed);
    assert_eq!(outcome, SelectionOutcome::Started);
    assert_eq!(
        &seen[4..],
        [
            Restart(ClaimIntent),
            Restart(Launch),
            AcceptMode,
            Persist,
            Project,
            Notify,
            Survivors,
            AuditSuccess
        ]
    );
    let (outcome, seen) = inspect(Mode, Restart(Launch), DispatchUnconfirmed);
    assert_eq!(outcome, SelectionOutcome::Held);
    assert_eq!(
        &seen[4..],
        [
            Restart(ClaimIntent),
            Restart(Launch),
            Restart(PreserveUnconfirmed),
            HoldMode,
            Persist,
            Project,
            Notify
        ]
    );
    let (outcome, seen) = inspect(Mode, Project, Failed);
    assert_eq!(outcome, SelectionOutcome::Failed(Project));
    assert_eq!(&seen[6..], [AcceptMode, Persist, Project]);
}

#[test]
fn only_a_refused_cli_launch_restores_the_mode_and_model_edits_keep_the_selection() {
    let (outcome, seen) = inspect(Mode, Restart(Launch), Refused);
    assert_eq!(outcome, SelectionOutcome::Restored);
    assert_eq!(
        &seen[6..],
        [
            Restart(Rollback),
            RestoreMode,
            RestoreMux,
            Persist,
            Project,
            Notify,
            AuditFailure
        ]
    );
    let (outcome, seen) = inspect(Model, Restart(Launch), Refused);
    assert_eq!(outcome, SelectionOutcome::Configured);
    assert_eq!(
        seen,
        [
            ConfigureModel,
            RetireConfig,
            WarmModel,
            Restart(ClaimIntent),
            Restart(Launch),
            Restart(Rollback),
            Persist,
            Project,
            Notify
        ]
    );
    let (outcome, seen) = inspect(Model, Restart(Launch), DispatchUnconfirmed);
    assert_eq!(outcome, SelectionOutcome::Failed(Restart(Launch)));
    assert_eq!(seen.last(), Some(&Restart(PreserveUnconfirmed)));
}

#[test]
fn revocation_during_any_callback_cannot_continue_on_a_replacement_claim() {
    for kind in [Mode, Model] {
        let (_, sequence) = inspect(kind, Restart(Launch), Completed);
        for count in 1..=sequence.len() {
            revoke_after(kind, &sequence[..count]);
        }
    }
}

fn revoke_after(kind: super::SelectionKind, expected: &[super::SelectionEffect]) {
    let mut flights = SessionRuntimeFlights::default();
    let (generation, driver) = flights.claim_selection(ID.to_vec(), kind).unwrap();
    let mut seen = vec![];
    let outcome = drive(&driver, |effect| {
        seen.push(effect);
        if seen.len() == expected.len() {
            assert!(flights.release(ID, generation));
            assert!(flights.claim_change(ID.to_vec()).is_some());
        }
        SelectionReply::Observed(Completed)
    });
    assert_eq!(outcome, SelectionOutcome::Stale);
    assert_eq!(seen, expected);
    assert!(!flights.release(ID, generation));
}
