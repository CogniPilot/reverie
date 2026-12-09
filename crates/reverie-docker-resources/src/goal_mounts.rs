//! Read-only observations of the fixed boxed Goal store and supplied live process mounts.
//! The office must bind these process identities to a fresh, complete Engine inventory.
use crate::{
    data::process_stat,
    error::{Error, Result, need},
    files::Files,
};
use nix::sys::statfs::PROC_SUPER_MAGIC;
use reverie_contracts::kernel_mounts::{MAX_MOUNT_BYTES, MountRow, MountTable};
use reverie_core::posix_path::PosixPath;
use serde::Deserialize;
use std::{collections::BTreeSet, fs, io::Read, os::fd::AsRawFd};

mod canonical;
#[cfg(test)]
mod tests;

const REQUEST: &str = "BOXED_GOAL_MOUNT_INPUT";
const PROCESS: &str = "BOXED_GOAL_MOUNT_PROCESS_CHANGED";
const MOUNT_TABLE: &str = "BOXED_GOAL_MOUNT_TABLE";
const OFFICE_SCOPE: &str = "BOXED_GOAL_OFFICE_MOUNT";
const WORKER_SCOPE: &str = "BOXED_GOAL_WORKER_MOUNT";
const EXPOSED: &str = "BOXED_GOAL_MOUNT_EXPOSED";
const PROTOCOL: &str = "reverie-boxed-goal-mounts-v1";
const MAX_PROCESS_COUNT: usize = 128;
const MAX_REQUEST: usize = 16_384;
const OFFICE_NAMESPACE: &str = "/instances/default/console";

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Process {
    pid: u32,
    start_ticks: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: u8,
    purpose: String,
    office: Process,
    workers: Vec<Process>,
}

impl Request {
    fn read(input: impl Read) -> Result<Self> {
        let mut bytes = Vec::new();
        input
            .take((MAX_REQUEST + 1) as u64)
            .read_to_end(&mut bytes)?;
        need(bytes.len() <= MAX_REQUEST, REQUEST)?;
        let request: Self = serde_json::from_slice(&bytes).map_err(|_| Error::Refused(REQUEST))?;
        need(request.version == 1 && request.purpose == PROTOCOL, REQUEST)?;
        need(request.workers.len() <= MAX_PROCESS_COUNT, REQUEST)?;
        let mut pids = BTreeSet::new();
        for process in std::iter::once(&request.office).chain(&request.workers) {
            need(
                (1..=i32::MAX as u32).contains(&process.pid)
                    && process.start_ticks > 0
                    && pids.insert(process.pid),
                REQUEST,
            )?;
        }
        Ok(request)
    }
}

fn mount_table(raw: &str) -> Result<MountTable> {
    // Kernel paths use byte strings. Only space and newline delimit mountinfo.
    // Keep all other path bytes out of the shared parser's whitespace handling.
    let points = raw
        .bytes()
        .map(|byte| match byte {
            b'\n' | b' '..=b'~' => u32::from(byte),
            _ => 0xdc00 + u32::from(byte),
        })
        .collect::<Vec<_>>();
    MountTable::parse(&points).map_err(|_| Error::Refused(MOUNT_TABLE))
}

struct LiveMounts {
    process: usize,
    mount_namespace: std::path::PathBuf,
    table: MountTable,
}

impl LiveMounts {
    fn capture(files: &mut Files, proc: usize, expected: &Process) -> Result<Self> {
        let process = files.child(proc, &expected.pid.to_string(), PROC_SUPER_MAGIC)?;
        let mount_namespace = Self::namespace(files, process)?;
        let table = mount_table(&files.read(process, "mountinfo", MAX_MOUNT_BYTES)?)?;
        let observation = Self {
            process,
            mount_namespace,
            table,
        };
        observation.current(files, expected)?;
        Ok(observation)
    }

