//! Read-only observations of the fixed boxed Goal store and supplied live process mounts.
//! The office must bind these process identities to a fresh, complete Engine inventory.
use crate::{
    data::process_stat,
    error::{Error, Result, need},
    files::Files,
};
use nix::sys::statfs::PROC_SUPER_MAGIC;
use reverie_contracts::kernel_mounts::{MAX_MOUNT_BYTES, MountDevice, MountRow, MountTable};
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
const PROTOCOL: &str = "reverie-boxed-goal-mounts-v4";
const VERSION: u8 = 4;
const MAX_PROCESS_COUNT: usize = 128;
const MAX_REQUEST: usize = 16_384;
const OFFICE_NAMESPACE: &str = "/instances/default/console";
const OFFICE_ENGINE: &str = "/run/reverie-engine/docker.sock";

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Process {
    pid: u32,
    container_id: String,
    start_ticks: Option<u64>,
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
        need(
            request.version == VERSION && request.purpose == PROTOCOL,
            REQUEST,
        )?;
        need(request.workers.len() <= MAX_PROCESS_COUNT, REQUEST)?;
        let mut pids = BTreeSet::new();
        let mut containers = BTreeSet::new();
        for process in std::iter::once(&request.office).chain(&request.workers) {
            need(
                (1..=i32::MAX as u32).contains(&process.pid)
                    && process.start_ticks != Some(0)
                    && pids.insert(process.pid)
                    && containers.insert(&process.container_id)
                    && valid_container_id(&process.container_id),
                REQUEST,
            )?;
        }
        Ok(request)
    }
}

fn valid_container_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn belongs_to_container(text: &str, id: &str) -> bool {
    let Some(path) = text
        .strip_prefix("0::")
        .and_then(|text| text.strip_suffix('\n'))
    else {
        return false;
    };
    !path.contains('\n') && path.ends_with(&format!("/docker-{id}.scope"))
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
    start_ticks: u64,
    mount_namespace: std::path::PathBuf,
    pid_namespace: std::path::PathBuf,
    table: MountTable,
}

impl LiveMounts {
    fn capture(files: &mut Files, proc: usize, expected: &Process) -> Result<Self> {
        let process = files.child(proc, &expected.pid.to_string(), PROC_SUPER_MAGIC)?;
        let start_ticks = Self::birth(files, process, expected)?;
        let mount_namespace = Self::namespace(files, process, "ns/mnt")?;
        let pid_namespace = Self::namespace(files, process, "ns/pid")?;
        let table = mount_table(&files.read(process, "mountinfo", MAX_MOUNT_BYTES)?)?;
        let observation = Self {
            process,
            start_ticks,
            mount_namespace,
            pid_namespace,
            table,
        };
        observation.current(files, expected)?;
        Ok(observation)
    }

    fn namespace(files: &Files, process: usize, path: &str) -> Result<std::path::PathBuf> {
        Ok(fs::read_link(format!(
            "/proc/self/fd/{}/{path}",
            files.get(process).as_raw_fd(),
        ))?)
    }

    fn birth(files: &mut Files, process: usize, expected: &Process) -> Result<u64> {
        let ticks = process_stat(&files.read(process, "stat", 65_536)?, expected.pid)?;
        need(
            expected.start_ticks.is_none_or(|start| start == ticks)
                && belongs_to_container(
                    &files.read(process, "cgroup", 4096)?,
                    &expected.container_id,
                ),
            PROCESS,
        )?;
        Ok(ticks)
    }

    fn current(&self, files: &mut Files, process: &Process) -> Result<()> {
        need(
            Self::birth(files, self.process, process)? == self.start_ticks
                && Self::namespace(files, self.process, "ns/mnt")? == self.mount_namespace
                && Self::namespace(files, self.process, "ns/pid")? == self.pid_namespace,
            PROCESS,
        )?;
        let table = mount_table(&files.read(self.process, "mountinfo", MAX_MOUNT_BYTES)?)?;
        need(table == self.table, PROCESS)
    }

