use super::*;
use reverie_contracts::js_json::{Value, parse};
use reverie_core::{
    live_sessions::{LiveSessions, RegisteredUsage, SessionIdentity, SessionOrigin},
    session_terminal::{PanePlacement, TerminalClientKind},
};

struct Fixture {
    session: Rc<SessionIdentity>,
    usage: RegisteredUsage,
    tab: Rc<RefCell<SessionTab>>,
    runtime: Rc<RefCell<Runtime>>,
    terminal: SessionTerminal,
    environment: SessionEnvironment,
}

fn terminal() -> SessionTerminal {
    SessionTerminal::new(PanePlacement::Local, false, false, false)
}

impl Fixture {
    fn new() -> Self {
        let usage = RegisteredUsage::default();
        let session = SessionIdentity::new(
            vec![1],
            SessionOrigin::default(),
            Some(vec![7]),
            Rc::clone(&usage),
        );
        Self {
            session,
            usage,
            tab: Rc::new(RefCell::new(SessionTab::new(Vec::new(), None))),
            runtime: Rc::new(RefCell::new(Runtime::new(vec![8], false, None))),
            terminal: terminal(),
            environment: SessionEnvironment::default(),
        }
    }

    fn plan(&self, wire: &str) -> Result<SettingsRestore, &'static str> {
        self.plan_for(wire, RestoreTarget::SurvivingPane)
    }

    fn plan_for(&self, wire: &str, target: RestoreTarget) -> Result<SettingsRestore, &'static str> {
        let Value::Object(saved) = parse(wire, 8).unwrap() else {
            panic!("expected saved object");
        };
        SettingsRestore::new(
            &saved,
            target,
            &SessionSubject::new(Rc::clone(&self.session), Rc::clone(&self.runtime)),
            Rc::clone(&self.tab),
            &self.terminal,
            &self.environment,
        )
    }
}

const HISTORY: &str =
    r#"{"owner":"\u0007","color":"red","inputTokens":41,"outputTokens":3,"pinned":true}"#;
const MODEL: &str = r#"{"owner":"\u0007","imageWatcherEnabled":true,"__customModel":{"endpointId":"fixture","envKeys":["MODEL"]}}"#;

#[test]
fn a_foreign_record_cannot_supersede_an_admitted_restore() {
    for target in [RestoreTarget::Launch, RestoreTarget::SurvivingPane] {
        let mut f = Fixture::new();
        let mut original = f.plan_for(HISTORY, target).unwrap();
        original.prepare(&f.terminal, &f.environment).unwrap();
        for wire in [
            r#"{"owner":"different"}"#,
            r#"{"id":"different","owner":"\u0007"}"#,
            r#"{"owner":null}"#,
            r#"{"owner":42}"#,
            r#"{"color":"red"}"#,
        ] {
            assert!(f.plan_for(wire, target).is_err());
        }
        assert!(original.current(&f.terminal, &f.environment));
        if matches!(target, RestoreTarget::Launch) {
            assert!(original.complete(&f.terminal, 20.0).is_none());
            f.terminal.bind_client(TerminalClientKind::Shell);
        }
        assert!(original.complete(&f.terminal, 20.0).is_some());
        assert_eq!(f.usage.borrow().totals().input_tokens, 41.0);
    }
}

#[test]
fn prepared_history_requires_the_original_assignment_even_after_an_owner_round_trip() {
    let f = Fixture::new();
    let mut old = f.plan(HISTORY).unwrap();
    assert!(old.complete(&f.terminal, 10.0).is_none());
    assert!(matches!(
        old.prepare(&f.terminal, &f.environment),
        Some(RestorePreparation::Ready)
    ));
    f.session.set_owner(None);
    f.session.set_owner(Some(vec![7]));
    assert!(!old.current(&f.terminal, &f.environment));
    assert!(old.complete(&f.terminal, 20.0).is_none());
    assert_eq!(f.tab.borrow().pinned_at(), None);
    assert_eq!(f.usage.borrow().totals().input_tokens, 0.0);

    let mut fresh = f.plan(HISTORY).unwrap();
    f.session.set_owner(Some(vec![7]));
    fresh.prepare(&f.terminal, &f.environment).unwrap();
    assert!(fresh.complete(&terminal(), 30.0).is_none());
    assert!(fresh.complete(&f.terminal, 40.0).is_some());
    assert_eq!(f.tab.borrow().pinned_at(), Some(40.0));
    assert_eq!(f.usage.borrow().totals().input_tokens, 41.0);
    assert!(fresh.complete(&f.terminal, 50.0).is_none());
}

