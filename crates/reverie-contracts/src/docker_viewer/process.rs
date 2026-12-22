use super::{
    decimal,
    filesystem::{Executables, FileStat, ManifestObservation, PinObservation},
};
use serde::Deserialize;

const PROCFS_MAGIC: u32 = 0x9fa0;
const MAX_WIRE: usize = 2 * 1024 * 1024;
pub(super) const MAX_PID: u32 = i32::MAX as u32;

pub struct Observation {
    identity: Identity,
    facts: Facts,
    argv: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub parent: u32,
    pub birth: String,
    pub self_birth: String,
    pub namespace: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Facts {
    procfs: u32,
    directory_uid: u32,
    self_stat: String,
    self_namespace: String,
    namespace: String,
    namespace_after: String,
    stat: String,
    stat_after: String,
    status: String,
    status_after: String,
    exe: String,
    exe_stat: FileStat,
    executables: Executables<PinObservation>,
    manifest: ManifestObservation,
}

/// The packaged manifest and pinned executables one observation was read beside.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Pins {
    manifest: ManifestObservation,
    executables: Executables<PinObservation>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewerKind {
    Docker,
    Shell,
}

impl Observation {
    pub fn read(
        wire: &str,
        cmdline: &[u8],
        selected: u32,
        observer: u32,
        uid: u32,
    ) -> Option<Self> {
        if wire.len() > MAX_WIRE || !(2..=MAX_PID).contains(&selected) {
            return None;
        }
        let facts: Facts = serde_json::from_str(wire).ok()?;
        let identity = facts.identity(selected, observer, uid)?;
        let argv = arguments(cmdline)?;
        facts.manifest.confirm(&facts.executables).then_some(Self {
            identity,
            facts,
            argv,
        })
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    pub(super) fn pins(&self) -> Pins {
        Pins {
            manifest: self.facts.manifest.clone(),
            executables: self.facts.executables.clone(),
        }
    }

    pub(super) fn has_pins(&self, pins: &Pins) -> bool {
        self.facts.manifest == pins.manifest && self.facts.executables == pins.executables
    }

    pub fn is_server(&self) -> bool {
        let facts = &self.facts;
        self.identity.parent > 0
            && facts
                .executables
                .tmux
                .leaf
                .matches(&facts.exe, &facts.exe_stat)
    }

    pub fn kind(&self, command: &[String], shell: &str) -> Option<ViewerKind> {
        let facts = &self.facts;
        let docker = &facts.executables.docker;
        if docker.leaf.matches(&facts.exe, &facts.exe_stat)
            && self.argv.first() == Some(&docker.argv0)
            && self.argv.get(1..) == command.get(1..)
        {
            return Some(ViewerKind::Docker);
        }
        // A packaging wrapper or shell may establish the original birth. Only
        // the pinned Docker executable can qualify a ready viewer.
        if docker.wrapped()
            && docker.entry.matches(&facts.exe, &facts.exe_stat)
            && self.argv == command
        {
            return Some(ViewerKind::Shell);
        }
        (facts
            .executables
            .bash
            .leaf
            .matches(&facts.exe, &facts.exe_stat)
            && self
                .argv
                .iter()
                .map(String::as_str)
                .eq(["/bin/bash", "-c", shell]))
        .then_some(ViewerKind::Shell)
    }
}

impl Facts {
    fn identity(&self, selected: u32, observer: u32, uid: u32) -> Option<Identity> {
        if self.procfs != PROCFS_MAGIC
            || self.directory_uid != uid
            || !namespace(&self.namespace)
            || self.namespace != self.self_namespace
            || self.namespace != self.namespace_after
            || !status_uid(&self.status, uid)
            || !status_uid(&self.status_after, uid)
        {
            return None;
        }
        let (parent, birth) = stat(&self.stat, selected)?;
        let (_, self_birth) = stat(&self.self_stat, observer)?;
        (stat(&self.stat_after, selected)? == (parent, birth)).then(|| Identity {
            parent,
            birth: birth.to_owned(),
            self_birth: self_birth.to_owned(),
            namespace: self.namespace.clone(),
        })
    }
}

fn namespace(value: &str) -> bool {
    value
        .strip_prefix("pid:[")
        .and_then(|tail| tail.strip_suffix(']'))
        .is_some_and(|id| {
            !id.starts_with('0')
                && (1..=20).contains(&id.len())
                && id.bytes().all(|byte| byte.is_ascii_digit())
        })
}

fn stat(value: &str, pid: u32) -> Option<(u32, &str)> {
    if value.len() > 8192 {
        return None;
    }
    let (name, tail) = value.rsplit_once(") ")?;
    let (id, _) = name.split_once(" (")?;
    if id != pid.to_string() {
        return None;
    }
    let mut fields = tail.split_ascii_whitespace();
    let state = fields.next()?.as_bytes();
    if !matches!(state, [byte] if byte.is_ascii_alphabetic() && !b"ZXTtx".contains(byte)) {
        return None;
    }
    let parent = decimal(fields.next()?)?;
    let birth = fields.nth(17)?;
    (parent <= u64::from(MAX_PID) && decimal(birth)? > 0).then_some((parent as u32, birth))
}

fn status_uid(value: &str, uid: u32) -> bool {
    if value.len() > 65_536 {
        return false;
    }
    let uid = uid.to_string();
    let mut rows = value
        .split('\n')
        .filter_map(|line| line.strip_prefix("Uid:"));
    let Some(columns) = rows.next() else {
        return false;
    };
    columns.starts_with([' ', '\t'])
        && columns
            .split([' ', '\t'])
            .filter(|field| !field.is_empty())
            .eq(std::iter::repeat_n(uid.as_str(), 4))
        && rows.next().is_none()
}

fn arguments(bytes: &[u8]) -> Option<Vec<String>> {
    if bytes.len() > 262_144 {
        return None;
    }
    let bytes = bytes.strip_suffix(b"\0")?;
    let argv = std::str::from_utf8(bytes).ok()?.split('\0');
    let args: Vec<_> = argv.take(2_049).collect();
    (args.len() <= 2048 && !args[0].is_empty())
        .then(|| args.into_iter().map(str::to_owned).collect())
}

#[cfg(test)]
pub(super) mod tests;
