//! The start plan for one lifecycle operation and one observed tmux pane.

use super::{PaneOperation, PaneRouting, SessionTerminal};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

const RESPAWN_ATTACH_DELAY: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MuxStartupPane {
    Live,
    Dead,
    Missing,
    Unknown,
}

pub struct MuxStartupAdmission {
    pub provider: bool,
    pub boxed_viewer: bool,
    pub owner_stop: bool,
    pub attach_only: bool,
}

pub struct MuxFallbackEvidence {
    pub target: MuxStartupPane,
    pub original: Option<MuxStartupPane>,
    pub provider: bool,
    pub owner_stop: bool,
    pub original_transport_required: bool,
    pub dispatch_attempted: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MuxFallbackAction {
    Direct,
    Refused,
    UnconfirmedPane,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MuxStartupRefusal {
    UnconfirmedPane,
    ProviderHeld,
    OwnerStopHeld,
    ViewerEndpoint,
    UnconfirmedRespawn,
    Changed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MuxStartupAction {
    Attach,
    ConfirmHeldViewer,
    Respawn,
    Create,
    Recreate,
    Refused(MuxStartupRefusal),
    Complete,
    Unsettled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MuxStartupAttachment {
    pub restored: bool,
    pub respawned: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MuxStartupDelivery {
    Attached(MuxStartupAttachment),
    Direct,
}

/// Projection observed after releasing the pane operation. Only a failed
/// creation may leave the original slot vacant for a direct launch.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum MuxStartupClient {
    Original,
    Vacant,
    Changed,
}

enum Stage {
    Attach(MuxStartupAttachment, Option<Instant>),
    Attaching(MuxStartupAttachment),
    ConfirmHeldViewer(MuxStartupRefusal),
    Respawn,
    Respawning,
    Create(Creation),
    Creating(Creation),
    Refused(MuxStartupRefusal),
    Complete(MuxStartupDelivery),
    Consumed,
}

#[derive(Clone, Copy)]
enum Creation {
    Fresh,
    Missing,
    RefusedRespawn,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MuxRespawnResult {
    Confirmed,
    Refused,
    Unconfirmed,
}

pub struct MuxStartup {
    permit: PaneOperation,
    attach_only: bool,
    stage: Stage,
}

impl MuxStartup {
    pub fn action(&self) -> MuxStartupAction {
        match self.stage {
            Stage::Attach(..) => MuxStartupAction::Attach,
            Stage::ConfirmHeldViewer(_) => MuxStartupAction::ConfirmHeldViewer,
            Stage::Respawn => MuxStartupAction::Respawn,
            Stage::Create(Creation::Fresh) => MuxStartupAction::Create,
            Stage::Create(Creation::Missing | Creation::RefusedRespawn) => {
                MuxStartupAction::Recreate
            }
            Stage::Refused(reason) => MuxStartupAction::Refused(reason),
            Stage::Complete(_) => MuxStartupAction::Complete,
            Stage::Attaching(_) | Stage::Respawning | Stage::Creating(_) | Stage::Consumed => {
                MuxStartupAction::Unsettled
            }
        }
    }

    pub fn attachment_ready_at(&self) -> Option<Instant> {
        match self.stage {
            Stage::Attach(_, ready_at) => ready_at,
            _ => None,
        }
    }
}

fn choose(pane: Option<MuxStartupPane>, admission: &MuxStartupAdmission) -> Stage {
    let viewer_allowed = admission.boxed_viewer && pane != Some(MuxStartupPane::Missing);
    match pane {
        Some(MuxStartupPane::Live) if !admission.provider => {
            Stage::ConfirmHeldViewer(MuxStartupRefusal::ProviderHeld)
        }
        Some(MuxStartupPane::Live) if admission.owner_stop => {
            Stage::ConfirmHeldViewer(MuxStartupRefusal::OwnerStopHeld)
        }
        Some(MuxStartupPane::Live) => attach(true, None),
        Some(MuxStartupPane::Unknown) => Stage::Refused(MuxStartupRefusal::UnconfirmedPane),
        _ if !admission.provider && !viewer_allowed => {
            Stage::Refused(MuxStartupRefusal::ProviderHeld)
        }
        _ if admission.owner_stop => Stage::Refused(MuxStartupRefusal::OwnerStopHeld),
        Some(MuxStartupPane::Dead) => Stage::Respawn,
        Some(MuxStartupPane::Missing) if admission.attach_only => {
            Stage::Refused(MuxStartupRefusal::ViewerEndpoint)
        }
        Some(MuxStartupPane::Missing) => Stage::Create(Creation::Missing),
        None => Stage::Create(Creation::Fresh),
    }
}

fn attach(restored: bool, ready_at: Option<Instant>) -> Stage {
    Stage::Attach(
        MuxStartupAttachment {
            restored,
            respawned: ready_at.is_some(),
        },
        ready_at,
    )
}

impl SessionTerminal {
    pub fn plan_mux_startup(
        &mut self,
        permit: &PaneOperation,
        pane: Option<MuxStartupPane>,
        admission: MuxStartupAdmission,
    ) -> Option<MuxStartup> {
        if !self.uses_mux() {
            return None;
        }
        self.lifecycle
            .claim_mux_activation(permit)
            .then(|| MuxStartup {
                permit: permit.clone(),
                attach_only: admission.attach_only,
                stage: choose(pane, &admission),
            })
    }

    /// A held provider or pending owner stop may only attach after both
    /// observations report a live pane under the original lifecycle permit.
    pub fn confirm_mux_startup_view(&self, plan: &mut MuxStartup, pane: MuxStartupPane) -> bool {
        if !self.lifecycle_current(&plan.permit) {
            return false;
        }
        let Stage::ConfirmHeldViewer(refusal) = plan.stage else {
            return false;
        };
        plan.stage = if pane == MuxStartupPane::Live {
            attach(true, None)
        } else {
            Stage::Refused(refusal)
        };
        true
    }

    pub fn take_mux_startup_respawn(&self, plan: &mut MuxStartup, owner_stop: bool) -> bool {
        if !self.lifecycle_current(&plan.permit)
            || owner_stop
            || !matches!(plan.stage, Stage::Respawn)
        {
            return false;
        }
        plan.stage = Stage::Respawning;
        true
    }

    pub fn settle_mux_startup_respawn(
        &self,
        plan: &mut MuxStartup,
        result: MuxRespawnResult,
        now: Instant,
    ) -> bool {
        if !self.lifecycle_current(&plan.permit) || !matches!(plan.stage, Stage::Respawning) {
            return false;
        }
        plan.stage = match result {
            MuxRespawnResult::Confirmed => attach(true, Some(now + RESPAWN_ATTACH_DELAY)),
            MuxRespawnResult::Unconfirmed => Stage::Refused(MuxStartupRefusal::UnconfirmedRespawn),
            MuxRespawnResult::Refused if plan.attach_only => {
                Stage::Refused(MuxStartupRefusal::ViewerEndpoint)
            }
            MuxRespawnResult::Refused => Stage::Create(Creation::RefusedRespawn),
        };
        true
    }

    pub fn acknowledge_mux_startup_creation(&mut self, plan: &mut MuxStartup) -> bool {
        if !self.lifecycle_current(&plan.permit) || !matches!(plan.stage, Stage::Creating(_)) {
            return false;
        }
        self.input_authority.revoke();
        self.lifecycle.replace_mux_binding(true);
        plan.stage = attach(false, None);
        true
    }

    pub fn take_mux_startup_creation(
        &self,
        plan: &mut MuxStartup,
        pane: Option<MuxStartupPane>,
        owner_stop: bool,
    ) -> Result<(), MuxStartupRefusal> {
        let Stage::Create(creation) = plan.stage else {
            return Err(MuxStartupRefusal::Changed);
        };
        if !self.lifecycle_current(&plan.permit) {
            return Err(MuxStartupRefusal::Changed);
        }
        if owner_stop {
            return Err(MuxStartupRefusal::OwnerStopHeld);
        }
        if !matches!(
            (creation, pane),
            (Creation::Fresh, None)
                | (Creation::Missing, Some(MuxStartupPane::Missing))
                | (
                    Creation::RefusedRespawn,
                    Some(MuxStartupPane::Missing | MuxStartupPane::Dead)
                )
        ) {
            return Err(MuxStartupRefusal::UnconfirmedPane);
        }
        plan.stage = Stage::Creating(creation);
        Ok(())
    }

    /// Consume the pending creation only if there is no evidence that its
    /// provider started and both the intended and saved pane are known.
    pub fn take_mux_startup_fallback(
        &self,
        plan: &mut MuxStartup,
        evidence: MuxFallbackEvidence,
    ) -> MuxFallbackAction {
        if !self.lifecycle_current(&plan.permit)
            || !matches!(plan.stage, Stage::Creating(_))
            || plan.attach_only
            || !evidence.provider
            || evidence.owner_stop
            || evidence.original_transport_required
            || evidence.dispatch_attempted
        {
            return MuxFallbackAction::Refused;
        }
        let original = match (evidence.original, &plan.stage) {
            (None, Stage::Creating(Creation::Missing | Creation::RefusedRespawn)) => {
                Some(MuxStartupPane::Unknown)
            }
            (observed, _) => observed,
        };
        let panes = [Some(evidence.target), original];
        if panes.contains(&Some(MuxStartupPane::Unknown)) {
            return MuxFallbackAction::UnconfirmedPane;
        }
        if panes.contains(&Some(MuxStartupPane::Live)) {
            return MuxFallbackAction::Refused;
        }
        plan.stage = Stage::Complete(MuxStartupDelivery::Direct);
        MuxFallbackAction::Direct
    }

    pub fn take_mux_startup_attachment(
        &self,
        plan: &mut MuxStartup,
        now: Instant,
    ) -> Option<MuxStartupAttachment> {
        if !self.lifecycle_current(&plan.permit) {
            return None;
        }
        let Stage::Attach(attachment, ready_at) = plan.stage else {
            return None;
        };
        if ready_at.is_some_and(|ready_at| now < ready_at) {
            return None;
        }
        plan.stage = Stage::Attaching(attachment);
        Some(attachment)
    }

    pub fn acknowledge_mux_startup_attachment(&self, plan: &mut MuxStartup) -> bool {
        let Stage::Attaching(attachment) = plan.stage else {
            return false;
        };
        if !self.lifecycle_current(&plan.permit) {
            return false;
        }
        plan.stage = Stage::Complete(MuxStartupDelivery::Attached(attachment));
        true
    }

    /// Never infer a launch from a disappearing client. Even an unsuccessful
    /// delivery consumes this plan so a stale selection cannot be retried.
    pub fn take_mux_startup_delivery(
        &mut self,
        plan: &mut MuxStartup,
        client: MuxStartupClient,
    ) -> Option<MuxStartupDelivery> {
        let Stage::Complete(delivery) = std::mem::replace(&mut plan.stage, Stage::Consumed) else {
            return None;
        };
        let matches = matches!(
            (delivery, client),
            (MuxStartupDelivery::Attached(_), MuxStartupClient::Original)
                | (MuxStartupDelivery::Direct, MuxStartupClient::Vacant)
        );
        let attached = client == MuxStartupClient::Original;
        if !matches || !self.lifecycle.startup_finished(&plan.permit, attached) {
            return None;
        }
        // An attempted fallback is insufficient. Only a consumed delivery
        // for the original vacant transport can switch later dispatches.
        if delivery == MuxStartupDelivery::Direct {
            self.input_authority.revoke();
            self.lifecycle.replace_mux_binding(true);
            self.routing = PaneRouting::Direct;
        }
        Some(delivery)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terminal() -> SessionTerminal {
        SessionTerminal::test_mux()
    }

    fn plan(
        terminal: &mut SessionTerminal,
        pane: Option<MuxStartupPane>,
        admission: MuxStartupAdmission,
    ) -> MuxStartup {
        let permit = terminal.begin_lifecycle().unwrap();
        terminal.plan_mux_startup(&permit, pane, admission).unwrap()
    }

    fn admitted(attach_only: bool) -> MuxStartupAdmission {
        MuxStartupAdmission {
            provider: true,
            boxed_viewer: false,
            owner_stop: false,
            attach_only,
        }
    }

    fn missing_target() -> MuxFallbackEvidence {
        MuxFallbackEvidence {
            target: MuxStartupPane::Missing,
            original: None,
            provider: true,
            owner_stop: false,
            original_transport_required: false,
            dispatch_attempted: false,
        }
    }

    fn attached(session: &mut SessionTerminal) -> MuxStartup {
        let mut view = plan(session, Some(MuxStartupPane::Live), admitted(false));
        session
            .take_mux_startup_attachment(&mut view, Instant::now())
            .unwrap();
        assert!(session.acknowledge_mux_startup_attachment(&mut view));
        session.stage_client();
        assert!(session.finish_lifecycle(&view.permit, 1.0));
        view
    }

    impl SessionTerminal {
        pub(crate) fn attach_test_shell(&mut self) {
            let mut view = attached(self);
            assert!(matches!(
                self.take_mux_startup_delivery(&mut view, MuxStartupClient::Original),
                Some(MuxStartupDelivery::Attached(_))
            ));
        }
    }

    fn direct(session: &mut SessionTerminal) -> MuxStartup {
        let mut fresh = plan(session, None, admitted(false));
        session
            .take_mux_startup_creation(&mut fresh, None, false)
            .unwrap();
        assert_eq!(
            session.take_mux_startup_fallback(&mut fresh, missing_target()),
            MuxFallbackAction::Direct
        );
        assert!(session.finish_lifecycle(&fresh.permit, 2.0));
        fresh
    }

    #[test]
    fn a_lost_or_changed_viewer_never_permits_direct_launch_or_retry() {
        use MuxStartupClient::{Changed, Original, Vacant};
        let mut session = terminal();
        for wrong in [Vacant, Changed] {
            let mut view = attached(&mut session);
            assert_eq!(session.take_mux_startup_delivery(&mut view, wrong), None);
            assert_eq!(session.take_mux_startup_delivery(&mut view, Original), None);
        }
        let mut view = attached(&mut session);
        assert_eq!(
            session.take_mux_startup_delivery(&mut view, Original),
            Some(MuxStartupDelivery::Attached(MuxStartupAttachment {
                restored: true,
                respawned: false,
            }))
        );
        assert_eq!(session.take_mux_startup_delivery(&mut view, Original), None);
    }

    #[test]
    fn direct_launch_requires_the_original_vacancy_and_a_consumable_fallback() {
        use MuxStartupClient::{Changed, Original, Vacant};
        let mut session = terminal();
        for wrong in [Original, Changed] {
            let mut fresh = direct(&mut session);
            assert_eq!(session.take_mux_startup_delivery(&mut fresh, wrong), None);
            assert_eq!(session.take_mux_startup_delivery(&mut fresh, Vacant), None);
            assert!(session.uses_mux());
        }
        let mut fresh = direct(&mut session);
        assert!(session.uses_mux());
        assert_eq!(
            session.take_mux_startup_delivery(&mut fresh, Vacant),
            Some(MuxStartupDelivery::Direct)
        );
        assert!(!session.uses_mux());
        assert_eq!(session.take_mux_startup_delivery(&mut fresh, Vacant), None);
    }

    #[test]
    fn a_consumed_fallback_can_only_publish_its_first_direct_client() {
        use crate::session_terminal::{
            TerminalClientKind,
            startup::{SessionLaunchRoute, SessionStartKind},
        };
        let mut session = terminal();
        let original = session.capture_transport();
        let binding = session.binding();
        let mut fresh = direct(&mut session);
        assert_eq!(
            session.take_mux_startup_delivery(&mut fresh, MuxStartupClient::Vacant),
            Some(MuxStartupDelivery::Direct)
        );
        assert!(!binding.current());
        let ready = |session: &SessionTerminal| {
            session.workspace_launch_ready(
                &original,
                SessionLaunchRoute::Mux,
                SessionStartKind::Shell,
            )
        };
        assert!(!ready(&session));
        session.stage_client();
        session.bind_client(TerminalClientKind::Shell);
        assert!(ready(&session));
        session.replace_mux_binding();
        assert!(!ready(&session));
    }

    #[test]
    fn delivery_rejects_a_second_unsubscribed_client_or_a_lost_first_client() {
        for replace in [false, true] {
            let mut session = terminal();
            let mut view = attached(&mut session);
            session.clear_client();
            if replace {
                session.stage_client();
            }
            assert_eq!(
                session.take_mux_startup_delivery(&mut view, MuxStartupClient::Original),
                None
            );
        }
    }

    #[test]
    fn delivery_expires_on_another_activation_or_even_a_short_lived_client() {
        use MuxStartupClient::{Original, Vacant};
        let mut session = terminal();
        let mut view = attached(&mut session);
        let mut fresh = direct(&mut session);
        assert_eq!(session.take_mux_startup_delivery(&mut view, Original), None);
        session.bind_client(crate::session_terminal::TerminalClientKind::Shell);
        session.clear_client();
        assert_eq!(session.take_mux_startup_delivery(&mut fresh, Vacant), None);
        let mut view = attached(&mut session);
        assert_eq!(
            terminal().take_mux_startup_delivery(&mut view, Original),
            None
        );
    }

    #[test]
    fn only_an_acknowledged_creation_can_advance_the_selected_pane() {
        use crate::session_terminal::{RestoreTarget, TerminalClientKind};
        let mut session = terminal();
        let restore = session.restore_transport(RestoreTarget::Launch);
        let surviving = session.restore_transport(RestoreTarget::SurvivingPane);
        let mut creation = plan(&mut session, None, admitted(false));
        let captured = session.capture_transport();
        assert_eq!(
            session.take_mux_startup_creation(&mut creation, None, false),
            Ok(())
        );
        assert!(session.acknowledge_mux_startup_creation(&mut creation));
        assert!(!session.acknowledge_mux_startup_creation(&mut creation));
        assert!(!session.capture_current(&captured));
        assert!(session.lifecycle_current(&creation.permit));
        assert!(session.finish_lifecycle(&creation.permit, 1.0));
        session.stage_client();
        session.bind_client(TerminalClientKind::Interactive);
        assert!(!session.restore_transport_ready(&surviving));
        assert!(session.restore_transport_ready(&restore));
        session.replace_mux_binding();
        assert!(!session.restore_transport_ready(&restore));
    }

    #[test]
    fn a_missing_and_reinstated_pane_retires_the_pending_creation_and_its_result() {
        let mut session = terminal();
        let mut creation = plan(&mut session, None, admitted(false));
        assert_eq!(
            session.take_mux_startup_creation(&mut creation, None, false),
            Ok(())
        );
        session.replace_mux_binding();
        session.replace_mux_binding();
        assert!(!session.acknowledge_mux_startup_creation(&mut creation));
        assert!(!session.finish_lifecycle(&creation.permit, 1.0));
        let fresh = plan(&mut session, None, admitted(false));
        assert!(session.lifecycle_current(&fresh.permit));
    }

    #[test]
    fn only_current_issued_creation_can_fall_back_once() {
        let mut session = terminal();
        let mut creating = plan(&mut session, None, admitted(false));
        assert_eq!(
            session.take_mux_startup_fallback(&mut creating, missing_target()),
            MuxFallbackAction::Refused
        );
        assert!(!session.acknowledge_mux_startup_creation(&mut creating));
        assert_eq!(
            session.take_mux_startup_creation(&mut creating, None, false),
            Ok(())
        );
        assert_eq!(creating.action(), MuxStartupAction::Unsettled);
        assert_eq!(
            session.take_mux_startup_creation(&mut creating, None, false),
            Err(MuxStartupRefusal::Changed)
        );
        let foreign = terminal();
        assert_eq!(
            foreign.take_mux_startup_fallback(&mut creating, missing_target()),
            MuxFallbackAction::Refused
        );
        assert_eq!(
            session.take_mux_startup_fallback(&mut creating, missing_target()),
            MuxFallbackAction::Direct
        );
        assert_eq!(creating.action(), MuxStartupAction::Complete);
        assert_eq!(
            session.take_mux_startup_fallback(&mut creating, missing_target()),
            MuxFallbackAction::Refused
        );
        assert!(!session.acknowledge_mux_startup_creation(&mut creating));

        let mut stale = plan(&mut session, None, admitted(false));
        assert_eq!(
            session.take_mux_startup_creation(&mut stale, None, false),
            Ok(())
        );
        session.begin_lifecycle().unwrap();
        assert_eq!(
            session.take_mux_startup_fallback(&mut stale, missing_target()),
            MuxFallbackAction::Refused
        );
        assert!(!session.acknowledge_mux_startup_creation(&mut stale));
    }

    #[test]
    fn fallback_requires_known_target_and_original_without_dispatch_or_holds() {
        let mut session = terminal();
        let mut creating = plan(&mut session, Some(MuxStartupPane::Missing), admitted(false));
        assert_eq!(
            session.take_mux_startup_creation(&mut creating, Some(MuxStartupPane::Missing), true),
            Err(MuxStartupRefusal::OwnerStopHeld)
        );
        assert_eq!(
            session.take_mux_startup_creation(&mut creating, Some(MuxStartupPane::Missing), false),
            Ok(())
        );
        assert_eq!(
            session.take_mux_startup_fallback(&mut creating, missing_target()),
            MuxFallbackAction::UnconfirmedPane
        );
        let missing = || MuxFallbackEvidence {
            original: Some(MuxStartupPane::Missing),
            ..missing_target()
        };
        for denied in [
            MuxFallbackEvidence {
                dispatch_attempted: true,
                ..missing()
            },
            MuxFallbackEvidence {
                provider: false,
                ..missing()
            },
            MuxFallbackEvidence {
                owner_stop: true,
                ..missing()
            },
            MuxFallbackEvidence {
                original_transport_required: true,
                ..missing()
            },
            MuxFallbackEvidence {
                target: MuxStartupPane::Live,
                ..missing()
            },
            MuxFallbackEvidence {
                original: Some(MuxStartupPane::Live),
                ..missing()
            },
        ] {
            assert_eq!(
                session.take_mux_startup_fallback(&mut creating, denied),
                MuxFallbackAction::Refused
            );
        }
        assert_eq!(
            session.take_mux_startup_fallback(
                &mut creating,
                MuxFallbackEvidence {
                    target: MuxStartupPane::Unknown,
                    ..missing()
                },
            ),
            MuxFallbackAction::UnconfirmedPane
        );
        assert_eq!(
            session.take_mux_startup_fallback(&mut creating, missing()),
            MuxFallbackAction::Direct
        );

        let mut viewer = plan(&mut session, None, admitted(true));
        assert_eq!(
            session.take_mux_startup_creation(&mut viewer, None, false),
            Ok(())
        );
        assert_eq!(
            session.take_mux_startup_fallback(&mut viewer, missing_target()),
            MuxFallbackAction::Refused
        );
    }

    #[test]
    fn held_input_still_allows_a_known_live_viewer_and_unknown_evidence_cannot_start_a_provider() {
        let mut session = terminal();
        let held = || MuxStartupAdmission {
            provider: false,
            owner_stop: true,
            ..admitted(false)
        };
        let mut live = plan(&mut session, Some(MuxStartupPane::Live), held());
        let now = Instant::now();
        assert_eq!(live.action(), MuxStartupAction::ConfirmHeldViewer);
        assert!(
            session
                .take_mux_startup_attachment(&mut live, now)
                .is_none()
        );
        assert!(session.confirm_mux_startup_view(&mut live, MuxStartupPane::Live));
        assert_eq!(
            session.take_mux_startup_attachment(&mut live, now),
            Some(MuxStartupAttachment {
                restored: true,
                respawned: false
            })
        );
        assert!(
            session
                .take_mux_startup_attachment(&mut live, now)
                .is_none()
        );
        assert!(session.acknowledge_mux_startup_attachment(&mut live));
        assert_eq!(live.action(), MuxStartupAction::Complete);
        assert!(!session.acknowledge_mux_startup_attachment(&mut live));
        for (provider, refusal) in [
            (false, MuxStartupRefusal::ProviderHeld),
            (true, MuxStartupRefusal::OwnerStopHeld),
        ] {
            let mut changed = plan(
                &mut session,
                Some(MuxStartupPane::Live),
                MuxStartupAdmission { provider, ..held() },
            );
            assert!(session.confirm_mux_startup_view(&mut changed, MuxStartupPane::Missing));
            assert_eq!(changed.action(), MuxStartupAction::Refused(refusal));
            assert!(!session.confirm_mux_startup_view(&mut changed, MuxStartupPane::Live));
            assert!(!session.acknowledge_mux_startup_creation(&mut changed));
        }
        let unknown = plan(&mut session, Some(MuxStartupPane::Unknown), admitted(false));
        assert_eq!(
            unknown.action(),
            MuxStartupAction::Refused(MuxStartupRefusal::UnconfirmedPane)
        );
        let boxed = plan(
            &mut session,
            Some(MuxStartupPane::Dead),
            MuxStartupAdmission {
                boxed_viewer: true,
                ..held()
            },
        );
        assert_eq!(
            boxed.action(),
            MuxStartupAction::Refused(MuxStartupRefusal::OwnerStopHeld)
        );
    }

    #[test]
    fn only_a_refused_respawn_can_be_replaced_by_creation() {
        let mut session = terminal();
        let now = Instant::now();
        for (viewer, result, expected) in [
            (
                false,
                MuxRespawnResult::Unconfirmed,
                MuxStartupAction::Refused(MuxStartupRefusal::UnconfirmedRespawn),
            ),
            (
                true,
                MuxRespawnResult::Refused,
                MuxStartupAction::Refused(MuxStartupRefusal::ViewerEndpoint),
            ),
            (false, MuxRespawnResult::Refused, MuxStartupAction::Recreate),
        ] {
            let mut attempt = plan(&mut session, Some(MuxStartupPane::Dead), admitted(viewer));
            assert!(!session.settle_mux_startup_respawn(&mut attempt, result, now));
            assert!(!session.take_mux_startup_respawn(&mut attempt, true));
            assert!(session.take_mux_startup_respawn(&mut attempt, false));
            assert!(!session.take_mux_startup_respawn(&mut attempt, false));
            assert!(session.settle_mux_startup_respawn(&mut attempt, result, now));
            assert_eq!(attempt.action(), expected);
            assert!(!session.acknowledge_mux_startup_creation(&mut attempt));
            assert!(!session.settle_mux_startup_respawn(
                &mut attempt,
                MuxRespawnResult::Refused,
                now
            ));
            if expected != MuxStartupAction::Recreate {
                assert_eq!(
                    session.take_mux_startup_creation(
                        &mut attempt,
                        Some(MuxStartupPane::Dead),
                        false
                    ),
                    Err(MuxStartupRefusal::Changed)
                );
                continue;
            }
            for pane in [MuxStartupPane::Live, MuxStartupPane::Unknown] {
                assert_eq!(
                    session.take_mux_startup_creation(&mut attempt, Some(pane), false),
                    Err(MuxStartupRefusal::UnconfirmedPane)
                );
            }
            assert_eq!(
                session.take_mux_startup_creation(&mut attempt, Some(MuxStartupPane::Dead), false),
                Ok(())
            );
            assert!(session.acknowledge_mux_startup_creation(&mut attempt));
            assert_eq!(
                session.take_mux_startup_attachment(&mut attempt, now),
                Some(MuxStartupAttachment {
                    restored: false,
                    respawned: false
                })
            );
        }
    }

    #[test]
    fn attachment_needs_a_current_lifecycle_and_an_acknowledged_pane() {
        let mut session = terminal();
        let now = Instant::now();
        let mut fresh_viewer = plan(&mut session, None, admitted(true));
        assert_eq!(fresh_viewer.action(), MuxStartupAction::Create);
        assert!(
            session
                .take_mux_startup_attachment(&mut fresh_viewer, now)
                .is_none()
        );
        let vanished = plan(&mut session, Some(MuxStartupPane::Missing), admitted(true));
        assert_eq!(
            vanished.action(),
            MuxStartupAction::Refused(MuxStartupRefusal::ViewerEndpoint)
        );

        let mut restored = plan(&mut session, Some(MuxStartupPane::Dead), admitted(false));
        assert!(session.take_mux_startup_respawn(&mut restored, false));
        assert!(session.settle_mux_startup_respawn(
            &mut restored,
            MuxRespawnResult::Confirmed,
            now
        ));
        assert_eq!(
            restored.attachment_ready_at(),
            Some(now + RESPAWN_ATTACH_DELAY)
        );
        assert!(
            session
                .take_mux_startup_attachment(&mut restored, now)
                .is_none()
        );
        assert!(!session.acknowledge_mux_startup_attachment(&mut restored));
        assert_eq!(
            session.take_mux_startup_attachment(&mut restored, now + RESPAWN_ATTACH_DELAY),
            Some(MuxStartupAttachment {
                restored: true,
                respawned: true
            })
        );
        assert!(!terminal().acknowledge_mux_startup_attachment(&mut restored));
        session.begin_lifecycle().unwrap();
        assert!(!session.acknowledge_mux_startup_attachment(&mut restored));
    }

    #[test]
    fn a_lifecycle_cannot_issue_a_second_startup_or_a_separate_restart() {
        use super::super::mux_restart::MuxRestartKind;

        let mut session = terminal();
        let permit = session.begin_lifecycle().unwrap();
        assert!(
            session
                .plan_mux_startup(&permit, None, admitted(false))
                .is_some()
        );
        assert!(
            session
                .plan_mux_startup(&permit, None, admitted(false))
                .is_none()
        );
        let mut restart =
            session.plan_mux_restart(&permit, MuxRestartKind::Force, MuxStartupPane::Live, false);
        let driver = session
            .reserve_mux_restart_preparation(&mut restart, false)
            .unwrap();
        for turn in driver.take_turns().unwrap() {
            assert!(session.authorize_mux_restart_preparation(&mut restart, &turn, false, true));
        }
        assert!(session.take_mux_restart(&mut restart, false).is_none());
    }
}