    fn namespace(files: &Files, process: usize) -> Result<std::path::PathBuf> {
        Ok(fs::read_link(format!(
            "/proc/self/fd/{}/ns/mnt",
            files.get(process).as_raw_fd()
        ))?)
    }

    fn current(&self, files: &mut Files, process: &Process) -> Result<()> {
        need(
            process_stat(&files.read(self.process, "stat", 65_536)?, process.pid)?
                == process.start_ticks
                && Self::namespace(files, self.process)? == self.mount_namespace,
            PROCESS,
        )?;
        let table = mount_table(&files.read(self.process, "mountinfo", MAX_MOUNT_BYTES)?)?;
        need(table == self.table, PROCESS)
    }
}

fn office_scope(table: &MountTable) -> Result<(&MountRow, PosixPath)> {
    let directory = PosixPath::from_scalar_text(OFFICE_NAMESPACE);
    let mut candidates: Vec<_> = table
        .rows()
        .iter()
        .filter(|row| directory.is_relative_to(row.point()))
        .collect();
    candidates.sort_by_key(|row| row.point().components().len());
    let row = candidates.pop().ok_or(Error::Refused(OFFICE_SCOPE))?;
    need(
        candidates
            .last()
            .is_none_or(|other| other.point() != row.point())
            && !table.rows().iter().any(|mount| {
                mount.point() != &directory && mount.point().is_relative_to(&directory)
            }),
        OFFICE_SCOPE,
    )?;
    // This profile depends on a regular filesystem's stable device/root coordinates.
    // In particular, an overlayfs mount may hide backing paths behind a new device number.
    need(
        ["ext4", "xfs"].iter().any(|kind| row.filesystem_is(kind)),
        OFFICE_SCOPE,
    )?;
    let suffix = directory
        .relative_to(row.point())
        .ok_or(Error::Refused(OFFICE_SCOPE))?;
    let root = row
        .root()
        .ok_or(Error::Refused(OFFICE_SCOPE))?
        .join(&suffix);
    Ok((row, root))
}

fn require_disjoint(office: &MountRow, root: &PosixPath, worker: &MountTable) -> Result<()> {
    for row in worker.rows() {
        // The Engine-owned image root is qualified by the caller. An opaque nested mount
        // does not prove disjoint storage merely because it has a different device number.
        need(
            row.point() == &PosixPath::from_scalar_text("/")
                || [
                    "ext4", "xfs", "tmpfs", "proc", "devpts", "sysfs", "cgroup2", "mqueue",
                    "cgroup",
                ]
                .iter()
                .any(|kind| row.filesystem_is(kind)),
            WORKER_SCOPE,
        )?;
        if row.device() != office.device() {
            continue;
        }
        let candidate = row.root().ok_or(Error::Refused(WORKER_SCOPE))?;
        need(!candidate.overlaps(root), EXPOSED)?;
    }
    Ok(())
}

pub(crate) fn observe(files: &mut Files, input: impl Read) -> Result<String> {
    let request = Request::read(input)?;
    let proc = files.root("/proc", PROC_SUPER_MAGIC, true)?;
    let office = LiveMounts::capture(files, proc, &request.office)?;
    let (row, scope) = office_scope(&office.table)?;
    let canonical = canonical::Canonical::capture(files.get(office.process), row)?;
    let mut workers = Vec::with_capacity(request.workers.len());
    for expected in &request.workers {
        let worker = LiveMounts::capture(files, proc, expected)?;
        need(worker.mount_namespace != office.mount_namespace, EXPOSED)?;
        require_disjoint(row, &scope, &worker.table)?;
        workers.push(worker);
    }
    for (worker, expected) in workers.iter().zip(&request.workers) {
        worker.current(files, expected)?;
    }
    office.current(files, &request.office)?;
    canonical.current(files.get(office.process), row)?;
    Ok(format!(r#"{{"version":1,"purpose":"{PROTOCOL}"}}"#))
}
