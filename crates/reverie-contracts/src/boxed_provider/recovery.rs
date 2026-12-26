//! Evidence from the worker at each stage of boxed provider recovery.
use super::{DecisionSelection, HookMode, Hooks, Pane};
use serde::{Deserialize, Serialize};

const STOP_PURPOSE: &str = "reverie-boxed-recovery-stop-v1";
const START_PURPOSE: &str = "reverie-boxed-recovery-start-v1";
const RELEASE_PURPOSE: &str = "reverie-boxed-recovery-release-v1";
const READY_PURPOSE: &str = "reverie-boxed-recovery-ready-v1";

/// The original live pane and selected decision, retained for reconciliation
/// after the pane has died and the Office cannot observe it as live again.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(try_from = "OriginalDecisionWire", into = "OriginalDecisionWire")]
pub struct OriginalDecision(OriginalDecisionWire);

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct OriginalDecisionWire {
    pane: String,
    selection: DecisionSelection,
}

impl OriginalDecision {
    pub fn new(pane: &Pane, selection: DecisionSelection) -> Option<Self> {
        let Hooks::Generation(generation) = &pane.hooks else {
            return None;
        };
        Self::try_from(OriginalDecisionWire {
            pane: serde_json::json!({
                "paneId": pane.id, "panePid": pane.pid, "paneStartTicks": pane.start_ticks,
                "hooks": {"kind": "generation", "generation": generation.as_str()},
            })
            .to_string(),
            selection,
        })
        .ok()
    }

    pub fn pane(&self) -> Option<Pane> {
        Pane::decode(&self.0.pane, HookMode::Generation)
    }

    pub fn pane_wire(&self) -> &str {
        &self.0.pane
    }

    pub fn selection(&self) -> DecisionSelection {
        self.0.selection
    }
}

impl TryFrom<OriginalDecisionWire> for OriginalDecision {
    type Error = &'static str;

    fn try_from(wire: OriginalDecisionWire) -> Result<Self, Self::Error> {
        Pane::decode(&wire.pane, HookMode::Generation).ok_or("Invalid recovery pane")?;
        Ok(Self(wire))
    }
}

impl From<OriginalDecision> for OriginalDecisionWire {
    fn from(decision: OriginalDecision) -> Self {
        decision.0
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RecoveryStop {
    SignalAccepted,
    Stopped,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RecoveryStart {
    SpawnIssued,
    FreshProvider,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RecoveryRelease {
    Cleaned,
}

/// A live decision selected on a worker that implements the entire recovery protocol.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecoveryReady(DecisionSelection);

impl RecoveryReady {
    pub fn new(selection: DecisionSelection) -> Self {
        Self(selection)
    }

    pub fn selection(self) -> DecisionSelection {
        self.0
    }

    pub fn encode(self) -> serde_json::Result<String> {
        encode(READY_PURPOSE, self.0)
    }

    pub fn decode(wire: &str) -> Option<Self> {
        decode(READY_PURPOSE, wire).map(Self)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Report<'a, T> {
    purpose: &'a str,
    outcome: T,
}

impl RecoveryStop {
    pub fn encode(self) -> serde_json::Result<String> {
        encode(STOP_PURPOSE, self)
    }

    pub fn decode(wire: &str) -> Option<Self> {
        decode(STOP_PURPOSE, wire)
    }
}

impl RecoveryStart {
    pub fn encode(self) -> serde_json::Result<String> {
        encode(START_PURPOSE, self)
    }

    pub fn decode(wire: &str) -> Option<Self> {
        decode(START_PURPOSE, wire)
    }
}

impl RecoveryRelease {
    pub fn encode(self) -> serde_json::Result<String> {
        encode(RELEASE_PURPOSE, self)
    }

    pub fn decode(wire: &str) -> Option<Self> {
        decode(RELEASE_PURPOSE, wire)
    }
}

fn encode<T: Serialize>(purpose: &str, outcome: T) -> serde_json::Result<String> {
    serde_json::to_string(&Report { purpose, outcome })
}

fn decode<'a, T: Deserialize<'a>>(purpose: &str, wire: &'a str) -> Option<T> {
    if wire.len() > super::BOUND {
        return None;
    }
    let report: Report<'_, T> = serde_json::from_str(wire).ok()?;
    (report.purpose == purpose).then_some(report.outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_legacy_widget_report_cannot_authorize_recovery() {
        let selection = DecisionSelection::Copy;
        let legacy = DecisionSelection::encode(Some(selection)).unwrap();
        assert!(RecoveryReady::decode(&legacy).is_none());

        let ready = RecoveryReady::new(selection).encode().unwrap();
        assert!(DecisionSelection::decode(&ready).is_none());
        assert_eq!(
            RecoveryReady::decode(&ready).map(RecoveryReady::selection),
            Some(selection)
        );
        for wrong in [
            ready.replace("ready-v1", "ready-v2"),
            ready.replace("\"copy\"", "null"),
            ready.replace("\"copy\"", "\"unknown\""),
        ] {
            assert!(RecoveryReady::decode(&wrong).is_none());
        }
    }

    #[test]
    fn signal_acceptance_has_distinct_wire_evidence_from_a_proven_stop() {
        let signal = RecoveryStop::SignalAccepted.encode().unwrap();
        let stopped = RecoveryStop::Stopped.encode().unwrap();
        assert_ne!(signal, stopped);
        assert_eq!(
            RecoveryStop::decode(&signal),
            Some(RecoveryStop::SignalAccepted)
        );
        assert_eq!(RecoveryStop::decode(&stopped), Some(RecoveryStop::Stopped));
        assert_eq!(
            RecoveryStop::decode(&stopped.replace("stop-v1", "stop-v2")),
            None
        );
        assert_eq!(
            RecoveryStop::decode(&stopped.replace("stopped", "absent")),
            None
        );
    }

    #[test]
    fn only_the_cleanup_report_confirms_release() {
        let cleanup = RecoveryRelease::Cleaned.encode().unwrap();
        assert_eq!(
            RecoveryRelease::decode(&cleanup),
            Some(RecoveryRelease::Cleaned)
        );
        let started = RecoveryStart::FreshProvider.encode().unwrap();
        assert!(RecoveryRelease::decode(&started).is_none());
        assert!(RecoveryRelease::decode(&cleanup.replace("cleaned", "issued")).is_none());
    }
}
