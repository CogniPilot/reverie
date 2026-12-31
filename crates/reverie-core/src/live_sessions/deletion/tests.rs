use super::*;
use crate::live_sessions::SessionAccess;
use crate::provider_hooks::Authority;
use crate::{live_sessions::SessionIdentity, session_terminal::runtime::Runtime};
use crate::{
    live_sessions::test_session,
    session_terminal::{
        PanePlacement, StopClient, StopClientEffect, StopMuxEffect, TerminalClientKind,
    },
};
use std::cell::RefCell;

fn terminal() -> SessionTerminal {
    SessionTerminal::new(PanePlacement::Local, false, false, false)
}

struct Fixture {
    live: LiveSessions,
    session: Rc<SessionIdentity>,
    runtime: Rc<RefCell<Runtime>>,
    subject: SessionSubject,
    hooks: Authority,
    pane: SessionTerminal,
}

impl Fixture {
    fn new() -> Self {
        let mut live = LiveSessions::default();
        let session = test_session(vec![1]);
        live.register(Rc::clone(&session), false).unwrap();
        let runtime = Rc::new(RefCell::new(Runtime::new(vec![2], false, None)));
        let pane = terminal();
        let (subject, hooks) =
            SessionSubject::with_provider(Rc::clone(&session), Rc::clone(&runtime), &pane);
        Self {
            hooks,
            subject,
            live,
            session,
            runtime,
            pane,
        }
    }

    fn select(&self, intent: DeletionIntent) -> Option<SelectedDeletion> {
        self.live
            .select_deletion(&self.subject, &self.pane, intent, true)
    }
}

fn caller() -> SessionAccess {
    SessionAccess::for_user(true, false, vec![7])
}

#[test]
fn hidden_live_rows_never_fall_through_to_detached_retirement() {
    let mut f = Fixture::new();
    for owner in [None, Some(vec![]), Some(vec![8])] {
        f.session.set_owner(owner);
        let request = DeletionRequest::Delete(f.session.id().to_vec());
        assert!(matches!(
            f.live.review_deletion(caller(), request),
            Disposition::Absent(id) if id == f.session.id()
        ));
    }
    let retry = DeletionRequest::Detach(vec![2]);
    assert!(matches!(
        f.live.review_deletion(caller(), retry),
        Disposition::Absent(id) if id == [2]
    ));
    let request = DeletionRequest::Delete(vec![2]);
    let Disposition::Detached(access) = f.live.review_deletion(caller(), request) else {
        panic!("expected a detached lookup");
    };
    assert_eq!(access.id(), [2]);
    assert!(access.unheld(&f.live));
    assert!(!access.unheld(&LiveSessions::default()));
    let _vacancy = f.live.claim_vacancy(vec![2]).unwrap();
    assert!(!access.unheld(&f.live));
    assert!(access.allows(Some(&[7])));
    assert!(!access.allows(None));
    assert!(!access.allows(Some(&[8])));
}

#[test]
fn the_reviewed_detach_is_one_registration_and_cannot_be_upgraded_to_a_kill() {
    let mut f = Fixture::new();
    f.session.set_owner(Some(vec![7]));
    let review = |live: &LiveSessions| {
        let request = DeletionRequest::Detach(f.session.id().to_vec());
        let Disposition::Live(ticket) = live.review_deletion(caller(), request) else {
            panic!("expected the original session");
        };
        ticket
    };
    let ticket = review(&f.live);
    f.session.set_owner(Some(vec![8]));
    f.session.set_owner(Some(vec![7]));
    assert!(ticket.bind(&f.live, &f.subject, &f.pane, true).is_none());
    let ticket = review(&f.live);
    f.live.remove(f.session.id()).unwrap();
    f.live.register(Rc::clone(&f.session), false).unwrap();
    assert!(ticket.bind(&f.live, &f.subject, &f.pane, true).is_none());
    let selected = review(&f.live)
        .bind(&f.live, &f.subject, &f.pane, true)
        .unwrap();
    assert_eq!(selected.intent(), DeletionIntent::Detach);
    let (claim, _) = selected.claim(&mut f.live, &f.pane).unwrap();
    let request = DeletionRequest::Delete(f.session.id().to_vec());
    assert!(matches!(
        f.live.review_deletion(caller(), request),
        Disposition::Busy
    ));
    assert!(f.live.release_cleanup(&claim));
}

