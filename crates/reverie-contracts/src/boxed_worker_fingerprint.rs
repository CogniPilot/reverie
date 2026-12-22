//! Retained Docker fingerprints. The ordered keys and digests are data only.
mod collation;
mod placement;

use crate::{
    boxed_runtime::driver_store_path,
    docker_worker_selection::digest_value,
    js_json::{self, Object, Value},
};
use icu_collator::CollatorBorrowed;
use std::collections::HashSet;

const HOME: &str = "/home/agent";
const MAX_MOUNTS: usize = 128;
const MAX_WIRE: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Invalid {
    Inspection,
    Binding,
    Home,
    Engine,
    DuplicateMount,
    VolumeIdentity,
    AttachmentOverlay,
    OomDisabled,
    OomUnknown,
}

impl Invalid {
    pub fn code(self) -> &'static str {
        match self {
            Self::Inspection => "DOCKER_CONTINUATION_INSPECTION_INVALID",
            Self::Binding => "DOCKER_CONTINUATION_CONTAINER_BINDING_CHANGED",
            Self::Home => "DOCKER_CONTINUATION_PRIVATE_HOME_REQUIRED",
            Self::Engine => "DOCKER_CONTINUATION_WORKER_ENGINE_ACCESS_DENIED",
            Self::DuplicateMount => "DOCKER_CONTINUATION_DUPLICATE_MOUNT_DESTINATION",
            Self::VolumeIdentity => "DOCKER_CONTINUATION_VOLUME_IDENTITY_UNKNOWN",
            Self::AttachmentOverlay => "DOCKER_CONTINUATION_ATTACHMENT_OVERLAY_INVALID",
            Self::OomDisabled => "DOCKER_CONTINUATION_OOM_DISABLED",
            Self::OomUnknown => "DOCKER_CONTINUATION_OOM_POLICY_UNKNOWN",
        }
    }
}

pub struct Subject<'a> {
    pub employee: &'a str,
    pub session: &'a str,
    pub deployment: &'a str,
    pub boxed: bool,
}

/// Host DNS keys Docker re-encodes from `null` to `[]` when its daemon restarts.
pub const HISTORICAL_DNS: [&str; 3] = ["Dns", "DnsOptions", "DnsSearch"];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Spelling {
    Observed,
    /// Matched once these `HISTORICAL_DNS` entries were spelled `null` again.
    HistoricalDns([bool; 3]),
}

impl Spelling {
    /// The host keys a caller sets back to `null` to restore the retained spelling.
    pub fn nulled(self) -> impl Iterator<Item = &'static str> {
        let fields = match self {
            Self::Observed => [false; 3],
            Self::HistoricalDns(fields) => fields,
        };
        HISTORICAL_DNS
            .into_iter()
            .zip(fields)
            .filter_map(|(key, nulled)| nulled.then_some(key))
    }
}

pub struct Inspection {
    row: Object,
    config: Object,
    mounts: Vec<Mount>,
}

impl Inspection {
    pub fn read(wire: &str) -> Result<Self, Invalid> {
        Self::read_with(wire, collation::office().ok_or(Invalid::Inspection)?)
    }

    fn read_with(wire: &str, collation: &CollatorBorrowed<'_>) -> Result<Self, Invalid> {
        if wire.len() > MAX_WIRE {
            return Err(Invalid::Inspection);
        }
        let Value::Object(row) =
            js_json::parse_unique(wire, 128).map_err(|_| Invalid::Inspection)?
        else {
            return Err(Invalid::Inspection);
        };
        let mut config = object(row.get("Config"))?.clone();
        config.remove_named("__proto__");
        if config.get("Cmd").is_none() {
            config.set("Cmd", Value::Null);
        }
        if let Some(Value::Object(labels)) = config.get_mut("Labels") {
            labels.remove_named("__proto__");
        }
        let mounts = read_mounts(row.get("Mounts"), collation)?;
        Ok(Self {
            row,
            config,
            mounts,
        })
    }

    pub fn storage(&self) -> Value {
        Value::Array(self.retained_mounts().map(Mount::storage).collect())
    }

    fn retained_mounts(&self) -> impl Iterator<Item = &Mount> {
        let gpu = self
            .config
            .get("Labels")
            .and_then(|labels| object(Some(labels)).ok())
            .and_then(|labels| units(labels.get("reverie.boxed.gpu")))
            .is_some_and(|text| text.len() == 64 && text.iter().all(|unit| lower_hex(*unit)));
        self.mounts.iter().filter(move |mount| mount.retained(gpu))
    }

    pub fn original(&self, subject: &Subject<'_>) -> Result<Value, Invalid> {
        let labels = object(self.config.get("Labels")).map_err(|_| Invalid::Binding)?;
        require_binding(labels, subject)?;
        let home = self.private_home()?;
        let host = self.host()?;
        self.with_host(subject, home, host)
    }

