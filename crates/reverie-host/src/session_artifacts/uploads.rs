//! The public upload names can be reused as soon as another session registers.
//! Move a last user's directories out of those names before yielding the Office
//! thread. Recursive cleanup only receives the privately retired directories.
use nix::unistd::mkdtemp;
use reverie_core::live_sessions::UploadRetirement;
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, Metadata, OpenOptions},
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

/// Keep uploads flat in the workspace shared by local and container processes.
/// A nested .reverie directory could alias instance data in a home workspace.
/// The first name is used for new uploads. The second holds legacy attachments.
pub const NAMES: [&str; 2] = [".reverie-uploads", ".claude-images"];

/// Resolve existing parents too, including when the configured data directory
/// has yet to be created below a symlinked home.
fn data_location(path: &Path) -> Option<PathBuf> {
    let mut existing = path;
    let mut missing = Vec::new();
    loop {
        match existing.canonicalize() {
            Ok(mut real) => {
                real.extend(missing.into_iter().rev());
                return Some(real);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if existing.symlink_metadata().is_ok() {
                    return None;
                }
                missing.push(existing.file_name()?);
                existing = existing.parent()?;
            }
            Err(_) => return None,
        }
    }
}

fn candidate(root: &Path, name: &str, protected: &Path) -> Option<PathBuf> {
    let path = root.join(name);
    if !path.symlink_metadata().ok()?.is_dir() || protected.starts_with(path.canonicalize().ok()?) {
        return None;
    }
    Some(path)
}

/// Keep the caller's spelling of the workspace so a linked case stays linked.
pub fn directories(root: &Path, data_dir: &Path) -> Vec<PathBuf> {
    let Some(protected) = data_location(data_dir) else {
        return Vec::new();
    };
    NAMES
        .into_iter()
        .filter_map(|name| candidate(root, name, &protected))
        .collect()
}

fn same_directory(a: &Metadata, b: &Metadata) -> bool {
    a.is_dir() && b.is_dir() && a.dev() == b.dev() && a.ino() == b.ino()
}

fn possibly_shared(target: &Metadata, sibling: &Path) -> bool {
    match sibling.metadata() {
        Ok(other) => same_directory(target, &other),
        Err(error) => error.kind() != io::ErrorKind::NotFound,
    }
}

struct Retired {
    path: PathBuf,
    original: File,
}

impl Retired {
    fn detach(path: &Path, original: File) -> Option<Self> {
        if !same_directory(&original.metadata().ok()?, &path.symlink_metadata().ok()?) {
            return None;
        }
        let retired = mkdtemp(&path.parent()?.join(".reverie-retired-uploads-XXXXXX")).ok()?;
        // POSIX directory rename can replace only an empty directory. Never
        // sweep the public path by name, even on an error.
        if fs::rename(path, &retired).is_err() {
            let _ = fs::remove_dir(retired);
            return None;
        }
        Some(Self {
            path: retired,
            original,
        })
    }

    fn discard(self) -> io::Result<()> {
        if same_directory(&self.original.metadata()?, &self.path.symlink_metadata()?) {
            fs::remove_dir_all(self.path)?;
        }
        Ok(())
    }
}

/// The workspace and attachment identities stay pinned across the async probe.
/// No live registration is borrowed while a sibling mount answers metadata calls.
pub struct UploadInspection {
    probed: PathBuf,
    separate: HashSet<PathBuf>,
    candidates: Vec<(PathBuf, File)>,
}

impl UploadInspection {
    pub fn inspect(
        probed: &Path,
        data_dir: &Path,
        workspaces: impl IntoIterator<Item = PathBuf>,
    ) -> Option<Self> {
        if !probed.is_absolute() {
            return None;
        }
        let root = probed.canonicalize().ok()?;
        let target = root.metadata().ok()?;
        let candidates: Vec<_> = directories(&root, data_dir)
            .into_iter()
            .filter_map(|path| {
                let original = OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
                    .open(&path)
                    .ok()?;
                Some((path, original))
            })
            .collect();
        if candidates.is_empty() {
            return None;
        }
        let mut separate: HashSet<_> = workspaces.into_iter().collect();
        separate.retain(|path| !possibly_shared(&target, path));
        Some(Self {
            probed: probed.to_owned(),
            separate,
            candidates,
        })
    }

