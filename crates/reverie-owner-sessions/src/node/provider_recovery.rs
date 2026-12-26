use napi::bindgen_prelude::{Either, Utf16String};
use napi_derive::napi;
use reverie_contracts::{
    terminal_api::{ProviderDecisionView, ProviderHoldKind, provider_presence_labels},
    tmux_panes::Liveness,
};
use reverie_core::session_terminal::provider::{
    Check, Claim, Decision, Presence, Reading, ScreenEvidence, Step,
};

#[napi]
pub struct OfficeProviderCheck {
    pub(super) check: Check,
}

#[napi(object)]
pub struct OfficeProviderDecision {
    pub outcome: String,
    pub source: Option<String>,
    pub evidence: Option<String>,
    pub reason: Option<String>,
}

pub(super) fn claim(label: &str) -> napi::Result<Claim> {
    match label {
        "auto" => Ok(Claim::Auto),
        "running" => Ok(Claim::Running),
        "not-running" => Ok(Claim::Withdraw),
        _ => Err(napi::Error::from_reason("Invalid provider observation")),
    }
}

pub(super) fn hold_kind(label: Option<&str>) -> napi::Result<Option<ProviderHoldKind>> {
    match label {
        None => Ok(None),
        Some(label) => ProviderHoldKind::from_name(label)
            .map(Some)
            .ok_or_else(|| napi::Error::from_reason("Invalid provider hold kind")),
    }
}

pub(super) fn hold_label(kind: ProviderHoldKind) -> String {
    kind.name().into()
}

#[napi(object)]
pub struct OfficeProviderPane {
    pub state: String,
    pub pid: Option<f64>,
}

impl From<OfficeProviderPane> for Liveness {
    fn from(pane: OfficeProviderPane) -> Self {
        match pane.state.as_str() {
            "live" => Self::Live(
                pane.pid
                    .filter(|pid| pid.fract() == 0.0 && (1.0..=f64::from(i32::MAX)).contains(pid))
                    .map_or(0, |pid| pid as i32),
            ),
            "dead" => Self::Dead,
            "missing" => Self::Missing,
            "ambiguous" => Self::Ambiguous,
            _ => Self::Unreadable,
        }
    }
}

#[napi(object)]
pub struct OfficeProviderReading {
    pub before: OfficeProviderPane,
    pub after: OfficeProviderPane,
    pub screen: String,
}

impl From<OfficeProviderReading> for Reading {
    fn from(observation: OfficeProviderReading) -> Self {
        Self {
            before: observation.before.into(),
            after: observation.after.into(),
            screen: match observation.screen.as_str() {
                "working-line" => ScreenEvidence::WorkingLine,
                "composer" => ScreenEvidence::Composer,
                _ => ScreenEvidence::None,
            },
        }
    }
}

pub(super) fn presence_source(presence: Presence) -> &'static str {
    provider_presence_labels(presence).0
}

impl From<Decision> for OfficeProviderDecision {
    fn from(result: Decision) -> Self {
        let ProviderDecisionView {
            outcome,
            source,
            evidence,
            reason,
        } = result.into();
        Self {
            outcome: outcome.into(),
            source: source.map(Into::into),
            evidence: evidence.map(Into::into),
            reason: reason.map(Into::into),
        }
    }
}

pub(super) fn step(value: Step) -> Either<OfficeProviderDecision, OfficeProviderCheck> {
    match value {
        Step::Done(decision) => Either::A(decision.into()),
        Step::Read(check) => Either::B(OfficeProviderCheck { check }),
    }
}

#[napi]
pub fn office_provider_screen_evidence(
    text: Utf16String,
    mark: Option<Utf16String>,
    working: bool,
) -> String {
    let evidence = reverie_core::session_terminal::provider::screen_evidence(
        &text,
        mark.as_deref().unwrap_or_default(),
        working,
    );
    match evidence {
        ScreenEvidence::Composer => "composer",
        ScreenEvidence::WorkingLine => "working-line",
        ScreenEvidence::None => "none",
    }
    .into()
}
