use super::*;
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
        let (subject, hooks) =
            SessionSubject::with_provider(Rc::clone(&session), Rc::clone(&runtime));
        Self {
            hooks,
            subject,
            live,
            session,
            runtime,
            pane: terminal(),
        }
    }

    fn select(&self, intent: DeletionIntent) -> Option<SelectedDeletion> {
        self.live
            .select_deletion(&self.subject, &self.pane, intent, true)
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
