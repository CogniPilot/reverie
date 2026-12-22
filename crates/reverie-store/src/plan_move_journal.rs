//! Checked plan move journals and scoped recovery evidence.
pub mod actor;
pub mod capacity;
pub mod company;
pub mod docker;
pub mod owner_abandonment;
pub mod reservation;
pub mod startup;
pub mod status;

use crate::{
    error::{Result, StoreError, StoreFault, finalized, need},
    private_document::Document,
    private_fs::{CloseRole, Stamp, close, open_at, private_stamp, read_bounded},
};
use reverie_contracts::js_json::{self, Value};
use reverie_core::plan_move::MAX_JOURNAL_BYTES;
use std::{fs, io::ErrorKind, path::Path};

fn document<'a>(leaf: &'a str, lock: &'a str) -> Document<'a> {
    Document {
        name: leaf,
        lock,
        temporary: ".plan-move-journal-",
        bound: MAX_JOURNAL_BYTES as usize,
        stamp: private_stamp,
    }
}

pub(crate) fn parse_entries(wire: &str) -> Result<Vec<Value>> {
    const INVALID: StoreError = StoreError::Refused(StoreFault::PrivateFile);
    need(
        wire.len() <= MAX_JOURNAL_BYTES as usize,
        StoreFault::StoreBound,
    )?;
    let Value::Array(rows) = js_json::parse_unique(wire, 128).map_err(|_| INVALID)? else {
        return Err(INVALID);
    };
    need(rows.len() <= 100, StoreFault::StoreBound)?;
    Ok(rows)
}

/// Observe the same live journal without taking the publishing lock. A race
/// with a rename is a refusal until a fresh observation is requested.
pub fn read_installed(path: &Path) -> Result<Option<Vec<u8>>> {
    Ok(read_snapshot(path)?.map(|snapshot| snapshot.bytes))
}

struct Installed {
    bytes: Vec<u8>,
    stamp: Stamp,
}

fn require_named(path: &Path, stamp: &Stamp) -> Result<()> {
    let named = fs::symlink_metadata(path).map_err(StoreError::io)?;
    need(&Stamp::from_metadata(&named) == stamp, StoreFault::Changed)
}

fn read_snapshot(path: &Path) -> Result<Option<Installed>> {
    let mut file = match open_at(
        libc::AT_FDCWD,
        path.as_os_str(),
        libc::O_RDONLY | libc::O_NONBLOCK,
        0,
    ) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(StoreError::io(error)),
    };
    let result = (|| {
        let before = private_stamp(&file)?;
        need(
            before.size <= u64::from(MAX_JOURNAL_BYTES),
            StoreFault::StoreBound,
        )?;
        let bytes = read_bounded(&mut file, MAX_JOURNAL_BYTES as usize)?;
        need(
            bytes.len() as u64 == before.size && private_stamp(&file)? == before,
            StoreFault::Changed,
        )?;
        require_named(path, &before)?;
        Ok(Some(Installed {
            bytes,
            stamp: before,
        }))
    })();
    finalized(result, close(file, CloseRole::Data, path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker_storage::instruction_temporary_name;
    use std::{
        io::Write,
        os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt, symlink},
    };

    #[test]
    fn installed_read_checks_file_custody() {
        let directory = std::env::temp_dir().join(instruction_temporary_name().unwrap());
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        let file = directory.join("moves.json");
        assert!(read_installed(&file).unwrap().is_none());
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&file)
            .unwrap()
            .write_all(b"[]")
            .unwrap();
        assert_eq!(
            read_installed(&file).unwrap().as_deref(),
            Some(b"[]".as_slice())
        );

        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_installed(&file).is_err());
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        let moved = directory.join("saved.json");
        fs::rename(&file, &moved).unwrap();
        symlink(&moved, &file).unwrap();
        assert!(read_installed(&file).is_err());
        fs::remove_dir_all(directory).unwrap();
    }
}
