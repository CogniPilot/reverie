//! One-use dispatch of the remaining workspace startup effects.

use super::{Authority, Completion, WorkspaceStart};
use crate::{
    live_sessions::effects::{Driver, Sequence, Turn},
    session_terminal::startup::SessionLaunchRoute,
};
use std::sync::Arc;

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum WorkspaceLaunchEffect {
    Prepare,
    Mux,
    Direct,
    RetainedPane,
    Complete,
}

pub(super) struct WorkspaceLaunch {
    route: SessionLaunchRoute,
    sequence: Sequence<WorkspaceLaunchEffect>,
    completed: bool,
}

impl WorkspaceLaunch {
    pub(super) fn completed(&self) -> bool {
        self.completed
    }
}

impl Authority {
    pub fn reserve_workspace_launch(
        &self,
        start: &mut WorkspaceStart,
        mode: &[u16],
        route: SessionLaunchRoute,
    ) -> Option<Driver<WorkspaceLaunchEffect>> {
        if start.launch.is_some() || start.mode != mode || !start.may_prepare(self) {
            return None;
        }
        use WorkspaceLaunchEffect::{Complete, Direct, Mux, Prepare, RetainedPane};
        let effects: &[_] = match (route, start.preparation.is_some()) {
            (SessionLaunchRoute::Mux, true) => &[Prepare, Mux, Complete],
            (SessionLaunchRoute::Direct, true) => &[Prepare, Direct, Complete],
            (SessionLaunchRoute::Mux, false) => &[Mux, Complete],
            (SessionLaunchRoute::Direct, false) => &[Direct, Complete],
            (SessionLaunchRoute::RetainedPane, true) => &[RetainedPane, Complete],
            (SessionLaunchRoute::RetainedPane, false) => return None,
        };
        let mut sequence = Sequence::new(Arc::from(effects));
        let driver = sequence.reserve_driver()?;
        start.launch = Some(WorkspaceLaunch {
            route,
            sequence,
            completed: false,
        });
        Some(driver)
    }

    pub fn authorize_workspace_launch(
        &self,
        start: &mut WorkspaceStart,
        mode: &[u16],
        turn: &Turn<WorkspaceLaunchEffect>,
        observed_route: Option<SessionLaunchRoute>,
    ) -> bool {
        use WorkspaceLaunchEffect::{Complete, Direct, Mux, Prepare, RetainedPane};
        let effect = turn.effect();
        let route_current = start
            .launch
            .as_ref()
            .is_some_and(|launch| Some(launch.route) == observed_route);
        let current = match effect {
            Complete => {
                matches!(start.completion, Completion::Launching)
                    && self.workspace_start_current(start, mode, false)
            }
            Mux | Direct => route_current && start.mode == mode && start.preparation_current(self),
            Prepare | RetainedPane => {
                route_current && start.mode == mode && start.may_prepare(self)
            }
        };
        let Some(launch) = &mut start.launch else {
            return false;
        };
        if !launch.sequence.authorize(turn, current) {
            return false;
        }
        launch.completed = effect == Complete;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider_hooks::WorkspaceStartStep;

    #[test]
    fn a_changed_transport_cannot_continue_through_the_original_launch_plan() {
        let mut office = Authority::default();
        let mut start = office.begin_workspace_start(vec![1], true).unwrap();
        let driver = office
            .reserve_workspace_launch(&mut start, &[1], SessionLaunchRoute::Mux)
            .unwrap();
        assert!(
            office
                .reserve_workspace_launch(&mut start, &[1], SessionLaunchRoute::Direct)
                .is_none()
        );
        let mut turns = driver.take_turns().unwrap();
        let prepare = turns.next().unwrap();
        let mux = turns.next().unwrap();
        let complete = turns.next().unwrap();
        assert!(office.authorize_workspace_launch(
            &mut start,
            &[1],
            &prepare,
            Some(SessionLaunchRoute::Mux)
        ));
        let preparation = office
            .reserve_workspace_preparation(&mut start, &[1])
            .unwrap();
        for turn in preparation.take_turns().unwrap() {
            assert!(office.authorize_workspace_preparation(&mut start, &[1], &turn, true));
        }
        assert!(!office.authorize_workspace_launch(
            &mut start,
            &[1],
            &mux,
            Some(SessionLaunchRoute::Direct)
        ));
        assert!(!office.authorize_workspace_launch(
            &mut start,
            &[1],
            &mux,
            Some(SessionLaunchRoute::Mux)
        ));
        assert!(!office.authorize_workspace_launch(&mut start, &[1], &complete, None));
        assert_eq!(
            office
                .reserve_workspace_completion(&mut start, &[1], None, None)
                .0,
            WorkspaceStartStep::Changed
        );
    }

    #[test]
    fn shell_launch_must_finish_its_original_native_sequence_before_settlement() {
        let mut office = Authority::default();
        let mut start = office.begin_workspace_start(vec![1], false).unwrap();
        let driver = office
            .reserve_workspace_launch(&mut start, &[1], SessionLaunchRoute::Direct)
            .unwrap();
        let mut turns = driver.take_turns().unwrap();
        let direct = turns.next().unwrap();
        let complete = turns.next().unwrap();
        assert!(turns.next().is_none());
        assert!(office.authorize_workspace_launch(
            &mut start,
            &[1],
            &direct,
            Some(SessionLaunchRoute::Direct)
        ));
        assert_eq!(
            office
                .reserve_workspace_completion(&mut start, &[1], None, None)
                .0,
            WorkspaceStartStep::Changed
        );
        assert!(office.authorize_workspace_launch(&mut start, &[1], &complete, None));
        assert_eq!(
            office
                .reserve_workspace_completion(&mut start, &[1], None, None)
                .0,
            WorkspaceStartStep::Complete
        );
        assert!(!office.authorize_workspace_launch(&mut start, &[1], &complete, None));
    }
}
