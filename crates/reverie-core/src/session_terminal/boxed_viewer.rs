//! Repair the original boxed provider's disposable viewer in one lifecycle.
use super::{PaneOperation, PanePlacement, SessionTerminal};
use crate::terminal_pane::{Liveness, checked_pid};

pub struct BoxedViewerProof {
    operation: PaneOperation,
    epoch: u32,
    may_respawn: bool,
    stage: Stage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoxedViewerAction {
    Attach,
    RespawnEnded,
}

#[derive(Clone, Copy)]
struct Binding {
    pane: i32,
    client: i32,
}

#[derive(Clone, Copy)]
enum Stage {
    Select,
    Respawning,
    Attach(i32),
    Attaching(i32),
    FirstRead(Binding),
    FinalRead(Binding),
    Ready(Binding),
    Publishing(Binding),
    Finished,
}

impl Stage {
    fn pane(self) -> Option<i32> {
        match self {
            Self::Attach(pane) | Self::Attaching(pane) => Some(pane),
            Self::FirstRead(binding)
            | Self::FinalRead(binding)
            | Self::Ready(binding)
            | Self::Publishing(binding) => Some(binding.pane),
            Self::Select | Self::Respawning | Self::Finished => None,
        }
    }
}

impl BoxedViewerProof {
    pub fn awaits_census(&self) -> bool {
        matches!(self.stage, Stage::FirstRead(_))
    }
}

impl SessionTerminal {
    pub fn begin_boxed_viewer_proof(
        &mut self,
        operation: &PaneOperation,
        may_respawn: bool,
    ) -> Option<BoxedViewerProof> {
        if self.placement != PanePlacement::Docker
            || !self.lifecycle_current(operation)
            || self.mux_writing()
        {
            return None;
        }
        let epoch = self.epoch?;
        self.hold_viewer();
        Some(BoxedViewerProof {
            operation: operation.clone(),
            epoch,
            may_respawn,
            stage: Stage::Select,
        })
    }

    fn boxed_viewer_current(&self, proof: &BoxedViewerProof) -> bool {
        self.input_held()
            && !self.mux_writing()
            && self.epoch == Some(proof.epoch)
            && self.lifecycle_current(&proof.operation)
    }

    pub fn select_boxed_viewer_pane(
        &self,
        proof: &mut BoxedViewerProof,
        pane: Liveness,
    ) -> Option<BoxedViewerAction> {
        if !self.boxed_viewer_current(proof) || !matches!(proof.stage, Stage::Select) {
            return None;
        }
        let (stage, action) = match pane {
            Liveness::Live(pid) if pid > 0 => (Stage::Attach(pid), Some(BoxedViewerAction::Attach)),
            Liveness::Dead if proof.may_respawn => {
                (Stage::Respawning, Some(BoxedViewerAction::RespawnEnded))
            }
            _ => (Stage::Finished, None),
        };
        proof.stage = stage;
        action
    }

    pub fn acknowledge_boxed_viewer_respawn(
        &self,
        proof: &mut BoxedViewerProof,
        pid: Option<f64>,
    ) -> bool {
        if !self.boxed_viewer_current(proof) || !matches!(proof.stage, Stage::Respawning) {
            return false;
        }
        proof.stage = pid
            .and_then(checked_pid)
            .map_or(Stage::Finished, Stage::Attach);
        matches!(proof.stage, Stage::Attach(_))
    }

    pub fn boxed_viewer_pane_matches(&self, proof: &BoxedViewerProof, pid: f64) -> bool {
        self.boxed_viewer_current(proof)
            && checked_pid(pid).is_some_and(|pid| Some(pid) == proof.stage.pane())
    }

    pub fn claim_boxed_viewer_attachment(&self, proof: &mut BoxedViewerProof, pid: f64) -> bool {
        let Stage::Attach(pane) = proof.stage else {
            return false;
        };
        if !self.boxed_viewer_pane_matches(proof, pid) {
            return false;
        }
        proof.stage = Stage::Attaching(pane);
        true
    }

    pub fn acknowledge_boxed_viewer_client(&self, proof: &mut BoxedViewerProof, pid: f64) -> bool {
        let Stage::Attaching(pane) = proof.stage else {
            return false;
        };
        if !self.boxed_viewer_current(proof) {
            return false;
        }
        proof.stage = checked_pid(pid).map_or(Stage::Finished, |client| {
            Stage::FirstRead(Binding { pane, client })
        });
        proof.awaits_census()
    }

    /// Accept the two reads of the same pane and client around Engine revalidation.
    pub fn observe_boxed_viewer(
        &self,
        proof: &mut BoxedViewerProof,
        pid: Option<f64>,
        client_pid: f64,
    ) -> bool {
        if !self.boxed_viewer_current(proof) {
            return false;
        }
        let (binding, next) = match proof.stage {
            Stage::FirstRead(binding) => (binding, Stage::FinalRead(binding)),
            Stage::FinalRead(binding) => (binding, Stage::Ready(binding)),
            _ => return false,
        };
        let matched = pid.and_then(checked_pid) == Some(binding.pane)
            && checked_pid(client_pid) == Some(binding.client);
        proof.stage = if matched { next } else { Stage::Finished };
        matched
    }

    pub fn claim_boxed_viewer_publication(&self, proof: &mut BoxedViewerProof) -> bool {
        let Stage::Ready(binding) = proof.stage else {
            return false;
        };
        if !self.boxed_viewer_current(proof) {
            return false;
        }
        proof.stage = Stage::Publishing(binding);
        true
    }

