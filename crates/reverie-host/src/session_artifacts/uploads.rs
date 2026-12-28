//! The public upload names can be reused as soon as another session registers.
//! Move a last user's directories out of those names before yielding the Office
//! thread. Recursive cleanup only receives the privately retired directories.
use super::retirement::{RetiredFiles, Selected, same_object};
use reverie_core::live_sessions::FileRetirement;
use std::{
    collections::HashSet,
    fs::Metadata,
    io,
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

fn possibly_shared(target: &Metadata, sibling: &Path) -> bool {
    match sibling.metadata() {
        Ok(other) => same_object(target, &other),
        Err(error) => error.kind() != io::ErrorKind::NotFound,
    }
}

/// The workspace and attachment identities stay pinned across the async probe.
/// No live registration is borrowed while a sibling mount answers metadata calls.
pub struct UploadInspection {
    probed: PathBuf,
    separate: HashSet<PathBuf>,
    candidates: Vec<Selected>,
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
            .filter_map(Selected::directory)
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
    pub fn detach(self, scope: &FileRetirement<'_>, saved: &[String]) -> RetiredFiles {
        let protected = scope.closing_workspace().as_deref().map(Path::new)
            != Some(self.probed.as_path())
            || scope
                .sibling_workspaces()
                .any(|dir| dir.is_none_or(|path| !self.separate.contains(Path::new(&path))))
            || saved
                .iter()
                .any(|dir| !self.separate.contains(Path::new(dir)));
        if protected {
            return RetiredFiles::default();
        }
        RetiredFiles(
            self.candidates
                .into_iter()
                .filter_map(Selected::detach)
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        super::tests::{Tree, file_turn, register},
        *,
    };
    use reverie_core::live_sessions::LiveSessions;
    use std::{fs, os::unix::fs::symlink};

    fn retire(root: &Path, sibling: Option<PathBuf>, saved: &[String]) -> RetiredFiles {
        let mut live = LiveSessions::default();
        register(&mut live, 1, Some(root));
        if let Some(other) = sibling {
            register(&mut live, 2, Some(&other));
        }
        let claim = live.claim_cleanup(vec![1], true).unwrap();
        file_turn(&mut live, &claim);
        let observed = live
            .upload_workspaces()
            .map(PathBuf::from)
            .chain(saved.iter().map(PathBuf::from));
        let inspection = UploadInspection::inspect(root, &root.join("data"), observed).unwrap();
        let selection = live.select_session_files(&claim, root.to_str()).unwrap();
        let scope = live.take_file_retirement(&claim, &selection).unwrap();
        inspection.detach(&scope, saved)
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
    fn missing_probe_does_not_release_shared_files_to_a_concurrent_close() {
        let tree = Tree::new();
        let dir = tree.0.join(NAMES[0]);
        fs::create_dir(&dir).unwrap();
        let mut live = LiveSessions::default();
        for id in [1, 2] {
            register(&mut live, id, Some(&tree.0));
        }
        let inspection = UploadInspection::inspect(
            &tree.0,
            &tree.0,
            live.upload_workspaces().map(PathBuf::from),
        )
        .unwrap();
        let [a, b] = [1, 2].map(|id| live.claim_cleanup(vec![id], true).unwrap());
        file_turn(&mut live, &a);
        let selection = live.select_session_files(&a, None).unwrap();
        assert!(selection.workspace().is_none());
        live.take_file_retirement(&a, &selection).unwrap();
        file_turn(&mut live, &b);
        let selection = live.select_session_files(&b, tree.0.to_str()).unwrap();
        let scope = live.take_file_retirement(&b, &selection).unwrap();
        assert!(scope.needs_workspace(&[1]));
        inspection.detach(&scope, &[]).discard();
        assert!(dir.is_dir());
    }

    #[test]
    fn concurrent_closes_keep_files_until_both_stops_have_finished() {
        let tree = Tree::new();
        let dir = tree.0.join(NAMES[0]);
        fs::create_dir(&dir).unwrap();
        let mut live = LiveSessions::default();
        register(&mut live, 1, Some(&tree.0));
        register(&mut live, 2, Some(&tree.0));
        let inspect = || {
            UploadInspection::inspect(
                &tree.0,
                &tree.0,
                live.upload_workspaces().map(PathBuf::from),
            )
            .unwrap()
        };
        let (first, second) = (inspect(), inspect());
        let [a, b] = [1, 2].map(|id| live.claim_cleanup(vec![id], true).unwrap());
        file_turn(&mut live, &a);
        let selection = live.select_session_files(&a, tree.0.to_str()).unwrap();
        let scope = live.take_file_retirement(&a, &selection).unwrap();
        assert!(scope.needs_workspace(&[2]));
        first.detach(&scope, &[]).discard();
        assert!(dir.is_dir());
        file_turn(&mut live, &b);
        let selection = live.select_session_files(&b, tree.0.to_str()).unwrap();
        let scope = live.take_file_retirement(&b, &selection).unwrap();
        assert!(!scope.needs_workspace(&[1]));
        second.detach(&scope, &[]).discard();
        assert!(!dir.exists());
    }

    #[test]
    fn unknown_slots_and_a_changed_target_never_remove_files() {
        let tree = Tree::new();
        let dir = tree.0.join(NAMES[0]);
        fs::create_dir(&dir).unwrap();
        for closing in [tree.0.clone(), tree.0.join("changed")] {
            let mut live = LiveSessions::default();
            register(&mut live, 1, Some(&closing));
            if closing == tree.0 {
                register(&mut live, 2, None);
            }
            let claim = live.claim_cleanup(vec![1], true).unwrap();
            file_turn(&mut live, &claim);
            let selection = live.select_session_files(&claim, tree.0.to_str()).unwrap();
            let scope = live.take_file_retirement(&claim, &selection).unwrap();
            UploadInspection::inspect(&tree.0, &tree.0, [])
                .unwrap()
                .detach(&scope, &[])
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
            register(&mut live, 1, Some(&tree.0));
            let claim = live.claim_cleanup(vec![1], true).unwrap();
            file_turn(&mut live, &claim);
            let inspection = UploadInspection::inspect(&tree.0, &tree.0, []).unwrap();
            if replace {
                fs::rename(&dir, tree.0.join("earlier")).unwrap();
                fs::create_dir(&dir).unwrap();
            } else {
                register(&mut live, 2, Some(&tree.0));
            }
            let selection = live.select_session_files(&claim, tree.0.to_str()).unwrap();
            let scope = live.take_file_retirement(&claim, &selection).unwrap();
            inspection.detach(&scope, &[]).discard();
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
