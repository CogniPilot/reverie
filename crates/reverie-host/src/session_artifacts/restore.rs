//! Hold the directory chosen for one reboot rebuild across asynchronous preparation.
use std::{
    fs::{self, File, OpenOptions},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::PathBuf,
};

pub struct RestoreWorkspace {
    path: PathBuf,
    original: File,
}

impl RestoreWorkspace {
    /// Follow an existing workspace link. A change to its destination must
    /// invalidate the selection just like replacing the directory itself.
    pub fn open(path: &[u16]) -> Option<Self> {
        let path = PathBuf::from(String::from_utf16(path).ok()?);
        #[cfg(target_os = "linux")]
        let flags = libc::O_PATH | libc::O_DIRECTORY;
        #[cfg(not(target_os = "linux"))]
        let flags = libc::O_DIRECTORY | libc::O_NONBLOCK;
        let original = OpenOptions::new()
            .read(true)
            .custom_flags(flags)
            .open(&path)
            .ok()?;
        Some(Self { path, original })
    }

    /// Keeping the handle open prevents inode reuse while the entry is held.
    pub fn current(&self) -> bool {
        let (Ok(held), Ok(named)) = (self.original.metadata(), fs::metadata(&self.path)) else {
            return false;
        };
        named.is_dir() && held.dev() == named.dev() && held.ino() == named.ino()
    }
}

#[cfg(test)]
mod tests {
    use super::{RestoreWorkspace, fs};
    use crate::session_artifacts::tests::Tree;
    use std::os::unix::fs::symlink;

    #[test]
    fn restore_workspace_follows_the_selected_directory_only() {
        let root = Tree::new();
        let dir = root.0.join("case");
        let link = root.0.join("link");
        let name: Vec<_> = link.to_str().unwrap().encode_utf16().collect();
        symlink(&dir, &link).unwrap();
        assert!(RestoreWorkspace::open(&name).is_none());
        fs::write(&dir, b"file").unwrap();
        assert!(RestoreWorkspace::open(&name).is_none());
        fs::remove_file(&dir).unwrap();
        fs::create_dir(&dir).unwrap();
        let selection = RestoreWorkspace::open(&name).unwrap();
        fs::write(dir.join("changed"), b"data").unwrap();
        assert!(selection.current());
        fs::rename(&dir, root.0.join("previous")).unwrap();
        assert!(!selection.current());
        fs::create_dir(&dir).unwrap();
        assert!(!selection.current());
        assert!(RestoreWorkspace::open(&name).unwrap().current());
        assert!(RestoreWorkspace::open(&[0xd800]).is_none());
    }
}
