use super::{
    Counts, Error, check_current, check_version, connect, counts, create_private, integrity,
    require_integrity,
};
use rusqlite::{OpenFlags, backup::Backup};
use std::{path::Path, time::Duration};

/// The caller runs the full integrity check away from the request event loop.
pub fn check_file(path: &Path) -> Result<Vec<String>, Error> {
    let (database, source) = connect(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let result = integrity(&database)?;
    check_current(path, &source, &database)?;
    Ok(result)
}

pub fn backup(source: &Path, destination: &Path) -> Result<Counts, Error> {
    let (reader, source_identity) = connect(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    require_integrity(&reader, source)?;
    check_version(&reader, source)?;
    let before = counts(&reader)?;
    create_private(destination)?;
    let (mut target, target_identity) = connect(destination, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    {
        let backup = Backup::new(&reader, &mut target)?;
        backup.run_to_completion(512, Duration::from_millis(5), None)?;
    }
    check_current(source, &source_identity, &reader)?;
    require_integrity(&target, destination)?;
    check_current(destination, &target_identity, &target)?;
    let after = counts(&target)?;
    if after.messages < before.messages {
        return Err(Error::Refused(format!(
            "backup {} holds {} messages; the source held {}",
            destination.display(),
            after.messages,
            before.messages
        )));
    }
    Ok(after)
}
