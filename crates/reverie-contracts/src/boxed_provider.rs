//! Bounded observations of a boxed provider. The engine owns process custody.
mod activity;
mod command;
mod decision;
mod exit;
mod goals;
mod incarnation;
mod recovery;
mod work;

use crate::js_json::{self, Object, Value};
pub use activity::PlanActivity;
pub use command::{ENVIRONMENT, Namespace, PROBE_LABEL, PROGRAM, Probe, ProbeMode, TMUX};
pub use decision::DecisionSelection;
pub use exit::{EXIT_LINE_UNITS, EXIT_LINES, Exit, exit_lines, redact_output};
pub use goals::{GoalObservation, IdleEvidence};
pub use incarnation::Incarnation;
pub use recovery::{OriginalDecision, RecoveryReady, RecoveryRelease, RecoveryStart, RecoveryStop};
use reverie_core::provider_hooks::Generation;
use serde::Deserialize;
pub use work::OtherWork;

pub const NO_TOOLS: &str = "NO-TOOLS\n";
const ABSENT: &str = "ABSENT\n";
const BOUND: usize = 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidObservation;

#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MountedHome {
    #[serde(rename = "type")]
    kind: String,
    source: String,
    destination: String,
    read_write: bool,
}

impl MountedHome {
    pub fn valid(&self) -> bool {
        matches!(self.kind.as_str(), "bind" | "volume")
            && self.destination == "/home/agent"
            && self.read_write
            && self.source.starts_with('/')
            && self.source.len() <= 4096
            && !self.source.contains(['\0', '\r', '\n'])
            && !self.source.split('/').any(|part| part == "..")
    }

    pub fn matches(&self, kind: &str, source: &str, destination: &str, read_write: bool) -> bool {
        self.kind == kind
            && self.source == source
            && self.destination == destination
            && self.read_write == read_write
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum HookMode {
    None,
    Generation,
}

impl HookMode {
    pub fn parse(value: &str) -> Result<Self, InvalidObservation> {
        match value {
            "none" => Ok(Self::None),
            "generation" => Ok(Self::Generation),
            _ => Err(InvalidObservation),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Generation => "generation",
        }
    }
}

#[derive(Eq, PartialEq)]
pub enum Hooks {
    None,
    Generation(Generation),
}

#[derive(Eq, PartialEq)]
pub struct Pane {
    pub id: String,
    pub pid: i32,
    pub start_ticks: String,
    pub hooks: Hooks,
}

impl Pane {
    fn decode(text: &str, expected: HookMode) -> Option<Self> {
        let data = object(text, BOUND, 2)?;
        if data.len() != 4 {
            return None;
        }
        let id = string(&data, "paneId")?;
        let number = id.strip_prefix('%')?;
        if !(1..=10).contains(&number.len()) || !digits(number) {
            return None;
        }
        let pid = integer(data.get("panePid")?, 1, i32::MAX)? as i32;
        let start_ticks = string(&data, "paneStartTicks")?;
        if !(1..=20).contains(&start_ticks.len())
            || start_ticks.starts_with('0')
            || !digits(&start_ticks)
        {
            return None;
        }
        let Value::Object(hooks) = data.get("hooks")? else {
            return None;
        };
        Some(Self {
            id,
            pid,
            start_ticks,
            hooks: decode_hooks(hooks, expected)?,
        })
    }
}

fn decode_hooks(wire: &Object, expected: HookMode) -> Option<Hooks> {
    match (expected, wire.len(), string(wire, "kind")?.as_str()) {
        (HookMode::None, 1, "none") => Some(Hooks::None),
        (HookMode::Generation, 2, "generation") => {
            Generation::parse(string(wire, "generation")?).map(Hooks::Generation)
        }
        _ => None,
    }
}

pub enum Observation {
    NoTools,
    Absent,
    Exited(Exit),
    Live(Pane),
}

impl Observation {
    pub fn decode(text: &str, expected: HookMode) -> Result<Self, InvalidObservation> {
        match text {
            NO_TOOLS => Ok(Self::NoTools),
            ABSENT => Ok(Self::Absent),
            _ => match Exit::decode(text)? {
                Some(exit) => Ok(Self::Exited(exit)),
                None => Pane::decode(text, expected)
                    .map(Self::Live)
                    .ok_or(InvalidObservation),
            },
        }
    }

    /// Require the same pane, process incarnation and generation on both reads.
    /// Absence and a retained dead pane both demonstrate no live provider.
    pub fn same_presence(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Live(left), Self::Live(right)) => left == right,
            (Self::Exited(_) | Self::Absent, Self::Exited(_) | Self::Absent) => true,
            _ => false,
        }
    }
}

fn object(text: &str, bound: usize, depth: usize) -> Option<Object> {
    if text.len() > bound {
        return None;
    }
    match js_json::parse(text, depth).ok()? {
        Value::Object(object) => Some(object),
        _ => None,
    }
}

fn string(object: &Object, key: &str) -> Option<String> {
    let Value::String(value) = object.get(key)? else {
        return None;
    };
    String::from_utf16(value).ok()
}

fn integer(value: &Value, min: i32, max: i32) -> Option<f64> {
    match value {
        Value::Number(value)
            if (f64::from(min)..=f64::from(max)).contains(value) && value.fract() == 0.0 =>
        {
            Some(*value)
        }
        _ => None,
    }
}

fn digits(text: &str) -> bool {
    text.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(test)]
mod tests;
