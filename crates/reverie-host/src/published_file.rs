//! A file in memory that one process writes and another reads in place.
use nix::sys::memfd::{MFdFlags, memfd_create};
use std::{
    ffi::CStr,
    fs::File,
    io,
    os::fd::{AsRawFd, OwnedFd},
};

/// A new, empty file that exists only while a descriptor to it is open. The first handle
/// writes; the second is a separate read-only description for a child process. That is no
/// protection: the child can open `/proc/self/fd/N` read-write. The writer must therefore never
/// trust what it reads back from the file.
pub fn create(name: &CStr) -> io::Result<(File, OwnedFd)> {
    let writer = File::from(memfd_create(name, MFdFlags::MFD_CLOEXEC).map_err(io::Error::from)?);
    let reader = File::open(format!("/proc/self/fd/{}", writer.as_raw_fd()))?;
    Ok((writer, reader.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::FileExt;

    #[test]
    fn the_second_handle_reads_what_the_first_wrote_and_cannot_write() {
        let (writer, reader) = create(c"reverie-published-file-test").unwrap();
        let reader = File::from(reader);
        writer.write_all_at(b"published", 4096).unwrap();
        let mut read = [0; 9];
        reader.read_exact_at(&mut read, 4096).unwrap();
        assert_eq!(&read, b"published");
        assert!(reader.write_all_at(b"x", 0).is_err());
        assert_eq!(reader.metadata().unwrap().len(), 4105);
    }
}