    fn private_proc(&self, files: &Files) -> Result<&MountDevice> {
        let proc = PosixPath::from_scalar_text("/proc");
        let mut rows = self.table.rows().iter().filter(|row| row.point() == &proc);
        let row = rows.next().ok_or(Error::Refused(WORKER_SCOPE))?;
        need(
            row.filesystem_is("proc")
                && rows.next().is_none()
                && Self::namespace(files, self.process, "root/proc/1/ns/pid")?
                    == self.pid_namespace,
            WORKER_SCOPE,
        )?;
        Ok(row.device())
    }
}

struct PhysicalScope<'a> {
    row: &'a MountRow,
    root: PosixPath,
}

fn office_scope<'a>(
    table: &'a MountTable,
    path: &str,
    filesystems: &[&str],
) -> Result<PhysicalScope<'a>> {
    let directory = PosixPath::from_scalar_text(path);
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
        filesystems.iter().any(|kind| row.filesystem_is(kind)),
        OFFICE_SCOPE,
    )?;
    let suffix = directory
        .relative_to(row.point())
        .ok_or(Error::Refused(OFFICE_SCOPE))?;
    let root = row
        .root()
        .ok_or(Error::Refused(OFFICE_SCOPE))?
        .join(&suffix);
    Ok(PhysicalScope { row, root })
}

fn require_disjoint(
    office: &[PhysicalScope<'_>],
    worker: &MountTable,
    private_proc: &MountDevice,
) -> Result<()> {
    for row in worker.rows() {
        // The Engine-owned image root is qualified by the caller. An opaque nested mount
        // does not prove disjoint storage merely because it has a different device number.
        need(
            (row.point() == &PosixPath::from_scalar_text("/") && row.filesystem_is("overlay"))
                || [
                    "ext4", "xfs", "tmpfs", "proc", "devpts", "sysfs", "cgroup2", "mqueue",
                    "cgroup",
                ]
                .iter()
                .any(|kind| row.filesystem_is(kind)),
            WORKER_SCOPE,
        )?;
        need(
            !row.filesystem_is("proc") || row.device() == private_proc,
            EXPOSED,
        )?;
        for scope in office
            .iter()
            .filter(|scope| scope.row.device() == row.device())
        {
            let candidate = row.root().ok_or(Error::Refused(WORKER_SCOPE))?;
            need(!candidate.overlaps(&scope.root), EXPOSED)?;
        }
    }
    Ok(())
}

pub(crate) fn observe(files: &mut Files, input: impl Read) -> Result<String> {
    let request = Request::read(input)?;
    let proc = files.root("/proc", PROC_SUPER_MAGIC, true)?;
    let office = LiveMounts::capture(files, proc, &request.office)?;
    let host_pids = fs::read_link("/proc/self/ns/pid")?;
    need(office.pid_namespace != host_pids, OFFICE_SCOPE)?;
    let storage = office_scope(&office.table, OFFICE_NAMESPACE, &["ext4", "xfs"])?;
    let engine = office_scope(&office.table, OFFICE_ENGINE, &["ext4", "xfs", "tmpfs"])?;
    need(
        engine.row.point() == &PosixPath::from_scalar_text(OFFICE_ENGINE),
        OFFICE_SCOPE,
    )?;
    let scopes = [storage, engine];
    let canonical =
        canonical::Canonical::capture(files.get(office.process), scopes[0].row, scopes[1].row)?;
    let mut workers = Vec::with_capacity(request.workers.len());
    for expected in &request.workers {
        let worker = LiveMounts::capture(files, proc, expected)?;
        need(
            worker.mount_namespace != office.mount_namespace
                && worker.pid_namespace != office.pid_namespace
                && worker.pid_namespace != host_pids,
            EXPOSED,
        )?;
        require_disjoint(&scopes, &worker.table, worker.private_proc(files)?)?;
        workers.push(worker);
    }
    for (worker, expected) in workers.iter().zip(&request.workers) {
        worker.current(files, expected)?;
    }
    office.current(files, &request.office)?;
    let (device, inode) =
        canonical.current(files.get(office.process), scopes[0].row, scopes[1].row)?;
    Ok(format!(
        r#"{{"version":{VERSION},"purpose":"{PROTOCOL}","engine":{{"device":"{device}","inode":"{inode}"}}}}"#
    ))
}
