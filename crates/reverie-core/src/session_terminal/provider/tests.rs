use super::*;
use crate::{
    session_terminal::{
        PanePlacement,
        input::{InputObject, InputPane, InputProtocol},
    },
    terminal_registry::{MuxPaneObservation, MuxRegistry},
};

fn reading(before: Liveness, after: Liveness, screen: ScreenEvidence) -> Reading {
    Reading {
        before,
        after,
        screen,
    }
}

fn live() -> Reading {
    reading(
        Liveness::Live(41),
        Liveness::Live(41),
        ScreenEvidence::Composer,
    )
}

#[test]
fn a_stopped_capture_cannot_follow_a_replaced_provider_hold() {
    use crate::employee_recovery::DispatchGate;
    for fenced in [false, true] {
        let mut terminal = terminal();
        let mut gate = DispatchGate::default();
        assert!(terminal.retain_employee_recovery(&mut gate));
        assert!(terminal.employee_recovery().capture_stopped(&mut gate));
        if fenced {
            assert!(terminal.employee_recovery().fence_stopped(&mut gate));
        }
        terminal.replace_provider_hold(Some(ProviderHoldKind::Intrinsic));
        assert!(!terminal.employee_recovery().stopped_current(&gate));
        assert!(!terminal.employee_recovery().capture_stopped(&mut gate));
        assert!(!terminal.employee_recovery().fence_stopped(&mut gate));
        assert!(!terminal.release_stopped_employee_recovery(&mut gate));
        assert!(terminal.employee_recovery().held());
        assert_eq!(
            terminal.provider_hold_kind(),
            Some(ProviderHoldKind::Intrinsic)
        );
    }
}

#[test]
fn stopped_release_retires_its_provider_check_and_cannot_repeat() {
    use crate::employee_recovery::DispatchGate;
    let mut terminal = terminal();
    let mut gate = DispatchGate::default();
    assert!(terminal.retain_employee_recovery(&mut gate));
    assert!(terminal.employee_recovery().capture_stopped(&mut gate));
    terminal.invalidate_observations();
    let pane = Pane::new();
    let check = start(&mut terminal, &pane);
    assert!(terminal.employee_recovery().fence_stopped(&mut gate));
    assert!(terminal.release_stopped_employee_recovery(&mut gate));
    assert_eq!(terminal.provider_hold_kind(), None);
    assert!(!terminal.employee_recovery().held());
    assert_eq!(
        terminal.finish_provider_check(&check, pane.identity(), Some(live())),
        Decision::Held(HeldReason::PaneChanged)
    );
    terminal.replace_provider_hold(Some(ProviderHoldKind::LoadedIntent));
    assert!(!terminal.release_stopped_employee_recovery(&mut gate));
    assert_eq!(
        terminal.provider_hold_kind(),
        Some(ProviderHoldKind::LoadedIntent)
    );
}

#[test]
fn recheck_cadence_starts_fresh_when_the_hold_or_terminal_changes() {
    let mut terminal = terminal();
    assert_eq!(terminal.take_provider_recheck(1_000, true), Some(true));
    assert_eq!(terminal.take_provider_recheck(999, true), None);
    assert_eq!(terminal.take_provider_recheck(15_999, true), None);
    assert_eq!(terminal.take_provider_recheck(16_000, true), Some(false));
    terminal.invalidate_observations();
    assert_eq!(terminal.take_provider_recheck(16_001, true), Some(true));
    terminal.replace_provider_hold(Some(ProviderHoldKind::Intrinsic));
    assert_eq!(terminal.take_provider_recheck(16_002, true), Some(true));
    assert_eq!(terminal.take_provider_recheck(16_003, false), None);
    assert_eq!(terminal.take_provider_recheck(16_004, true), Some(true));
    terminal.replace_provider_hold(None);
    assert_eq!(terminal.take_provider_recheck(16_005, true), None);
}

#[test]
fn exact_pane_can_confirm_composer_working_line_or_owner_attestation() {
    use Liveness::Live;
    for (claim, screen, expected) in [
        (Claim::Auto, ScreenEvidence::Composer, Presence::Composer),
        (
            Claim::Auto,
            ScreenEvidence::WorkingLine,
            Presence::WorkingLine,
        ),
        (
            Claim::Running,
            ScreenEvidence::None,
            Presence::OwnerAttested,
        ),
    ] {
        assert_eq!(
            decide(claim, Some(41.0), true, reading(Live(41), Live(41), screen)),
            Decision::Confirmed(expected)
        );
    }
}