    pub fn matching(
        &self,
        subject: &Subject<'_>,
        expected: &Value,
    ) -> Result<Option<Spelling>, Invalid> {
        let observed = self.original(subject)?;
        let expected_digest = digest_value(expected);
        if digest_value(&observed) == expected_digest {
            return Ok(Some(Spelling::Observed));
        }
        let host = self.host()?;
        let empty = HISTORICAL_DNS
            .map(|key| matches!(host.get(key), Some(Value::Array(entries)) if entries.is_empty()));
        // Each non-empty subset of the empty keys, the single original `Dns` first.
        for mask in 1..8_u8 {
            let fields = [0, 1, 2].map(|bit| mask & (1 << bit) != 0);
            if fields
                .iter()
                .zip(empty)
                .any(|(nulled, empty)| *nulled && !empty)
            {
                continue;
            }
            let mut historical = host.clone();
            for key in Spelling::HistoricalDns(fields).nulled() {
                historical.set(key, Value::Null);
            }
            let historical = self.with_host(subject, self.private_home()?, historical)?;
            if digest_value(&historical) == expected_digest {
                return Ok(Some(Spelling::HistoricalDns(fields)));
            }
        }
        Ok(None)
    }

    fn private_home(&self) -> Result<&Mount, Invalid> {
        let home = self
            .mounts
            .iter()
            .find(|mount| equal(&mount.destination, HOME))
            .ok_or(Invalid::Home)?;
        let environment = array(self.config.get("Env"))?;
        let mut selected = environment
            .iter()
            .filter_map(|value| units(Some(value)))
            .filter(|value| value.iter().copied().take(5).eq("HOME=".encode_utf16()));
        if !home.read_write
            || home.kind == "tmpfs"
            || home.source.is_empty()
            || !selected
                .next()
                .is_some_and(|value| equal(value, "HOME=/home/agent"))
            || selected.next().is_some()
        {
            return Err(Invalid::Home);
        }
        Ok(home)
    }

    fn host(&self) -> Result<Object, Invalid> {
        let mut host = object(self.row.get("HostConfig"))?.clone();
        host.remove_named("__proto__");
        if host.get("Privileged") != Some(&Value::Bool(false))
            || self.mounts.iter().any(Mount::engine_access)
        {
            return Err(Invalid::Engine);
        }
        match host.get("OomKillDisable") {
            Some(Value::Bool(false) | Value::Null) => {
                host.set("OomKillDisable", Value::Bool(false))
            }
            Some(Value::Bool(true)) => return Err(Invalid::OomDisabled),
            _ => return Err(Invalid::OomUnknown),
        }
        Ok(host)
    }

    fn with_host(
        &self,
        subject: &Subject<'_>,
        home: &Mount,
        host: Object,
    ) -> Result<Value, Invalid> {
        let mounts = Value::Array(
            self.mounts
                .iter()
                .map(|mount| Value::Object(mount.raw.clone()))
                .collect(),
        );
        let mount_digest = digest_value(&mounts);
        let configuration = fields([
            ("config", Value::Object(self.config.clone())),
            ("host", Value::Object(host)),
            ("mounts", mounts),
        ]);
        Ok(fields([
            (
                "containerId",
                Value::String(bounded(self.row.get("Id"), 64)?.to_vec()),
            ),
            (
                "imageId",
                Value::String(bounded(self.row.get("Image"), 71)?.to_vec()),
            ),
            ("deployment", string(subject.deployment)),
            ("employeeId", string(subject.employee)),
            ("sessionId", string(subject.session)),
            ("home", home.home()),
            ("mountDigest", string(&mount_digest)),
            ("storageDigest", string(&digest_value(&self.storage()))),
            ("configurationDigest", string(&digest_value(&configuration))),
        ]))
    }
}

fn require_binding(labels: &Object, subject: &Subject<'_>) -> Result<(), Invalid> {
    let names = if subject.boxed {
        [
            "reverie.boxed.employee",
            "reverie.boxed.session",
            "reverie.boxed.instance",
        ]
    } else {
        ["reverie.employee", "reverie.session", "reverie.worker"]
    };
    if names
        .into_iter()
        .zip([subject.employee, subject.session, subject.deployment])
        .all(|(key, expected)| units(labels.get(key)).is_some_and(|units| equal(units, expected)))
    {
        Ok(())
    } else {
        Err(Invalid::Binding)
    }
}

struct Mount {
    raw: Object,
    kind: String,
    source: Vec<u16>,
    destination: Vec<u16>,
    read_write: bool,
}

