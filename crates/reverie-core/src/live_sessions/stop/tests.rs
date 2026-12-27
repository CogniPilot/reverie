use super::*;
use crate::session_terminal::runtime::Runtime;
use crate::{
    live_sessions::SessionOrigin,
    session_terminal::{PanePlacement, TerminalClientKind},
};
use std::cell::RefCell;

struct Fixture {
    session: Rc<SessionIdentity>,
    runtime: Rc<RefCell<Runtime>>,
    pane: SessionTerminal,
}

fn terminal() -> SessionTerminal {
    SessionTerminal::new(PanePlacement::Local, false, false, false)
}

impl Fixture {
    fn new() -> Self {
        let session = SessionIdentity::new(vec![1], SessionOrigin::default(), None, Rc::default());
        session.add_child(vec![4]);
        Self {
            session,
            runtime: Rc::new(RefCell::new(Runtime::new(vec![2], false, None))),
            pane: terminal(),
        }
    }

    fn capture(&self, target: StopTarget) -> SessionStop {
        SessionStop::capture(
            &SessionSubject::new(Rc::clone(&self.session), Rc::clone(&self.runtime)),
            &self.pane,
            target,
        )
    }

    fn active(&mut self, target: StopTarget) -> SessionStop {
        let mut stop = self.capture(target);
        stop.begin(&mut self.pane, StopClient::Console).unwrap();
        stop
    }
}

#[test]
fn restored_runtime_and_owner_names_do_not_revive_an_earlier_capture() {
    let mut f = Fixture::new();
    let mut stop = f.capture(StopTarget::Mux);
    f.session.set_owner(Some(vec![7]));
    f.session.set_owner(None);
    assert_eq!(
        stop.begin(&mut f.pane, StopClient::Console),
        Err(StopError::SessionChanged)
    );
    let mut stop = f.capture(StopTarget::Mux);
    let saved = f.runtime.borrow().snapshot();
    f.runtime.borrow_mut().select(vec![3], false);
    assert!(f.runtime.borrow_mut().restore(&saved));
    assert_eq!(
        stop.begin(&mut f.pane, StopClient::Console),
        Err(StopError::SessionChanged)
    );
    assert!(!f.pane.stopped());
}

#[test]
fn only_the_active_capture_can_drive_or_release_the_original_terminal() {
    let mut f = Fixture::new();
    let mut original = f.capture(StopTarget::Direct);
    let mut stop = f.active(StopTarget::Detach);
    let mut foreign = terminal();
    assert_eq!(
        stop.take_client(&mut foreign),
        Err(StopError::SessionChanged)
    );
    assert!(!stop.finish(&mut foreign));
    assert_eq!(
        original.begin(&mut f.pane, StopClient::Absent),
        Err(StopError::SessionChanged)
    );
    let mut concurrent = f.capture(StopTarget::Direct);
    assert_eq!(
        concurrent.begin(&mut f.pane, StopClient::Absent),
        Err(StopError::InProgress)
    );
    assert!(!concurrent.finish(&mut f.pane));
    assert_eq!(
        stop.take_client(&mut f.pane),
        Ok(StopClientEffect::DetachConsole)
    );
    assert_eq!(stop.settle_client(&mut f.pane), Ok(StopMuxEffect::Detach));
    assert_eq!(stop.settle_mux(&mut f.pane, false, true), Ok(()));
    assert!(stop.finish(&mut f.pane));
    assert!(!stop.current(&f.pane));
    assert!(!concurrent.current(&f.pane));
    assert_eq!(
        concurrent.begin(&mut f.pane, StopClient::Absent),
        Err(StopError::SessionChanged)
    );
    assert_eq!(
        stop.begin(&mut f.pane, StopClient::Console),
        Err(StopError::SessionChanged)
    );
}

#[test]
fn a_replacement_that_has_already_exited_revokes_both_pending_and_active_stops() {
    let mut f = Fixture::new();
    let mut pending = f.capture(StopTarget::Direct);
    f.pane.bind_client(TerminalClientKind::Shell);
    f.pane.clear_client();
    assert_eq!(
        pending.begin(&mut f.pane, StopClient::Absent),
        Err(StopError::SessionChanged)
    );
    let mut stop = f.active(StopTarget::Mux);
    f.pane.bind_client(TerminalClientKind::Shell);
    f.pane.clear_client();
    assert_eq!(
        stop.take_client(&mut f.pane),
        Err(StopError::SessionChanged)
    );
    assert!(stop.finish(&mut f.pane));
    assert!(f.active(StopTarget::Mux).finish(&mut f.pane));
}

#[test]
fn original_exit_can_settle_but_an_unconfirmed_stop_keeps_the_child_links() {
    let mut f = Fixture::new();
    let client = f.pane.bind_client(TerminalClientKind::Shell);
    let mut stop = f.active(StopTarget::CandidatePane);
    assert_eq!(
        stop.take_client(&mut f.pane),
        Ok(StopClientEffect::RequireConsoleExit)
    );
    assert!(f.pane.begin_client_exit(&client));
    assert!(
        f.pane
            .finish_client_exit(&client, false, true, 0, 0.0)
            .is_some()
    );
    assert_eq!(
        stop.settle_client(&mut f.pane),
        Ok(StopMuxEffect::EndCandidate)
    );
    assert_eq!(
        stop.settle_mux(&mut f.pane, false, false),
        Err(StopError::Unconfirmed)
    );
    assert_eq!(
        stop.settle_mux(&mut f.pane, true, false),
        Err(StopError::OutOfOrder)
    );
    assert_eq!(f.session.child_agents(), vec![vec![4]]);
    assert!(stop.finish(&mut f.pane));
    let mut retry = f.active(StopTarget::CandidateEmpty);
    retry.take_client(&mut f.pane).unwrap();
    assert_eq!(
        retry.settle_client(&mut f.pane),
        Ok(StopMuxEffect::VerifyEmpty)
    );
    assert_eq!(retry.settle_mux(&mut f.pane, false, false), Ok(()));
    assert!(f.session.child_agents().is_empty());
    assert!(retry.finish(&mut f.pane));
}

#[test]
fn revocation_before_settlement_does_not_publish_an_obsolete_result() {
    let mut f = Fixture::new();
    let mut stop = f.active(StopTarget::Mux);
    stop.take_client(&mut f.pane).unwrap();
    stop.settle_client(&mut f.pane).unwrap();
    f.session.set_owner(Some(vec![9]));
    assert_eq!(
        stop.settle_mux(&mut f.pane, true, false),
        Err(StopError::SessionChanged)
    );
    assert_eq!(f.session.child_agents(), vec![vec![4]]);
    assert!(stop.finish(&mut f.pane));
}