    /// Recheck the actual users after inspection. Any new or unobserved
    /// workspace holds the files. Only a current file turn can spend this plan.
    pub fn detach(
        self,
        scope: &UploadRetirement<'_>,
        workspaces: &HashMap<u32, PathBuf>,
        saved: &[String],
    ) -> RetiredUploads {
        let protected = workspaces.get(&scope.closing_slot()) != Some(&self.probed)
            || scope.sibling_slots().any(|slot| {
                workspaces
                    .get(&slot)
                    .is_none_or(|dir| !self.separate.contains(dir))
            })
            || saved
                .iter()
                .any(|dir| !self.separate.contains(Path::new(dir)));
        if protected {
            return RetiredUploads::default();
        }
        RetiredUploads(
            self.candidates
                .into_iter()
                .filter_map(|(path, original)| Retired::detach(&path, original))
                .collect(),
        )
    }
}

/// Only directories already detached from a checked workspace can reach the disk worker.
#[derive(Default)]
pub struct RetiredUploads(Vec<Retired>);

impl RetiredUploads {
    pub fn discard(self) {
        for directory in self.0 {
            let _ = directory.discard();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{super::tests::Tree, *};
    use reverie_core::live_sessions::{LiveSessions, RemovalEffect, SessionCleanup};
    use std::os::unix::fs::symlink;

    fn file_turn(live: &mut LiveSessions, claim: &SessionCleanup) {
        live.begin_removal(claim, false, false).unwrap();
        let driver = live.reserve_removal_driver(claim).unwrap();
        for turn in driver.take_turns().unwrap() {
            assert!(live.authorize_removal_turn(claim, &turn));
            if turn.effect() == RemovalEffect::RemoveSessionFiles {
                return;
            }
        }
        panic!("missing file-removal turn");
    }

    fn retire(root: &Path, sibling: Option<PathBuf>, saved: &[String]) -> RetiredUploads {
        let mut live = LiveSessions::default();
        let slot = live.register(vec![1], false, Default::default()).unwrap();
        let mut paths = HashMap::from([(slot, root.to_owned())]);
        if let Some(other) = sibling {
            let second = live.register(vec![2], false, Default::default()).unwrap();
            paths.insert(second, other);
        }
        let claim = live.claim_cleanup(vec![1], true).unwrap();
        file_turn(&mut live, &claim);
        let scope = live.take_upload_retirement(&claim).unwrap();
        let observed = paths
            .values()
            .cloned()
            .chain(saved.iter().map(PathBuf::from));
        UploadInspection::inspect(root, &root.join("data"), observed)
            .unwrap()
            .detach(&scope, &paths, saved)
    }

    #[test]
    fn live_and_detached_directory_aliases_hold_both_names_until_the_last_close() {
        let tree = Tree::new();
        let root = tree.0.join("case");
        let linked = tree.0.join("current");
        let sub = root.join("sub");
        fs::create_dir_all(&sub).unwrap();
        symlink(&root, &linked).unwrap();
        for name in NAMES {
            fs::create_dir(root.join(name)).unwrap();
        }
        for alias in [root.clone(), root.join("sub/../"), linked] {
            assert!(retire(&root, Some(alias.clone()), &[]).0.is_empty());
            assert!(
                retire(&root, None, &[alias.to_str().unwrap().to_owned()])
                    .0
                    .is_empty()
            );
        }
        let retired = retire(&root, Some(sub), &[]);
        assert_eq!(retired.0.len(), 2);
        for name in NAMES {
            fs::create_dir(root.join(name)).unwrap();
            fs::write(root.join(name).join("new"), "new").unwrap();
        }
        retired.discard();
        for name in NAMES {
            assert!(root.join(name).join("new").is_file());
        }
        retire(&root, None, &[]).discard();
        assert!(NAMES.iter().all(|name| !root.join(name).exists()));
    }

    #[test]
    fn concurrent_closes_keep_files_until_both_stops_have_finished() {
        let tree = Tree::new();
        let dir = tree.0.join(NAMES[0]);
        fs::create_dir(&dir).unwrap();
        let mut live = LiveSessions::default();
        let paths = HashMap::from([1, 2].map(|id| {
            (
                live.register(vec![id], false, Default::default()).unwrap(),
                tree.0.clone(),
            )
        }));
        let inspect =
            || UploadInspection::inspect(&tree.0, &tree.0, paths.values().cloned()).unwrap();
        let (first, second) = (inspect(), inspect());
        let [a, b] = [1, 2].map(|id| live.claim_cleanup(vec![id], true).unwrap());
        file_turn(&mut live, &a);
        let scope = live.take_upload_retirement(&a).unwrap();
        assert!(scope.needs_workspace(&[2]));
        first.detach(&scope, &paths, &[]).discard();
        assert!(dir.is_dir());
        file_turn(&mut live, &b);
        let scope = live.take_upload_retirement(&b).unwrap();
        assert!(!scope.needs_workspace(&[1]));
        second.detach(&scope, &paths, &[]).discard();
        assert!(!dir.exists());
    }

    #[test]
    fn unknown_slots_and_a_changed_target_never_remove_files() {
        let tree = Tree::new();
        let dir = tree.0.join(NAMES[0]);
        fs::create_dir(&dir).unwrap();
        for closing in [tree.0.clone(), tree.0.join("changed")] {
            let mut live = LiveSessions::default();
            let slot = live.register(vec![1], false, Default::default()).unwrap();
            if closing == tree.0 {
                live.register(vec![2], false, Default::default()).unwrap();
            }
            let claim = live.claim_cleanup(vec![1], true).unwrap();
            file_turn(&mut live, &claim);
            let scope = live.take_upload_retirement(&claim).unwrap();
            UploadInspection::inspect(&tree.0, &tree.0, [])
                .unwrap()
                .detach(&scope, &HashMap::from([(slot, closing)]), &[])
                .discard();
            assert!(dir.is_dir());
        }
    }

    #[test]
    fn keeps_instance_data_below_an_alias_even_before_creation_and_skips_links() {
        let tree = Tree::new();
        let dir = tree.0.join(NAMES[0]);
        let alias = tree.0.join("alias");
        fs::create_dir(&dir).unwrap();
        symlink(&dir, &alias).unwrap();
        symlink(&dir, tree.0.join(NAMES[1])).unwrap();
        assert!(directories(&tree.0, &alias.join("missing/data")).is_empty());
        assert!(directories(&tree.0, &dir).is_empty());
        assert_eq!(directories(&tree.0, &tree.0), [dir]);
    }

    #[test]
    fn a_new_user_or_replaced_directory_after_inspection_prevents_deletion() {
        let tree = Tree::new();
        let dir = tree.0.join(NAMES[0]);
        fs::create_dir(&dir).unwrap();
        for replace in [false, true] {
            let mut live = LiveSessions::default();
            let slot = live.register(vec![1], false, Default::default()).unwrap();
            let claim = live.claim_cleanup(vec![1], true).unwrap();
            file_turn(&mut live, &claim);
            let inspection = UploadInspection::inspect(&tree.0, &tree.0, []).unwrap();
            let mut paths = HashMap::from([(slot, tree.0.clone())]);
            if replace {
                fs::rename(&dir, tree.0.join("earlier")).unwrap();
                fs::create_dir(&dir).unwrap();
            } else {
                let arrival = live.register(vec![2], false, Default::default()).unwrap();
                paths.insert(arrival, tree.0.clone());
            }
            let scope = live.take_upload_retirement(&claim).unwrap();
            inspection.detach(&scope, &paths, &[]).discard();
            assert!(dir.is_dir());
        }
    }

    #[test]
    fn worker_leaves_replacement_at_retired_name_alone() {
        let tree = Tree::new();
        fs::create_dir(tree.0.join(NAMES[0])).unwrap();
        let retired = retire(&tree.0, None, &[]);
        let private = retired.0[0].path.clone();
        fs::rename(&private, tree.0.join("original")).unwrap();
        fs::create_dir(&private).unwrap();
        retired.discard();
        assert!(private.is_dir());
    }
}
