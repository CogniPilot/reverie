//! One restart of the pane selected by a live session lifecycle.

use super::{
    PaneOperation, SessionTerminal,
    mux_startup::{MuxRespawnResult, MuxStartupPane},
};
use crate::{
    live_sessions::effects::{Driver, Sequence, Turn},
    provider_launch::preparation::{PreparationEffect, ProviderPreparation},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MuxRestartKind {
    Force,
    AutomaticDead,
    OwnerDead,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MuxRestartAction {
    Force,
    DeadOnly,
    Live,
    Refused,
}

pub struct MuxRestart {
    permit: PaneOperation,
    kind: MuxRestartKind,
    action: MuxRestartAction,
    phase: RestartPhase,
    preparation: ProviderPreparation,
    execution: Sequence<RestartEffect>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RestartPhase {
    Planned,
    Dispatched,
    CheckingPane,
    Publishing,
    Settled(MuxRespawnResult),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RestartEffect {
    Respawn,
    ConfirmPane,
    SettleHooks,
    Complete,
}

const RESTART_EFFECTS: &[RestartEffect] = &[
    RestartEffect::Respawn,
    RestartEffect::ConfirmPane,
    RestartEffect::SettleHooks,
    RestartEffect::Complete,
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RestartCommand {
    Force,
    DeadOnly,
    ConfirmPane,
    PublishHooks,
    RefuseHooks,
    Continue,
}

pub struct RestartObservation {
    pub current: bool,
    pub may_dispatch: bool,
    pub owner_stop: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MuxRestartStep {
    ConfirmPane,
    Publish,
    Refused,
    Unconfirmed,
}

impl MuxRestart {
    pub fn action(&self) -> MuxRestartAction {
        self.action
    }

    pub fn outcome(&self) -> Option<MuxRespawnResult> {
        match self.phase {
            RestartPhase::Settled(result) => Some(result),
            _ => None,
        }
    }

    fn hold_unsettled_outcome(&mut self) {
        if self.outcome().is_none() {
            self.phase = RestartPhase::Settled(MuxRespawnResult::Unconfirmed);
        }
    }
}

impl SessionTerminal {
    pub fn plan_mux_restart(
        &self,
        permit: &PaneOperation,
        kind: MuxRestartKind,
        pane: MuxStartupPane,
        owner_stop: bool,
    ) -> MuxRestart {
        let action = if !self.lifecycle_current(permit) || owner_stop {
            MuxRestartAction::Refused
        } else {
            self.select_mux_restart(kind, pane)
        };
        MuxRestart {
            permit: permit.clone(),
            kind,
            action,
            phase: RestartPhase::Planned,
            preparation: ProviderPreparation::default(),
            execution: Sequence::new(RESTART_EFFECTS.into()),
        }
    }

    fn select_mux_restart(&self, kind: MuxRestartKind, pane: MuxStartupPane) -> MuxRestartAction {
        match (kind, pane) {
            (_, MuxStartupPane::Missing | MuxStartupPane::Unknown) => MuxRestartAction::Refused,
            (MuxRestartKind::Force, _) => MuxRestartAction::Force,
            (_, _) if !self.can_observe_exit(true) => MuxRestartAction::Refused,
            (_, MuxStartupPane::Live) => MuxRestartAction::Live,
            (MuxRestartKind::AutomaticDead, _) if self.respawn_blocked() => {
                MuxRestartAction::Refused
            }
            (_, MuxStartupPane::Dead) => MuxRestartAction::DeadOnly,
        }
    }

    pub fn can_dispatch_mux_restart(&self, plan: &MuxRestart, owner_stop: bool) -> bool {
        self.lifecycle_current(&plan.permit)
            && matches!(
                plan.action,
                MuxRestartAction::Force | MuxRestartAction::DeadOnly
            )
            && !matches!(plan.phase, RestartPhase::Settled(_))
            && !owner_stop
            && (plan.kind != MuxRestartKind::AutomaticDead || !self.respawn_blocked())
    }

    pub fn reserve_mux_restart_preparation(
        &self,
        plan: &mut MuxRestart,
        owner_stop: bool,
    ) -> Option<Driver<PreparationEffect>> {
        if plan.phase != RestartPhase::Planned || !self.can_dispatch_mux_restart(plan, owner_stop) {
            return None;
        }
        plan.preparation.reserve()
    }

    pub fn authorize_mux_restart_preparation(
        &self,
        plan: &mut MuxRestart,
        turn: &Turn<PreparationEffect>,
        owner_stop: bool,
        admitted: bool,
    ) -> bool {
        let current = admitted
            && plan.phase == RestartPhase::Planned
            && self.can_dispatch_mux_restart(plan, owner_stop);
        plan.preparation.authorize(turn, current)
    }

    pub fn reserve_mux_restart_execution(
        &self,
        plan: &mut MuxRestart,
        owner_stop: bool,
    ) -> Option<Driver<RestartEffect>> {
        if plan.phase != RestartPhase::Planned
            || !plan.preparation.completed()
            || !self.can_dispatch_mux_restart(plan, owner_stop)
        {
            return None;
        }
        plan.execution.reserve_driver()
    }

    pub fn authorize_mux_restart_turn(
        &mut self,
        plan: &mut MuxRestart,
        turn: &Turn<RestartEffect>,
        observation: RestartObservation,
    ) -> Option<RestartCommand> {
        if !plan.execution.authorize(turn, true) {
            return None;
        }
        let current = observation.current && !observation.owner_stop;
        Some(match turn.effect() {
            RestartEffect::Respawn => self.authorize_restart_respawn(plan, observation),
            RestartEffect::ConfirmPane
                if plan.phase == RestartPhase::CheckingPane
                    && self.restart_current(plan, current) =>
            {
                RestartCommand::ConfirmPane
            }
            RestartEffect::ConfirmPane if plan.phase == RestartPhase::CheckingPane => {
                plan.hold_unsettled_outcome();
                RestartCommand::Continue
            }
            RestartEffect::SettleHooks
                if plan.phase == RestartPhase::Publishing
                    && self.restart_current(plan, current) =>
            {
                RestartCommand::PublishHooks
            }
            RestartEffect::SettleHooks => {
                plan.hold_unsettled_outcome();
                RestartCommand::RefuseHooks
            }
            RestartEffect::Complete => {
                plan.hold_unsettled_outcome();
                RestartCommand::Continue
            }
            RestartEffect::ConfirmPane => RestartCommand::Continue,
        })
    }

    fn authorize_restart_respawn(
        &mut self,
        plan: &mut MuxRestart,
        observation: RestartObservation,
    ) -> RestartCommand {
        let action = (observation.current && observation.may_dispatch)
            .then(|| self.take_mux_restart(plan, observation.owner_stop))
            .flatten();
        match action {
            Some(MuxRestartAction::Force) => RestartCommand::Force,
            Some(MuxRestartAction::DeadOnly) => RestartCommand::DeadOnly,
            _ => {
                plan.phase = RestartPhase::Settled(MuxRespawnResult::Refused);
                RestartCommand::Continue
            }
        }
    }

    /// Cross the dispatch boundary once for this lifecycle, even if two plans
    /// were made from the same observation.
    pub(super) fn take_mux_restart(
        &mut self,
        plan: &mut MuxRestart,
        owner_stop: bool,
    ) -> Option<MuxRestartAction> {
        if plan.phase != RestartPhase::Planned
            || !plan.preparation.completed()
            || !self.can_dispatch_mux_restart(plan, owner_stop)
            || !self.lifecycle.claim_mux_activation(&plan.permit)
        {
            return None;
        }
        plan.phase = RestartPhase::Dispatched;
        Some(plan.action)
    }

    /// Decide which proof the replacement PID needs before publication.
    pub fn observe_mux_restart(
        &self,
        plan: &mut MuxRestart,
        result: MuxRespawnResult,
        confirm_pane: bool,
        original_current: bool,
    ) -> MuxRestartStep {
        if plan.phase != RestartPhase::Dispatched {
            return MuxRestartStep::Unconfirmed;
        }
        match result {
            MuxRespawnResult::Confirmed if self.restart_current(plan, original_current) => {
                if confirm_pane {
                    plan.phase = RestartPhase::CheckingPane;
                    MuxRestartStep::ConfirmPane
                } else {
                    plan.phase = RestartPhase::Publishing;
                    MuxRestartStep::Publish
                }
            }
            MuxRespawnResult::Refused => {
                plan.phase = RestartPhase::Settled(MuxRespawnResult::Refused);
                MuxRestartStep::Refused
            }
            _ => {
                plan.phase = RestartPhase::Settled(MuxRespawnResult::Unconfirmed);
                MuxRestartStep::Unconfirmed
            }
        }
    }

    pub fn confirm_mux_restart_pane(
        &self,
        plan: &mut MuxRestart,
        original_current: bool,
    ) -> MuxRestartStep {
        if plan.phase != RestartPhase::CheckingPane {
            return MuxRestartStep::Unconfirmed;
        }
        if !self.restart_current(plan, original_current) {
            plan.phase = RestartPhase::Settled(MuxRespawnResult::Unconfirmed);
            return MuxRestartStep::Unconfirmed;
        }
        plan.phase = RestartPhase::Publishing;
        MuxRestartStep::Publish
    }

    pub fn settle_mux_restart_publication(
        &mut self,
        plan: &mut MuxRestart,
        published: bool,
        original_current: bool,
    ) -> MuxRespawnResult {
        if plan.outcome().is_some() {
            return MuxRespawnResult::Unconfirmed;
        }
        let phase = std::mem::replace(
            &mut plan.phase,
            RestartPhase::Settled(MuxRespawnResult::Unconfirmed),
        );
        if phase != RestartPhase::Publishing
            || !published
            || !self.restart_current(plan, original_current)
        {
            return MuxRespawnResult::Unconfirmed;
        }
        if plan.kind == MuxRestartKind::OwnerDead {
            self.reopen_recovered_pane();
        }
        plan.phase = RestartPhase::Settled(MuxRespawnResult::Confirmed);
        MuxRespawnResult::Confirmed
    }

    /// Any evidence a replacement may have started holds a failed restart for inspection.
    pub fn abort_mux_restart(plan: &mut MuxRestart, result: MuxRespawnResult) -> MuxRespawnResult {
        let outcome = match result {
            MuxRespawnResult::Refused => MuxRespawnResult::Refused,
            _ => MuxRespawnResult::Unconfirmed,
        };
        if plan.outcome().is_none() {
            plan.phase = RestartPhase::Settled(outcome);
        }
        outcome
    }

    fn restart_current(&self, plan: &MuxRestart, original_current: bool) -> bool {
        original_current && self.lifecycle_current(&plan.permit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_terminal::PanePlacement;

    fn fixture() -> (SessionTerminal, PaneOperation) {
        let mut terminal = SessionTerminal::new(PanePlacement::Local, false, false, false);
        let permit = terminal.begin_lifecycle().unwrap();
        (terminal, permit)
    }

    fn prepare(terminal: &SessionTerminal, plan: &mut MuxRestart) {
        let driver = terminal
            .reserve_mux_restart_preparation(plan, false)
            .unwrap();
        for turn in driver.take_turns().unwrap() {
            assert!(terminal.authorize_mux_restart_preparation(plan, &turn, false, true));
        }
    }

    #[test]
    fn restart_refuses_dispatch_after_provider_preparation_is_withdrawn() {
        let (mut terminal, permit) = fixture();
        let mut plan =
            terminal.plan_mux_restart(&permit, MuxRestartKind::Force, MuxStartupPane::Live, false);
        assert_eq!(terminal.take_mux_restart(&mut plan, false), None);
        let driver = terminal
            .reserve_mux_restart_preparation(&mut plan, false)
            .unwrap();
        let mut turns = driver.take_turns().unwrap();
        assert!(terminal.authorize_mux_restart_preparation(
            &mut plan,
            &turns.next().unwrap(),
            false,
            true
        ));
        let next = turns.next().unwrap();
        assert!(!terminal.authorize_mux_restart_preparation(&mut plan, &next, true, true));
        assert!(!terminal.authorize_mux_restart_preparation(&mut plan, &next, false, true));
        assert_eq!(terminal.take_mux_restart(&mut plan, false), None);
    }

    #[test]
    fn restart_rules_distinguish_force_from_dead_only_and_require_positive_evidence() {
        let (terminal, permit) = fixture();
        for (kind, pane, expected) in [
            (
                MuxRestartKind::Force,
                MuxStartupPane::Live,
                MuxRestartAction::Force,
            ),
            (
                MuxRestartKind::AutomaticDead,
                MuxStartupPane::Live,
                MuxRestartAction::Live,
            ),
            (
                MuxRestartKind::OwnerDead,
                MuxStartupPane::Dead,
                MuxRestartAction::DeadOnly,
            ),
            (
                MuxRestartKind::Force,
                MuxStartupPane::Unknown,
                MuxRestartAction::Refused,
            ),
            (
                MuxRestartKind::Force,
                MuxStartupPane::Missing,
                MuxRestartAction::Refused,
            ),
        ] {
            assert_eq!(
                terminal
                    .plan_mux_restart(&permit, kind, pane, false)
                    .action(),
                expected
            );
        }
    }

    #[test]
    fn restart_authority_is_revocable_and_settlement_cannot_be_replayed() {
        let (mut terminal, permit) = fixture();
        let mut first =
            terminal.plan_mux_restart(&permit, MuxRestartKind::Force, MuxStartupPane::Live, false);
        let mut duplicate =
            terminal.plan_mux_restart(&permit, MuxRestartKind::Force, MuxStartupPane::Live, false);
        prepare(&terminal, &mut first);
        prepare(&terminal, &mut duplicate);
        assert!(!terminal.can_dispatch_mux_restart(&first, true));
        assert_eq!(terminal.take_mux_restart(&mut first, true), None);
        assert!(terminal.can_dispatch_mux_restart(&first, false));
        assert_eq!(
            terminal.take_mux_restart(&mut first, false),
            Some(MuxRestartAction::Force)
        );
        assert_eq!(terminal.take_mux_restart(&mut first, false), None);
        assert_eq!(terminal.take_mux_restart(&mut duplicate, false), None);
        assert_eq!(
            terminal.observe_mux_restart(&mut first, MuxRespawnResult::Confirmed, false, true),
            MuxRestartStep::Publish
        );
        assert_eq!(
            terminal.settle_mux_restart_publication(&mut first, true, true),
            MuxRespawnResult::Confirmed
        );
        assert!(!terminal.can_dispatch_mux_restart(&first, false));
        assert_eq!(
            terminal.settle_mux_restart_publication(&mut first, true, true),
            MuxRespawnResult::Unconfirmed
        );
        let permit = terminal.begin_lifecycle().unwrap();
        let mut stale =
            terminal.plan_mux_restart(&permit, MuxRestartKind::Force, MuxStartupPane::Live, false);
        prepare(&terminal, &mut stale);
        assert_eq!(
            terminal.take_mux_restart(&mut stale, false),
            Some(MuxRestartAction::Force)
        );
        terminal.begin_lifecycle().unwrap();
        assert!(!terminal.can_dispatch_mux_restart(&stale, false));
        assert_eq!(
            terminal.observe_mux_restart(&mut stale, MuxRespawnResult::Confirmed, false, true),
            MuxRestartStep::Unconfirmed
        );
    }

    #[test]
    fn restart_publication_requires_requested_pane_proof_and_current_hook_settlement() {
        let (mut terminal, permit) = fixture();
        let mut restart = terminal.plan_mux_restart(
            &permit,
            MuxRestartKind::OwnerDead,
            MuxStartupPane::Dead,
            false,
        );
        prepare(&terminal, &mut restart);
        assert_eq!(
            terminal.take_mux_restart(&mut restart, false),
            Some(MuxRestartAction::DeadOnly)
        );
        assert_eq!(
            terminal.observe_mux_restart(&mut restart, MuxRespawnResult::Confirmed, true, true),
            MuxRestartStep::ConfirmPane
        );
        assert_eq!(
            terminal.settle_mux_restart_publication(&mut restart, true, true),
            MuxRespawnResult::Unconfirmed
        );
        assert_eq!(
            terminal.confirm_mux_restart_pane(&mut restart, true),
            MuxRestartStep::Unconfirmed
        );

        let permit = terminal.begin_lifecycle().unwrap();
        let mut restart = terminal.plan_mux_restart(
            &permit,
            MuxRestartKind::OwnerDead,
            MuxStartupPane::Dead,
            false,
        );
        prepare(&terminal, &mut restart);
        assert_eq!(
            terminal.take_mux_restart(&mut restart, false),
            Some(MuxRestartAction::DeadOnly)
        );
        assert_eq!(
            terminal.observe_mux_restart(&mut restart, MuxRespawnResult::Confirmed, true, true),
            MuxRestartStep::ConfirmPane
        );
        assert_eq!(
            terminal.confirm_mux_restart_pane(&mut restart, true),
            MuxRestartStep::Publish
        );
        assert_eq!(
            terminal.settle_mux_restart_publication(&mut restart, false, true),
            MuxRespawnResult::Unconfirmed
        );
    }

    fn observation(owner_stop: bool) -> RestartObservation {
        RestartObservation {
            current: true,
            may_dispatch: true,
            owner_stop,
        }
    }

    #[test]
    fn restart_driver_withholds_publication_after_stop_interrupts_pane_confirmation() {
        let (mut terminal, permit) = fixture();
        let mut plan =
            terminal.plan_mux_restart(&permit, MuxRestartKind::Force, MuxStartupPane::Live, false);
        prepare(&terminal, &mut plan);
        let driver = terminal
            .reserve_mux_restart_execution(&mut plan, false)
            .unwrap();
        let mut turns = driver.take_turns().unwrap();
        let respawn = turns.next().unwrap();
        assert_eq!(
            terminal.authorize_mux_restart_turn(&mut plan, &respawn, observation(false)),
            Some(RestartCommand::Force)
        );
        assert_eq!(
            terminal.authorize_mux_restart_turn(&mut plan, &respawn, observation(false)),
            None
        );
        assert_eq!(
            terminal.observe_mux_restart(&mut plan, MuxRespawnResult::Confirmed, true, true),
            MuxRestartStep::ConfirmPane
        );
        let confirm = turns.next().unwrap();
        assert_eq!(
            terminal.authorize_mux_restart_turn(&mut plan, &confirm, observation(false)),
            Some(RestartCommand::ConfirmPane)
        );
        assert_eq!(
            terminal.confirm_mux_restart_pane(&mut plan, true),
            MuxRestartStep::Publish
        );
        assert_eq!(
            terminal.authorize_mux_restart_turn(
                &mut plan,
                &turns.next().unwrap(),
                observation(true)
            ),
            Some(RestartCommand::RefuseHooks)
        );
        assert_eq!(
            terminal.settle_mux_restart_publication(&mut plan, true, true),
            MuxRespawnResult::Unconfirmed
        );
        assert_eq!(
            terminal.authorize_mux_restart_turn(
                &mut plan,
                &turns.next().unwrap(),
                observation(true)
            ),
            Some(RestartCommand::Continue)
        );
        assert_eq!(plan.outcome(), Some(MuxRespawnResult::Unconfirmed));
    }

    #[test]
    fn restart_driver_distinguishes_refusal_before_respawn_from_a_confirmed_launch() {
        for stopped in [true, false] {
            let (mut terminal, permit) = fixture();
            let mut plan = terminal.plan_mux_restart(
                &permit,
                MuxRestartKind::Force,
                MuxStartupPane::Live,
                false,
            );
            prepare(&terminal, &mut plan);
            let driver = terminal
                .reserve_mux_restart_execution(&mut plan, false)
                .unwrap();
            let mut turns = driver.take_turns().unwrap();
            let respawn = terminal.authorize_mux_restart_turn(
                &mut plan,
                &turns.next().unwrap(),
                observation(stopped),
            );
            if stopped {
                assert_eq!(respawn, Some(RestartCommand::Continue));
            } else {
                assert_eq!(respawn, Some(RestartCommand::Force));
                assert_eq!(
                    terminal.observe_mux_restart(
                        &mut plan,
                        MuxRespawnResult::Confirmed,
                        false,
                        true
                    ),
                    MuxRestartStep::Publish
                );
            }
            assert_eq!(
                terminal.authorize_mux_restart_turn(
                    &mut plan,
                    &turns.next().unwrap(),
                    observation(stopped)
                ),
                Some(RestartCommand::Continue)
            );
            let settle = terminal.authorize_mux_restart_turn(
                &mut plan,
                &turns.next().unwrap(),
                observation(stopped),
            );
            let expected = if stopped {
                assert_eq!(settle, Some(RestartCommand::RefuseHooks));
                MuxRespawnResult::Refused
            } else {
                assert_eq!(settle, Some(RestartCommand::PublishHooks));
                assert_eq!(
                    terminal.settle_mux_restart_publication(&mut plan, true, true),
                    MuxRespawnResult::Confirmed
                );
                MuxRespawnResult::Confirmed
            };
            assert_eq!(
                terminal.authorize_mux_restart_turn(
                    &mut plan,
                    &turns.next().unwrap(),
                    observation(stopped)
                ),
                Some(RestartCommand::Continue)
            );
            assert_eq!(plan.outcome(), Some(expected));
        }
    }
}
