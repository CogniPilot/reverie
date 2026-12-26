//! Terminal API contracts shared by the Office and its clients.
use crate::{digest, js_json};
pub use reverie_core::session_terminal::provider::ProviderHoldKind;
use reverie_core::session_terminal::provider::{Claim, Decision, HeldReason, NotRunning, Presence};
use reverie_core::session_terminal::sizing::Dimensions;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;

pub mod browser;
pub mod receipt_query;

pub const INVENTORY_PATH: &str = "/api/mux-sessions";
pub const RECONCILE_PATH: &str = "/api/mux-sessions/reconcile";
pub const STATS_START_PATH: &str = "/api/mux-sessions/stats/start";
pub const STATS_STOP_PATH: &str = "/api/mux-sessions/stats/stop";
pub const SHELL_SUFFIX: &str = "/shell";
pub const SHELL_RECOVER_SUFFIX: &str = "/shell/recover";
pub const METADATA_STATUS_PATH: &str = "/api/mux/metadata/status";
pub const SESSION_PREFIX: &str = "/api/sessions/";
pub const SNAPSHOT_SUFFIX: &str = "/terminal";
pub const STREAM_SUFFIX: &str = "/terminal/stream";
pub const WAIT_OUTPUT_SUFFIX: &str = "/wait-output";
pub const WAIT_SIGNAL_SUFFIX: &str = "/wait";
pub const WAIT_MIN_MS: u32 = 1_000;
pub const WAIT_HARD_MAX_MS: u32 = 3_600_000;
pub const WAIT_SUBMIT_GRACE_SECONDS: u64 = 90;
pub const MAX_OUTPUT_MATCH_UNITS: usize = 200;
pub const PROVIDER_HOLD_SUFFIX: &str = "/provider-hold";
pub const RESIZE_SUFFIX: &str = "/resize";
pub const INPUT_SUFFIX: &str = "/input";
pub const INPUT_RECEIPT_SUFFIX: &str = "/input-receipt";
pub const INPUT_HOLD_SUFFIX: &str = "/input-hold";
pub const MAX_INPUT_UNITS: usize = 64 * 1024;
pub const MAX_INPUT_SEQUENCE: u64 = 9_007_199_254_740_991;
pub const STREAM_TYPE: &str = "text/event-stream";
pub const READY_EVENT: &str = "ready";
pub const OUTPUT_EVENT: &str = "output";

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ShellRecovery {
    Recovered,
    AlreadyRegistered,
}

/// An acknowledged local launch stores only the pane and generation digests.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderHookBinding {
    pane: String,
    generation: String,
}

impl ProviderHookBinding {
    pub fn new(pane: String, generation: String) -> Option<Self> {
        (is_digest(&pane) && is_digest(&generation)).then_some(Self { pane, generation })
    }

    pub fn from_observation(pane: &[u8; 32], generation: &str) -> Self {
        Self {
            pane: digest::hex(pane),
            generation: digest::hex(&Sha256::digest(generation).into()),
        }
    }

    pub fn pane(&self) -> &str {
        &self.pane
    }

    pub fn generation(&self) -> &str {
        &self.generation
    }
}