    pub fn finish_boxed_viewer_publication(
        &mut self,
        proof: &mut BoxedViewerProof,
        client_pid: f64,
    ) -> bool {
        let Stage::Publishing(binding) = proof.stage else {
            return false;
        };
        if !self.boxed_viewer_current(proof) {
            return false;
        }
        proof.stage = Stage::Finished;
        if checked_pid(client_pid) != Some(binding.client) {
            return false;
        }
        self.viewer_attached();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (SessionTerminal, PaneOperation) {
        let mut terminal = SessionTerminal::new(PanePlacement::Docker, false, true, false);
        let permit = terminal.begin_lifecycle().unwrap();
        (terminal, permit)
    }

    fn attached(terminal: &mut SessionTerminal, permit: &PaneOperation) -> BoxedViewerProof {
        let mut proof = terminal.begin_boxed_viewer_proof(permit, false).unwrap();
        assert_eq!(
            terminal.select_boxed_viewer_pane(&mut proof, Liveness::Live(42)),
            Some(BoxedViewerAction::Attach)
        );
        assert!(!terminal.claim_boxed_viewer_attachment(&mut proof, 41.));
        assert!(terminal.claim_boxed_viewer_attachment(&mut proof, 42.));
        assert!(!terminal.claim_boxed_viewer_attachment(&mut proof, 42.));
        assert!(terminal.acknowledge_boxed_viewer_client(&mut proof, 87.));
        assert!(proof.awaits_census());
        proof
    }

    #[test]
    fn requires_the_original_client_both_reads_and_one_publication() {
        let (mut terminal, permit) = fixture();
        let mut proof = attached(&mut terminal, &permit);
        assert!(terminal.observe_boxed_viewer(&mut proof, Some(42.), 87.));
        assert!(!terminal.claim_boxed_viewer_publication(&mut proof));
        assert!(terminal.observe_boxed_viewer(&mut proof, Some(42.), 87.));
        assert!(!terminal.finish_boxed_viewer_publication(&mut proof, 87.));
        assert!(terminal.claim_boxed_viewer_publication(&mut proof));
        assert!(!terminal.claim_boxed_viewer_publication(&mut proof));
        assert!(terminal.input_held());
        assert!(terminal.finish_boxed_viewer_publication(&mut proof, 87.));
        assert!(!terminal.finish_boxed_viewer_publication(&mut proof, 87.));
        assert!(!terminal.input_held());
    }

    #[test]
    fn a_missing_pane_or_different_client_closes_the_attempt() {
        let (mut terminal, permit) = fixture();
        for (pane, client) in [(None, 87.), (Some(41.), 87.), (Some(42.), 88.)] {
            let mut proof = attached(&mut terminal, &permit);
            assert!(terminal.observe_boxed_viewer(&mut proof, Some(42.), 87.));
            assert!(!terminal.observe_boxed_viewer(&mut proof, pane, client));
            assert!(!terminal.observe_boxed_viewer(&mut proof, Some(42.), 87.));
            assert!(!terminal.claim_boxed_viewer_publication(&mut proof));
        }
        assert!(terminal.input_held());
    }

    #[test]
    fn another_lifecycle_or_client_cannot_publish_the_proof() {
        let (mut terminal, permit) = fixture();
        let (mut foreign, _) = fixture();
        let mut proof = attached(&mut terminal, &permit);
        assert!(!foreign.observe_boxed_viewer(&mut proof, Some(42.), 87.));
        assert!(terminal.observe_boxed_viewer(&mut proof, Some(42.), 87.));
        assert!(terminal.observe_boxed_viewer(&mut proof, Some(42.), 87.));
        assert!(terminal.claim_boxed_viewer_publication(&mut proof));
        assert!(!foreign.finish_boxed_viewer_publication(&mut proof, 87.));
        assert!(!terminal.finish_boxed_viewer_publication(&mut proof, 88.));
        assert!(!terminal.finish_boxed_viewer_publication(&mut proof, 87.));
        let mut stale = attached(&mut terminal, &permit);
        assert!(terminal.begin_lifecycle().is_some());
        assert!(!terminal.observe_boxed_viewer(&mut stale, Some(42.), 87.));
        assert!(terminal.input_held());
    }

    #[test]
    fn respawn_requires_an_ended_pane_and_binds_the_returned_pid() {
        let (mut terminal, permit) = fixture();
        for pane in [Liveness::Unreadable, Liveness::Missing] {
            let mut proof = terminal.begin_boxed_viewer_proof(&permit, true).unwrap();
            assert!(
                terminal
                    .select_boxed_viewer_pane(&mut proof, pane)
                    .is_none()
            );
            assert!(
                terminal
                    .select_boxed_viewer_pane(&mut proof, Liveness::Dead)
                    .is_none()
            );
        }
        let mut retained = terminal.begin_boxed_viewer_proof(&permit, false).unwrap();
        assert!(
            terminal
                .select_boxed_viewer_pane(&mut retained, Liveness::Dead)
                .is_none()
        );
        let mut proof = terminal.begin_boxed_viewer_proof(&permit, true).unwrap();
        assert_eq!(
            terminal.select_boxed_viewer_pane(&mut proof, Liveness::Dead),
            Some(BoxedViewerAction::RespawnEnded)
        );
        assert!(!terminal.claim_boxed_viewer_attachment(&mut proof, 42.));
        assert!(terminal.acknowledge_boxed_viewer_respawn(&mut proof, Some(43.)));
        assert!(!terminal.acknowledge_boxed_viewer_respawn(&mut proof, Some(44.)));
        assert!(!terminal.claim_boxed_viewer_attachment(&mut proof, 42.));
        assert!(terminal.claim_boxed_viewer_attachment(&mut proof, 43.));
    }
}