#[test]
fn unreadable_replaced_or_unrecognized_pane_cannot_release_input() {
    use HeldReason::*;
    use Liveness::{Ambiguous, Live, Missing, Unreadable};
    use ScreenEvidence::{Composer, None as NoEvidence};
    for (claim, pid, captured, reason) in [
        (
            Claim::Auto,
            Some(41.0),
            reading(Unreadable, Live(41), Composer),
            PaneUnreadable,
        ),
        (
            Claim::Auto,
            Some(41.0),
            reading(Live(41), Missing, Composer),
            PaneUnreadable,
        ),
        (
            Claim::Auto,
            Some(41.0),
            reading(Ambiguous, Live(41), Composer),
            PaneUnreadable,
        ),
        (Claim::Auto, Some(7.0), live(), PaneChanged),
        (
            Claim::Auto,
            Some(41.0),
            reading(Live(41), Live(42), Composer),
            PaneChanged,
        ),
        (Claim::Auto, None, live(), PaneChanged),
        (
            Claim::Auto,
            Some(41.0),
            reading(Live(41), Live(41), NoEvidence),
            ProviderNotVisible,
        ),
        (
            Claim::Running,
            Some(41.0),
            reading(Unreadable, Live(41), Composer),
            PaneUnreadable,
        ),
        (
            Claim::Running,
            Some(41.0),
            reading(Live(41), Live(42), Composer),
            PaneChanged,
        ),
    ] {
        assert_eq!(decide(claim, pid, true, captured), Decision::Held(reason));
    }
}

#[test]
fn only_exit_of_a_provider_pane_is_evidence_the_provider_stopped() {
    use Liveness::{Dead, Live};
    for (claim, before) in [
        (Claim::Auto, Live(41)),
        (Claim::Auto, Dead),
        (Claim::Running, Dead),
    ] {
        let capture = || reading(before, Dead, ScreenEvidence::WorkingLine);
        assert_eq!(
            decide(claim, Some(41.0), true, capture()),
            Decision::NotRunning(NotRunning::PaneExited)
        );
        assert_eq!(
            decide(claim, Some(41.0), false, capture()),
            Decision::Held(HeldReason::ViewerPaneExited)
        );
    }
    assert_eq!(
        decide(Claim::Withdraw, None, false, live()),
        Decision::NotRunning(NotRunning::OwnerAttested)
    );
}

struct Pane {
    mux: InputObject,
    row: InputObject,
    registry: MuxRegistry<()>,
}

impl Pane {
    fn new() -> Self {
        let mut registry = MuxRegistry::default();
        registry.insert(vec![1], ());
        Self {
            mux: InputObject::default(),
            row: InputObject::default(),
            registry,
        }
    }

    fn identity(&self) -> Option<InputIdentity> {
        let saved = MuxPaneObservation {
            name: Some(vec![2]),
            pid: Some(41.0),
        };
        Some(InputIdentity {
            workspace_epoch: 1,
            mode: vec![3],
            owner: None,
            protocol: InputProtocol::default(),
            mux: Some(self.mux.clone()),
            pane: Some(InputPane {
                row: self.row.clone(),
                registration: self.registry.observe(&[1], saved),
                session_id: Some(vec![1]),
                mux_name: Some(vec![2]),
                pid: Some(41.0),
                owner: None,
            }),
            pty: None,
            registered: true,
        })
    }
}

fn terminal() -> SessionTerminal {
    let mut terminal = SessionTerminal::new(PanePlacement::Local, false, false, false);
    terminal.replace_provider_hold(Some(ProviderHoldKind::Intrinsic));
    terminal
}

fn start(terminal: &mut SessionTerminal, pane: &Pane) -> Check {
    let Step::Read(check) = terminal.begin_provider_check(Claim::Auto, false, pane.identity())
    else {
        panic!("expected a fresh pane read");
    };
    check
}

#[test]
fn an_owner_withdrawal_fences_an_earlier_successful_read() {
    let mut terminal = terminal();
    let pane = Pane::new();
    let check = start(&mut terminal, &pane);
    let Step::Done(withdrawal) = terminal.begin_provider_check(Claim::Withdraw, false, None) else {
        panic!("withdrawal should be immediate");
    };
    assert_eq!(withdrawal, Decision::NotRunning(NotRunning::OwnerAttested));
    assert_eq!(
        terminal.finish_provider_check(&check, pane.identity(), Some(live())),
        Decision::Held(HeldReason::PaneChanged)
    );
    assert_eq!(terminal.last_provider_check(), Some(withdrawal));
    assert!(!terminal.admits_provider_input(false, pane.identity()));
    assert_eq!(
        terminal.provider_hold_kind(),
        Some(ProviderHoldKind::Intrinsic)
    );
}