impl Mount {
    fn read(value: &Value) -> Result<Self, Invalid> {
        let mut raw = object(Some(value))?.clone();
        raw.remove_named("__proto__");
        if raw.get("Source").is_none() {
            raw.set("Source", string(""));
        }
        let kind =
            String::from_utf16(bounded(raw.get("Type"), 6)?).map_err(|_| Invalid::Inspection)?;
        let destination = bounded(raw.get("Destination"), 4096)?.to_vec();
        let source = bounded(raw.get("Source"), 4096)?.to_vec();
        let Some(Value::Bool(read_write)) = raw.get("RW") else {
            return Err(Invalid::Inspection);
        };
        if !matches!(kind.as_str(), "bind" | "volume" | "tmpfs") || !absolute(&destination) {
            return Err(Invalid::Inspection);
        }
        for (key, bound) in [("Name", 200), ("Mode", 200), ("Propagation", 100)] {
            if let Some(value) = raw.get(key) {
                bounded(Some(value), bound)?;
            }
        }
        Ok(Self {
            kind,
            source,
            destination,
            read_write: *read_write,
            raw,
        })
    }

    fn retained(&self, gpu: bool) -> bool {
        self.kind != "tmpfs"
            && !(gpu && self.gpu_driver())
            && ![
                "/run/reverie-office",
                "/host-published",
                "/instances/default/console/statusline-exporter.sh",
            ]
            .into_iter()
            .any(|path| equal(&self.destination, path))
    }

    fn gpu_driver(&self) -> bool {
        self.kind == "bind"
            && !self.read_write
            && self.source == self.destination
            && String::from_utf16(&self.source).is_ok_and(|path| driver_store_path(&path))
    }

    fn engine_access(&self) -> bool {
        equal(&self.destination, "/var/run/docker.sock")
            || self
                .destination
                .iter()
                .copied()
                .take("/run/reverie-engine".len())
                .eq("/run/reverie-engine".encode_utf16())
    }

    fn home(&self) -> Value {
        fields(self.base())
    }

    fn storage(&self) -> Value {
        fields(
            self.base().into_iter().chain([
                ("name", self.raw.get("Name").cloned().unwrap_or(Value::Null)),
                (
                    "mode",
                    self.raw.get("Mode").cloned().unwrap_or_else(|| string("")),
                ),
                (
                    "propagation",
                    self.raw
                        .get("Propagation")
                        .cloned()
                        .unwrap_or_else(|| string("")),
                ),
            ]),
        )
    }

    fn base(&self) -> [(&'static str, Value); 4] {
        [
            ("type", string(&self.kind)),
            ("source", Value::String(self.source.clone())),
            ("destination", Value::String(self.destination.clone())),
            ("readWrite", Value::Bool(self.read_write)),
        ]
    }
}

fn read_mounts(
    value: Option<&Value>,
    collation: &CollatorBorrowed<'_>,
) -> Result<Vec<Mount>, Invalid> {
    let raw = array(value)?;
    if raw.len() > MAX_MOUNTS {
        return Err(Invalid::Inspection);
    }
    let mut mounts = raw.iter().map(Mount::read).collect::<Result<Vec<_>, _>>()?;
    let mut seen = HashSet::new();
    if !mounts.iter().all(|mount| seen.insert(&mount.destination)) {
        return Err(Invalid::DuplicateMount);
    }
    mounts.sort_by(|a, b| collation.compare_utf16(&a.destination, &b.destination));
    Ok(mounts)
}

fn object(value: Option<&Value>) -> Result<&Object, Invalid> {
    match value {
        Some(Value::Object(value)) => Ok(value),
        _ => Err(Invalid::Inspection),
    }
}

fn array(value: Option<&Value>) -> Result<&[Value], Invalid> {
    match value {
        Some(Value::Array(value)) => Ok(value),
        _ => Err(Invalid::Inspection),
    }
}

fn units(value: Option<&Value>) -> Option<&[u16]> {
    match value {
        Some(Value::String(value)) => Some(value),
        _ => None,
    }
}

fn bounded(value: Option<&Value>, max: usize) -> Result<&[u16], Invalid> {
    units(value)
        .filter(|value| value.len() <= max)
        .ok_or(Invalid::Inspection)
}

fn absolute(value: &[u16]) -> bool {
    value.starts_with(&[47])
        && !value.iter().any(|unit| matches!(unit, 0 | 10 | 13))
        && !value.split(|unit| *unit == 47).any(|part| part == [46, 46])
}

fn lower_hex(unit: u16) -> bool {
    matches!(unit, 48..=57 | 97..=102)
}

fn equal(units: &[u16], expected: &str) -> bool {
    units.iter().copied().eq(expected.encode_utf16())
}

fn string(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}

fn fields(pairs: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    let mut object = Object::default();
    for (key, value) in pairs {
        object.set(key, value);
    }
    Value::Object(object)
}

#[cfg(test)]
mod tests;
