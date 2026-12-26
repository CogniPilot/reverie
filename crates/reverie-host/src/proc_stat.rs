//! Shared read of the kernel's process identity observation.

use reverie_core::pane_end::ProcStat;
use std::{fs, io};

pub(crate) fn read(pid: i32) -> Option<ProcStat> {
    read_checked(pid).ok()
}

pub(crate) fn read_checked(pid: i32) -> io::Result<ProcStat> {
    if pid <= 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let bytes = fs::read(format!("/proc/{pid}/stat"))?;
    ProcStat::parse(&String::from_utf8_lossy(&bytes))
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
}