#[test]
fn bulk_review_fixes_order_and_scope_before_any_projection_can_change() {
    let mut f = Fixture::new();
    let first = test_session(vec![5]);
    first.set_owner(Some(vec![7]));
    f.live.register(first, false).unwrap();
    let second = test_session(vec![2]);
    second.set_owner(Some(vec![7]));
    f.live.register(Rc::clone(&second), false).unwrap();
    let Disposition::Bulk(mut reviewed) = f.live.review_deletion(caller(), DeletionRequest::Bulk)
    else {
        panic!("expected a sweep");
    };
    f.session.set_owner(Some(vec![7]));
    assert_eq!(reviewed.len(), 2);
    assert_eq!(reviewed[0].id(), [5]);
    assert_eq!(reviewed[1].id(), [2]);
    assert_eq!(reviewed[0].intent(), DeletionIntent::BulkDelete);
    assert!(
        reviewed
            .remove(0)
            .bind(&f.live, &f.subject, &f.pane, true)
            .is_none()
    );
    second.set_owner(None);
    for scope in [
        SessionAccess::for_user(true, true, vec![8]),
        SessionAccess::for_user(false, false, vec![]),
    ] {
        let Disposition::Bulk(all) = f.live.review_deletion(scope, DeletionRequest::Bulk) else {
            panic!("expected an unrestricted sweep");
        };
        assert_eq!(all.len(), 3);
    }
}

#[test]
fn rejects_stale_transports_before_revoking_any_restoration() {
    let mut f = Fixture::new();
    let restore = f.session.reserve_restore();
    let selected = f.select(DeletionIntent::BulkDelete).unwrap();
    let saved = f.runtime.borrow().snapshot();
    f.runtime.borrow_mut().select(vec![3], false);
    assert!(f.runtime.borrow_mut().restore(&saved));
    assert!(selected.claim(&mut f.live, &f.pane).is_none());
    let selected = f.select(DeletionIntent::BulkDelete).unwrap();
    f.pane.bind_client(TerminalClientKind::Shell);
    f.pane.clear_client();
    assert!(selected.claim(&mut f.live, &f.pane).is_none());
    let selected = f.select(DeletionIntent::Delete).unwrap();
    assert!(selected.claim(&mut f.live, &terminal()).is_none());
    assert!(restore.current());
    assert!(!f.live.cleanup_pending(f.session.id()));
    let selected = f.select(DeletionIntent::ReplaceEmployee).unwrap();
    f.hooks.fence();
    assert!(selected.claim(&mut f.live, &f.pane).is_none());
    assert!(restore.current());
    assert!(!f.live.cleanup_pending(f.session.id()));
    let fresh = f.select(DeletionIntent::Delete).unwrap();
    assert!(fresh.claim(&mut f.live, &f.pane).is_some());
    assert!(!restore.current());
}

#[test]
fn rejects_id_reuse_and_revoked_assignments_before_claiming_the_slot() {
    let mut f = Fixture::new();
    let selected = f.select(DeletionIntent::Delete).unwrap();
    f.session.set_owner(Some(vec![7]));
    f.session.set_owner(None);
    assert!(selected.claim(&mut f.live, &f.pane).is_none());
    let selected = f.select(DeletionIntent::BulkDelete).unwrap();
    f.live.remove(f.session.id()).unwrap();
    f.live.register(Rc::clone(&f.session), false).unwrap();
    assert!(selected.claim(&mut f.live, &f.pane).is_none());
    f.live.register(test_session(vec![1]), true).unwrap();
    assert!(f.select(DeletionIntent::ReplaceEmployee).is_none());
    assert!(!f.live.cleanup_pending(f.session.id()));
}

#[test]
fn active_and_finished_stops_cannot_become_a_deferred_deletion() {
    let mut f = Fixture::new();
    let selected = f.select(DeletionIntent::ReplaceEmployee).unwrap();
    let mut stop = SessionStop::capture(&f.subject, &f.pane, true, false);
    stop.begin(&mut f.pane, &mut f.hooks, StopClient::Absent)
        .unwrap();
    assert!(f.select(DeletionIntent::Delete).is_none());
    assert!(stop.finish(&mut f.pane));
    assert!(selected.claim(&mut f.live, &f.pane).is_none());
    assert!(f.select(DeletionIntent::ReplaceEmployee).is_some());
}

#[test]
fn the_original_intent_determines_both_transport_and_cleanup_effects() {
    use DeletionIntent::*;
    for intent in [Delete, Detach, BulkDelete, ReplaceEmployee] {
        let mut f = Fixture::new();
        let select = f.select(intent).unwrap();
        let competing = f.select(intent).unwrap();
        let (claim, mut stop) = select.claim(&mut f.live, &f.pane).unwrap();
        assert!(f.select(intent).is_none());
        assert_eq!(f.live.cleanup_killing(f.session.id()), intent != Detach);
        stop.begin(&mut f.pane, &mut f.hooks, StopClient::Console)
            .unwrap();
        let (client, mux) = if intent == Detach {
            (StopClientEffect::DetachConsole, StopMuxEffect::Detach)
        } else {
            (StopClientEffect::StopConsole, StopMuxEffect::End)
        };
        assert_eq!(stop.take_client(&mut f.pane), Ok(client));
        assert_eq!(stop.settle_client(&mut f.pane), Ok(mux));
        assert!(stop.finish(&mut f.pane));
        assert!(f.live.release_cleanup(&claim));
        assert!(competing.claim(&mut f.live, &f.pane).is_none());
    }
}