#[test]
fn a_fresh_confirmation_does_not_revive_input_queued_before_withdrawal() {
    let mut terminal = terminal();
    let pane = Pane::new();
    let check = start(&mut terminal, &pane);
    terminal.finish_provider_check(&check, pane.identity(), Some(live()));
    let queued = terminal.capture_input(pane.identity());
    assert!(terminal.admits_input(&queued, pane.identity()));
    terminal.begin_provider_check(Claim::Withdraw, false, None);
    let fresh = start(&mut terminal, &pane);
    terminal.finish_provider_check(&fresh, pane.identity(), Some(live()));
    assert!(terminal.admits_provider_input(false, pane.identity()));
    assert!(!terminal.admits_input(&queued, pane.identity()));
}

#[test]
fn an_employee_recovery_blocks_native_delivery_until_the_original_refusal() {
    use crate::employee_recovery::DispatchGate;
    let mut terminal = SessionTerminal::new(PanePlacement::Local, false, false, false);
    let pane = Pane::new();
    let original = terminal.capture_input(pane.identity());
    assert!(terminal.admits_input(&original, pane.identity()));

    let mut gate = DispatchGate::default();
    assert!(terminal.retain_employee_recovery(&mut gate));
    assert!(terminal.input_recovery_held());
    assert!(!terminal.admits_input(&original, pane.identity()));
    assert!(terminal.reserve_submit_verification().is_none());
    assert!(terminal.composer_wake_blocked(None, None, false, false));
    assert!(!terminal.release_refused_employee_recovery(&gate));

    let mut foreign = DispatchGate::default();
    assert!(foreign.refuse_unissued());
    assert!(!terminal.release_refused_employee_recovery(&foreign));
    assert!(!terminal.admits_input(&original, pane.identity()));

    assert!(gate.refuse_unissued());
    assert!(terminal.release_refused_employee_recovery(&gate));
    assert!(!terminal.input_recovery_held());
    assert!(terminal.admits_input(&original, pane.identity()));
}

#[test]
fn an_owner_recovery_holds_input_to_the_original_pane_until_its_own_release() {
    let mut terminal = terminal();
    let pane = Pane::new();
    let original = terminal.capture_input(pane.identity());
    assert!(terminal.admits_input(&original, pane.identity()));
    let first = terminal.hold_composer_for_recovery().unwrap();
    assert!(!terminal.admits_input(&original, pane.identity()));
    assert!(terminal.release_composer_hold(&first));
    let second = terminal.hold_composer_for_recovery().unwrap();
    assert!(!terminal.release_composer_hold(&first));
    assert!(!terminal.admits_input(&original, pane.identity()));
    assert!(terminal.release_composer_hold(&second));
    assert!(terminal.admits_input(&original, pane.identity()));
}

#[test]
fn republishing_the_same_pane_and_pid_discards_confirmed_presence() {
    let mut terminal = terminal();
    let mut pane = Pane::new();
    let check = start(&mut terminal, &pane);
    assert_eq!(
        terminal.finish_provider_check(&check, pane.identity(), Some(live())),
        Decision::Confirmed(Presence::Composer)
    );
    assert!(terminal.admits_provider_input(false, pane.identity()));
    pane.registry.insert(vec![1], ());
    assert!(!terminal.admits_provider_input(false, pane.identity()));
    assert!(!terminal.has_provider_presence());
    assert_eq!(
        terminal.provider_hold_kind(),
        Some(ProviderHoldKind::Intrinsic)
    );
}

#[test]
fn same_kind_replacement_and_lifecycle_work_revoke_old_read_tickets() {
    let mut terminal = terminal();
    let pane = Pane::new();
    let old = start(&mut terminal, &pane);
    terminal.replace_provider_hold(Some(ProviderHoldKind::Intrinsic));
    let current = start(&mut terminal, &pane);
    assert_eq!(
        terminal.finish_provider_check(&old, pane.identity(), Some(live())),
        Decision::Held(HeldReason::PaneChanged)
    );
    let operation = terminal.begin_lifecycle().unwrap();
    assert!(terminal.finish_lifecycle(&operation, 12.0));
    assert_eq!(
        terminal.finish_provider_check(&current, pane.identity(), Some(live())),
        Decision::Held(HeldReason::PaneChanged)
    );
    assert!(!terminal.admits_provider_input(false, pane.identity()));
}

#[test]
fn boxed_engine_view_only_releases_input_for_a_loaded_intent() {
    let mut terminal = terminal();
    assert!(!terminal.admits_provider_input(true, None));
    terminal.replace_provider_hold(Some(ProviderHoldKind::LoadedIntent));
    assert!(terminal.admits_provider_input(true, None));
    assert!(!terminal.admits_provider_input(false, None));
    assert_eq!(
        terminal.provider_hold_kind(),
        Some(ProviderHoldKind::LoadedIntent)
    );
}
