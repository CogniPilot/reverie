//! Append framed records under a checked private directory descriptor.
use crate::{
    error::{Result, StoreError, StoreFault, finalized, need},
    private_fs::{CloseRole, Directory, Stamp, close, owned_stamp, private_stamp},
};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
};

pub(crate) fn append(directory: &Directory, leaf: &str, line: &[u8]) -> Result<()> {
    append_checked(directory, leaf, line, owner_written, false)
}

pub(crate) fn append_private(directory: &Directory, leaf: &str, records: &[u8]) -> Result<()> {
    // A prior append may have left the file present without a confirmed
    // directory sync. The plan journal can drop the source rows after success.
    append_checked(directory, leaf, records, private_stamp, true)
}

fn owner_written(file: &File) -> Result<Stamp> {
    let stamp = owned_stamp(file)?;
    need(stamp.allows_owner_append(), StoreFault::PrivateFile)?;
    Ok(stamp)
}

fn append_checked(
    directory: &Directory,
    leaf: &str,
    line: &[u8],
    check: fn(&File) -> Result<Stamp>,
    sync_directory: bool,
) -> Result<()> {
    let new_file = directory.stamp(leaf)?.is_none();
    let mut file = directory.open_append(leaf)?;
    let result = (|| {
        let stamp = check(&file)?;
        let same_entry = || -> Result<bool> {
            Ok(directory
                .stamp(leaf)?
                .is_some_and(|current| current.same_inode(&stamp)))
        };
        need(same_entry()?, StoreFault::FileRebound)?;
        let repaired = repair_tail(&mut file, line)?;
        let line = repaired.as_deref().unwrap_or(line);
        // A short append is an error. It is never replayed.
        let length = file.write(line).map_err(StoreError::io)?;
        need(length == line.len(), StoreFault::Io)?;
        file.sync_data().map_err(StoreError::io)?;
        if new_file || sync_directory {
            directory.sync()?;
        }
        need(same_entry()?, StoreFault::FileRebound)
    })();
    finalized(result, close(file, CloseRole::Data, directory.path()))
}

fn repair_tail(file: &mut File, line: &[u8]) -> Result<Option<Vec<u8>>> {
    if file.metadata().map_err(StoreError::io)?.len() == 0 {
        return Ok(None);
    }
    file.seek(SeekFrom::End(-1)).map_err(StoreError::io)?;
    let mut last = [0];
    file.read_exact(&mut last).map_err(StoreError::io)?;
    if last == [b'\n'] {
        return Ok(None);
    }
    let mut framed = Vec::with_capacity(line.len() + 1);
    framed.push(b'\n');
    framed.extend_from_slice(line);
    Ok(Some(framed))
}