#[derive(Deserialize, Serialize)]
pub struct Output<T> {
    pub data: T,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalOutputWait {
    pub session_id: String,
    pub wait: TerminalOutputWaitResult,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalOutputWaitResult {
    #[serde(rename = "match")]
    pub literal: String,
    pub matched: bool,
    pub snippet: Option<String>,
    pub timed_out: bool,
    pub immediate: bool,
    pub ended: bool,
    pub aborted: bool,
    pub waited_ms: u64,
    pub timeout_ms: u32,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSignalWait {
    pub session_id: String,
    pub wait: TerminalSignalWaitResult,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSignalWaitResult {
    pub signal: Option<String>,
    pub until: Vec<String>,
    pub timed_out: bool,
    pub immediate: bool,
    pub ended: bool,
    pub aborted: bool,
    pub waited_ms: u64,
    pub timeout_ms: u32,
}

pub fn valid_input_tag(client: &str, seq: u64) -> bool {
    (1..=128).contains(&client.len())
        && client.bytes().all(|byte| byte.is_ascii_graphic())
        && seq <= MAX_INPUT_SEQUENCE
}

pub fn valid_input_fingerprint(value: &str) -> bool {
    is_digest(value)
}

fn is_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn valid_input_operation_id(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseTerminalInput {
    pub operation_id: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum InputHoldState {
    Clear,
    InFlight,
    Held,
    Released,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalInputHold {
    pub state: InputHoldState,
    pub operation_id: Option<String>,
}

pub fn terminal_receipt_subject(
    pane: Option<[u8; 32]>,
    owner: Option<&[u16]>,
    mode: Option<&[u16]>,
) -> String {
    let mut digest = Sha256::new();
    digest.update([u8::from(pane.is_some())]);
    if let Some(pane) = pane {
        digest.update(pane);
    }
    for attribute in [owner, mode] {
        digest.update([u8::from(attribute.is_some())]);
        let units = attribute.unwrap_or_default();
        digest.update((units.len() as u64).to_be_bytes());
        for unit in units {
            digest.update(unit.to_le_bytes());
        }
    }
    digest::hex(&digest.finalize().into())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalInputRequest {
    pub input: Box<serde_json::value::RawValue>,
    pub client_id: String,
    pub seq: u64,
    pub use_mux: Option<bool>,
    pub if_idle: Option<bool>,
    pub wait: Option<serde_json::Value>,
    pub wait_timeout: Option<u64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalInputReceipt<'a> {
    pub version: u8,
    pub client_id: &'a str,
    pub seq: u64,
    pub fingerprint: &'a str,
    pub state: &'static str,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResizeRequest {
    pub cols: u32,
    pub rows: u32,
    #[serde(default, skip_serializing_if = "ResizeViewport::is_unspecified")]
    pub viewport_type: ResizeViewport,
    #[serde(default)]
    pub force: bool,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ResizeViewport {
    #[serde(skip)]
    #[default]
    Unspecified,
    Desktop,
    Mobile,
    Tablet,
}

impl ResizeViewport {
    fn is_unspecified(&self) -> bool {
        matches!(self, Self::Unspecified)
    }
}

impl ResizeRequest {
    pub fn dimensions(&self) -> Option<Dimensions> {
        ((1..=500).contains(&self.cols) && (1..=200).contains(&self.rows)).then_some(Dimensions {
            cols: self.cols,
            rows: self.rows,
        })
    }
}

#[derive(Deserialize, Serialize)]
pub struct ResizeResponse {
    pub cols: u32,
    pub rows: u32,
}

impl From<Dimensions> for ResizeResponse {
    fn from(value: Dimensions) -> Self {
        Self {
            cols: value.cols,
            rows: value.rows,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderObservation {
    Auto,
    Running,
    NotRunning,
}

impl From<ProviderObservation> for Claim {
    fn from(value: ProviderObservation) -> Self {
        match value {
            ProviderObservation::Auto => Self::Auto,
            ProviderObservation::Running => Self::Running,
            ProviderObservation::NotRunning => Self::Withdraw,
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderReconcileRequest {
    pub observation: ProviderObservation,
}

#[derive(Serialize)]
pub struct ProviderDecisionView {
    pub outcome: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
}

impl From<Decision> for ProviderDecisionView {
    fn from(result: Decision) -> Self {
        let (outcome, source, evidence, reason) = match result {
            Decision::NotHeld => ("not-held", None, None, None),
            Decision::Confirmed(presence) => {
                let (source, evidence) = provider_presence_labels(presence);
                ("confirmed", Some(source), Some(evidence), None)
            }
            Decision::NotRunning(reason) => ("not-running", None, Some(not_running(reason)), None),
            Decision::Held(reason) => ("held", None, None, Some(held_reason(reason))),
        };
        Self {
            outcome,
            source,
            evidence,
            reason,
        }
    }
}

pub fn provider_presence_labels(presence: Presence) -> (&'static str, &'static str) {
    match presence {
        Presence::Composer => ("screen", "composer"),
        Presence::WorkingLine => ("screen", "working-line"),
        Presence::OwnerAttested => ("owner", "owner-attested"),
        Presence::EngineView => ("engine-view", "engine-view"),
    }
}

fn not_running(reason: NotRunning) -> &'static str {
    match reason {
        NotRunning::PaneExited => "pane-exited",
        NotRunning::OwnerAttested => "owner-attested",
    }
}

fn held_reason(reason: HeldReason) -> &'static str {
    match reason {
        HeldReason::NoTerminal => "no-terminal",
        HeldReason::LifecycleInProgress => "lifecycle-in-progress",
        HeldReason::PaneUnreadable => "pane-unreadable",
        HeldReason::PaneChanged => "pane-changed",
        HeldReason::ViewerPaneExited => "viewer-pane-exited",
        HeldReason::ProviderNotVisible => "provider-not-visible",
    }
}

/// The browser's original input fingerprint uses ECMAScript string encoding and field order.
pub fn input_fingerprint(
    input: &[u16],
    raw_input: Option<&[u16]>,
    use_mux: Option<bool>,
    if_idle: bool,
    agent_input: bool,
) -> String {
    let transport = match use_mux {
        None => "default",
        Some(true) => "mux",
        Some(false) => "raw",
    };
    let mut bytes = String::from(r#"{"input":"#);
    js_json::quote(&mut bytes, input);
    bytes.push_str(r#","rawInput":"#);
    js_json::quote(&mut bytes, raw_input.unwrap_or(input));
    let _ = write!(
        bytes,
        r#","useMux":"{transport}","ifIdle":{if_idle},"agentInput":{agent_input}}}"#
    );
    digest::hex(&Sha256::digest(bytes).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprints_match_the_browser_for_controls_unicode_and_raw_overrides() {
        let original = [u16::from(b'q'), 0, 0xd800, 0xd83d, 0xde80, 13];
        assert_eq!(
            input_fingerprint(&original, None, None, false, false),
            "4af64d9878661fdb7c3dd390bd6e4a0e68fd4e376c9398c8f0c9fd81f5fae1a4",
        );
        let input: Vec<_> = "\"cmd\\tag\"\r".encode_utf16().collect();
        let raw: Vec<_> = "cmd\u{2028}\n".encode_utf16().collect();
        assert_eq!(
            input_fingerprint(&input, Some(&raw), Some(false), true, true),
            "a52c5f6d565256353c348048a68b1a21c79413fbb36b1147b45cb049fd430e3a",
        );
        assert_eq!(
            input_fingerprint(&[116, 101, 120, 116], None, Some(true), false, true),
            "d44e53d3b7244d52317443182673692531a0d6bade74a23cc7f4c33728f3d67e",
        );
    }
}
