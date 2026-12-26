//! Process statistics of Office panes: the lane's first tenant.
use reverie_core::{revision::JS_SAFE_MAX, terminal_reconcile::local_name_fragment};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// The most panes one request names and the most rows one answer or event carries. A full
/// frame of the longest rows stays under the frame limit (see the tests).
pub const MAX_PANES: usize = 256;

/// An Office tmux session name: `reverie-` and a lowercase hexadecimal fragment.
#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct MuxName(String);

impl MuxName {
    pub const MAX_BYTES: usize = 64;

    pub fn parse(name: &str) -> Option<Self> {
        (name.len() <= Self::MAX_BYTES && local_name_fragment(name).is_some())
            .then(|| Self(name.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for MuxName {
    type Error = &'static str;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        Self::parse(&name).ok_or("Office tmux session name")
    }
}

impl From<MuxName> for String {
    fn from(name: MuxName) -> Self {
        name.0
    }
}

/// A pane's process id as tmux reports it. Never the idle task or init.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(try_from = "i32", into = "i32")]
pub struct PanePid(i32);

impl PanePid {
    pub fn try_new(pid: i32) -> Option<Self> {
        (pid >= 2).then_some(Self(pid))
    }

    pub fn get(self) -> i32 {
        self.0
    }
}

impl TryFrom<i32> for PanePid {
    type Error = &'static str;

    fn try_from(pid: i32) -> Result<Self, Self::Error> {
        Self::try_new(pid).ok_or("pane process id")
    }
}

impl From<PanePid> for i32 {
    fn from(pid: PanePid) -> Self {
        pid.0
    }
}

/// The pane a console registration names. Statistics are reported for it only while the
/// live socket shows this name with this process id.
#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pane {
    pub mux_name: MuxName,
    pub pid: PanePid,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(try_from = "Vec<Pane>", into = "Vec<Pane>")]
pub struct Panes(Vec<Pane>);

impl Panes {
    pub fn try_new(panes: Vec<Pane>) -> Option<Self> {
        (panes.len() <= MAX_PANES).then_some(Self(panes))
    }

    pub fn as_slice(&self) -> &[Pane] {
        &self.0
    }
}

impl TryFrom<Vec<Pane>> for Panes {
    type Error = &'static str;

    fn try_from(panes: Vec<Pane>) -> Result<Self, Self::Error> {
        Self::try_new(panes).ok_or("too many panes")
    }
}

impl From<Panes> for Vec<Pane> {
    fn from(panes: Panes) -> Self {
        panes.0
    }
}

/// How often the sampler runs.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(try_from = "u32", into = "u32")]
pub struct Interval(u32);

impl Interval {
    pub const MIN_MS: u32 = 500;
    pub const MAX_MS: u32 = 60_000;

    pub fn from_millis(milliseconds: u32) -> Option<Self> {
        (Self::MIN_MS..=Self::MAX_MS)
            .contains(&milliseconds)
            .then_some(Self(milliseconds))
    }

    pub fn duration(self) -> Duration {
        Duration::from_millis(u64::from(self.0))
    }
}

impl TryFrom<u32> for Interval {
    type Error = &'static str;

    fn try_from(milliseconds: u32) -> Result<Self, Self::Error> {
        Self::from_millis(milliseconds).ok_or("statistics interval")
    }
}

impl From<Interval> for u32 {
    fn from(interval: Interval) -> Self {
        interval.0
    }
}

/// One pane's usage, with the field names the browser already reads.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(try_from = "RowWire", into = "RowWire")]
pub struct Row {
    pane: Pane,
    memory_mb: f64,
    cpu_percent: f64,
    child_count: u32,
    updated_at: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RowWire {
    mux_name: MuxName,
    pid: PanePid,
    #[serde(rename = "memoryMB")]
    memory_mb: f64,
    cpu_percent: f64,
    child_count: u32,
    updated_at: u64,
}

impl Row {
    /// Usage is finite and not negative; the sample time is JavaScript-safe milliseconds.
    pub fn try_new(
        pane: Pane,
        memory_mb: f64,
        cpu_percent: f64,
        child_count: u32,
        updated_at: u64,
    ) -> Option<Self> {
        let measured = |value: f64| value.is_finite() && value >= 0.0;
        (measured(memory_mb) && measured(cpu_percent) && updated_at <= JS_SAFE_MAX).then_some(
            Self {
                pane,
                memory_mb,
                cpu_percent,
                child_count,
                updated_at,
            },
        )
    }

    pub fn pane(&self) -> &Pane {
        &self.pane
    }

    pub fn memory_mb(&self) -> f64 {
        self.memory_mb
    }

    pub fn cpu_percent(&self) -> f64 {
        self.cpu_percent
    }

    pub fn child_count(&self) -> u32 {
        self.child_count
    }

    pub fn updated_at(&self) -> u64 {
        self.updated_at
    }
}

impl TryFrom<RowWire> for Row {
    type Error = &'static str;

    fn try_from(wire: RowWire) -> Result<Self, Self::Error> {
        let pane = Pane {
            mux_name: wire.mux_name,
            pid: wire.pid,
        };
        Self::try_new(
            pane,
            wire.memory_mb,
            wire.cpu_percent,
            wire.child_count,
            wire.updated_at,
        )
        .ok_or("pane statistics")
    }
}

impl From<Row> for RowWire {
    fn from(row: Row) -> Self {
        Self {
            mux_name: row.pane.mux_name,
            pid: row.pane.pid,
            memory_mb: row.memory_mb,
            cpu_percent: row.cpu_percent,
            child_count: row.child_count,
            updated_at: row.updated_at,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(try_from = "Vec<Row>", into = "Vec<Row>")]
pub struct Rows(Vec<Row>);

impl Rows {
    /// The first [`MAX_PANES`] rows. A socket with more live panes than one frame carries
    /// reports the rest without statistics instead of failing the whole sample.
    pub fn bounded(rows: impl IntoIterator<Item = Row>) -> Self {
        Self(rows.into_iter().take(MAX_PANES).collect())
    }

    pub fn as_slice(&self) -> &[Row] {
        &self.0
    }
}

impl TryFrom<Vec<Row>> for Rows {
    type Error = &'static str;

    fn try_from(rows: Vec<Row>) -> Result<Self, Self::Error> {
        (rows.len() <= MAX_PANES)
            .then_some(Self(rows))
            .ok_or("too many pane statistics")
    }
}

impl From<Rows> for Vec<Row> {
    fn from(rows: Rows) -> Self {
        rows.0
    }
}
