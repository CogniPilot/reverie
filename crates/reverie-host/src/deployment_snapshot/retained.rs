//! Inspect an existing extracted console with the original snapshot reader.
//! This observation neither authorizes deletion nor asserts writer exclusion.
use super::{
    Directory, Manifest, Result, SnapshotTools, close_directory, combine, mounts, require,
};
use std::{fs, os::unix::fs::MetadataExt, path::Path, sync::Arc, time::Instant};

pub struct RehearsalObservation {
    pub root: (u64, u64),
    pub copy: (u64, u64),
    pub entries: usize,
    pub regular_bytes: u64,
    pub manifest_sha256: String,
}

fn private_parent(directory: &Directory, child: &str) -> Result<()> {
    directory.check()?;
    let metadata = directory.file().metadata()?;
    require(
        metadata.uid() == crate::native::uid() && metadata.mode() & 0o7777 == 0o700,
        "SNAPSHOT_DESTINATION_CUSTODY",
    )?;
    let mut entries = fs::read_dir(directory.fd_path())?;
    let one = entries.next().transpose()?;
    require(
        one.is_some_and(|entry| entry.file_name() == child)
            && entries.next().transpose()?.is_none(),
        "SNAPSHOT_REHEARSAL_CONTENTS",
    )
}

impl SnapshotTools {
    /// Check only a separately pinned owner root containing a single rehearsal.
    /// Do not open the active console, the archive or a staged snapshot.
    pub fn inspect_rehearsal(
        &self,
        path: &Path,
        identity: (u64, u64),
        protected: &[&Path],
        end: Instant,
    ) -> Result<RehearsalObservation> {
        let root = Arc::new(Directory::open(path)?);
        let result = (|| {
            require(
                root.path() == path && root.identity() == identity,
                "SNAPSHOT_REHEARSAL_ROOT",
            )?;
            let mut mounts = mounts::Observed::capture(end)?;
            mounts.include(path)?;
            mounts.unmounted_tree(path)?;
            for bound in protected {
                let original = fs::canonicalize(bound)?;
                mounts.include(&original)?;
                mounts.disjoint(&original, path)?;
            }
            private_parent(&root, "rehearsal")?;
            let copy = Arc::new(root.child_directory("rehearsal")?);
            let checked = self.observe_copy(&root, &copy, &mounts, end);
            combine(checked, close_directory(copy))
        })();
        combine(result, close_directory(root))
    }

    fn observe_copy(
        &self,
        root: &Arc<Directory>,
        copy: &Arc<Directory>,
        mounts: &mounts::Observed,
        end: Instant,
    ) -> Result<RehearsalObservation> {
        private_parent(copy, "console")?;
        require(
            copy.identity().0 == root.identity().0,
            "SNAPSHOT_REHEARSAL_ROOT",
        )?;
        copy.child_directory("console")?.close()?;
        let manifest = Manifest::capture(copy, root, &self.0, end)?;
        let current = Manifest::capture_reusing(copy, root, &self.0, Some(&manifest.known()), end)?;
        require(manifest.same_source(&current), "SNAPSHOT_SOURCE_CHANGED")?;
        private_parent(copy, "console")?;
        private_parent(root, "rehearsal")?;
        mounts.require_current(end)?;
        Ok(RehearsalObservation {
            root: root.identity(),
            copy: copy.identity(),
            entries: manifest.entry_count(),
            regular_bytes: manifest.regular_bytes(),
            manifest_sha256: manifest.digest(),
        })
    }
}