#[test]
fn a_superseded_model_read_cannot_apply_settings_or_disable_the_current_restore() {
    let mut f = Fixture::new();
    let mut pending = f.plan(MODEL).unwrap();
    assert!(matches!(
        pending.prepare(&f.terminal, &f.environment),
        Some(RestorePreparation::RebuildModel(_))
    ));
    assert!(
        f.plan(r#"{"owner":"\u0007","__customModel":{"envKeys":[false]}}"#)
            .is_err()
    );
    assert!(pending.current(&f.terminal, &f.environment));
    let mut accepted = f.plan(HISTORY).unwrap();
    assert!(!pending.confirm_model(&f.terminal, &mut f.environment, vec![(vec![8], vec![9])]));
    assert!(!f.tab.borrow().image_watcher());
    assert!(f.runtime.borrow().launch().custom_model().is_none());
    assert!(f.environment.get(&[8]).is_none());
    accepted.prepare(&f.terminal, &f.environment).unwrap();
    assert!(accepted.complete(&f.terminal, 1.0).is_some());
    assert!(pending.complete(&f.terminal, 2.0).is_none());
    assert_eq!(f.tab.borrow().color(), "red");
}

#[test]
fn model_environment_changes_refuse_both_before_endpoint_work_and_after_it() {
    let mut f = Fixture::new();
    let mut first = f.plan(MODEL).unwrap();
    f.environment.update(Vec::new(), vec![(vec![2], vec![3])]);
    assert!(first.prepare(&f.terminal, &f.environment).is_none());
    let mut next = f.plan(MODEL).unwrap();
    next.prepare(&f.terminal, &f.environment).unwrap();
    f.environment.update(Vec::new(), vec![(vec![2], vec![4])]);
    f.environment.update(Vec::new(), vec![(vec![2], vec![3])]);
    assert!(!next.confirm_model(&f.terminal, &mut f.environment, Vec::new()));
    assert!(next.complete(&f.terminal, 1.0).is_none());
    assert!(!f.tab.borrow().image_watcher());
}

#[test]
fn model_confirmation_advances_the_binding_and_history_is_published_once() {
    let mut f = Fixture::new();
    let mut plan = f.plan(MODEL).unwrap();
    plan.prepare(&f.terminal, &f.environment).unwrap();
    assert!(plan.complete(&f.terminal, 0.0).is_none());
    assert!(plan.confirm_model(&f.terminal, &mut f.environment, vec![(vec![3], vec![4])]));
    assert!(plan.current(&f.terminal, &f.environment));
    assert!(f.tab.borrow().image_watcher());
    assert_eq!(f.environment.get(&[3]), Some(&[4][..]));
    assert!(!plan.confirm_model(&f.terminal, &mut f.environment, Vec::new()));
    assert!(plan.complete(&f.terminal, 1.0).is_some());
    assert!(plan.complete(&f.terminal, 2.0).is_none());
}

#[test]
fn removal_and_cancelled_cleanup_each_revoke_the_original_restore() {
    let f = Fixture::new();
    let mut live = LiveSessions::default();
    live.register(Rc::clone(&f.session), false).unwrap();
    let mut old = f.plan(HISTORY).unwrap();
    old.prepare(&f.terminal, &f.environment).unwrap();
    let cleanup = live.claim_cleanup(vec![1], true).unwrap();
    assert!(live.release_cleanup(&cleanup));
    assert!(old.complete(&f.terminal, 1.0).is_none());
    let mut next = f.plan(HISTORY).unwrap();
    next.prepare(&f.terminal, &f.environment).unwrap();
    live.remove(&[1]).unwrap();
    live.register(Rc::clone(&f.session), false).unwrap();
    assert!(next.complete(&f.terminal, 2.0).is_none());
    assert_eq!(f.usage.borrow().totals().input_tokens, 0.0);
}

#[test]
fn launch_cannot_install_model_settings_after_an_early_client_appears() {
    let mut f = Fixture::new();
    let mut plan = f.plan_for(MODEL, RestoreTarget::Launch).unwrap();
    plan.prepare(&f.terminal, &f.environment).unwrap();
    f.terminal.bind_client(TerminalClientKind::Shell);
    assert!(!plan.current(&f.terminal, &f.environment));
    assert!(!plan.confirm_model(&f.terminal, &mut f.environment, vec![(vec![8], vec![9])]));
    assert!(!f.tab.borrow().image_watcher());
    assert!(f.runtime.borrow().launch().custom_model().is_none());
    assert!(f.environment.get(&[8]).is_none());
}

#[test]
fn only_the_first_launch_client_can_receive_prepared_history() {
    let mut f = Fixture::new();
    let mut old = f.plan_for(HISTORY, RestoreTarget::Launch).unwrap();
    f.terminal.bind_client(TerminalClientKind::Shell);
    assert!(old.prepare(&f.terminal, &f.environment).is_none());
    f.terminal.clear_client();
    let mut plan = f.plan_for(HISTORY, RestoreTarget::Launch).unwrap();
    plan.prepare(&f.terminal, &f.environment).unwrap();
    f.terminal.bind_client(TerminalClientKind::Shell);
    assert!(plan.current(&f.terminal, &f.environment));
    f.terminal.bind_client(TerminalClientKind::Shell);
    assert!(plan.complete(&f.terminal, 1.0).is_none());
    assert_eq!(f.usage.borrow().totals().input_tokens, 0.0);
    f.terminal.clear_client();
    let mut fresh = f.plan_for(HISTORY, RestoreTarget::Launch).unwrap();
    fresh.prepare(&f.terminal, &f.environment).unwrap();
    f.terminal.bind_client(TerminalClientKind::Shell);
    assert!(fresh.complete(&f.terminal, 2.0).is_some());
    assert!(fresh.current(&f.terminal, &f.environment));
    assert!(fresh.complete(&f.terminal, 3.0).is_none());
    assert_eq!(f.usage.borrow().totals().input_tokens, 41.0);
    f.terminal.bind_client(TerminalClientKind::Shell);
    assert!(!fresh.current(&f.terminal, &f.environment));
}
