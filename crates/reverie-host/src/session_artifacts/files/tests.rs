use super::*;
use crate::session_artifacts::tests::{Tree, file_turn, register};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    time::{Duration, SystemTime},
};

fn roots(tree: &Tree, worker: bool) -> FileLocations {
    FileLocations {
        data: tree.0.join("data"),
        cache: tree.0.join("cache"),
        worker,
    }
}

fn stopped(live: &mut LiveSessions) -> SessionCleanup {
    let id = u16::from(b's');
    register(live, id, None);
    let claim = live.claim_cleanup(vec![id], true).unwrap();
    file_turn(live, &claim);
    claim
}

fn prepare(roots: &FileLocations) -> (PathBuf, PathBuf) {
    let model = roots.model_directory("s").unwrap();
    fs::create_dir_all(&model).unwrap();
    fs::write(model.join("private"), "old").unwrap();
    fs::create_dir_all(&roots.cache).unwrap();
    let preamble = preamble::path(&roots.cache, "s").unwrap();
    fs::write(&preamble, "old").unwrap();
    (model, preamble)
}

#[test]
fn retired_names_can_be_reused_before_the_worker_runs() {
    for worker in [true, false] {
        let tree = Tree::new();
        let roots = roots(&tree, worker);
        let (model, preamble) = prepare(&roots);
        let mut live = LiveSessions::default();
        let claim = stopped(&mut live);
        let selection = live.select_session_files(&claim, None).unwrap();
        let inspection = FileInspection::inspect(selection, &roots, []);
        let retired = inspection
            .retire(&mut live, &claim, |_| panic!("no workspace"))
            .unwrap();
        assert!(!model.exists());
        assert!(!preamble.exists());
        fs::create_dir(&model).unwrap();
        fs::write(&preamble, "next").unwrap();
        retired.discard();
        assert!(model.is_dir());
        assert_eq!(fs::read_to_string(preamble).unwrap(), "next");
        assert_eq!(fs::read_dir(model.parent().unwrap()).unwrap().count(), 1);
    }
}

#[test]
fn provider_cleanup_uses_only_the_current_sessions_model_directory() {
    let tree = Tree::new();
    let roots = roots(&tree, false);
    let (model, preamble) = prepare(&roots);
    let sibling = roots.model_directory("other").unwrap();
    fs::create_dir(&sibling).unwrap();
    roots.retire_model("s", &sibling).discard();
    assert!(sibling.is_dir());
    assert!(model.join("private").is_file());
    let retired = roots.retire_model("s", &model);
    assert!(!model.exists());
    fs::create_dir(&model).unwrap();
    retired.discard();
    assert!(model.is_dir());
    assert!(preamble.is_file());
    assert!(sibling.is_dir());
}

#[test]
fn replacement_during_inspection_is_left_in_place() {
    let tree = Tree::new();
    let roots = roots(&tree, true);
    let (model, preamble) = prepare(&roots);
    let mut live = LiveSessions::default();
    let claim = stopped(&mut live);
    let selection = live.select_session_files(&claim, None).unwrap();
    let inspection = FileInspection::inspect(selection, &roots, []);
    fs::rename(&model, tree.0.join("old")).unwrap();
    fs::create_dir(&model).unwrap();
    fs::remove_file(&preamble).unwrap();
    fs::write(&preamble, "next").unwrap();
    inspection
        .retire(&mut live, &claim, |_| None)
        .unwrap()
        .discard();
    assert!(model.is_dir());
    assert_eq!(fs::read_to_string(preamble).unwrap(), "next");
}

#[test]
fn invalidated_registration_keeps_private_files_even_when_names_are_unchanged() {
    let tree = Tree::new();
    let roots = roots(&tree, false);
    let (model, preamble) = prepare(&roots);
    let mut live = LiveSessions::default();
    let claim = stopped(&mut live);
    let selection = live.select_session_files(&claim, None).unwrap();
    let inspection = FileInspection::inspect(selection, &roots, []);
    assert!(live.release_cleanup(&claim));
    assert!(inspection.retire(&mut live, &claim, |_| None).is_none());
    assert!(model.join("private").exists());
    assert!(preamble.exists());
}

#[test]
fn no_session_name_or_link_can_redirect_model_cleanup() {
    let tree = Tree::new();
    let roots = roots(&tree, true);
    for id in [
        "",
        ".",
        "..",
        "/other",
        "nested/item",
        "dir\\item",
        "bad\0end",
    ] {
        assert!(roots.model_directory(id).is_err());
        assert!(preamble::path(&roots.cache, id).is_err());
    }
    let outside = tree.0.join("outside");
    fs::create_dir_all(outside.join(".custom-models/s")).unwrap();
    fs::create_dir(&roots.data).unwrap();
    symlink(&outside, roots.data.join("accounts")).unwrap();
    assert!(roots.inspect_model("s").is_none());
    fs::remove_file(roots.data.join("accounts")).unwrap();
    let models = roots.data.join("accounts/.custom-models");
    fs::create_dir_all(&models).unwrap();
    symlink(&outside, models.join("s")).unwrap();
    assert!(roots.inspect_model("s").is_none());
}

#[test]
fn fresh_seed_replaces_hard_links_and_only_old_unclaimed_entries_are_pruned() {
    let tree = Tree::new();
    let roots = roots(&tree, false);
    let original = tree.0.join("original");
    let source = tree.0.join("packaged");
    fs::write(&original, "unrelated").unwrap();
    fs::write(&source, "package").unwrap();
    fs::create_dir(&roots.cache).unwrap();
    let path = preamble::path(&roots.cache, "s").unwrap();
    fs::hard_link(&original, &path).unwrap();
    preamble::seed(&roots.cache, "s", &source).unwrap();
    assert_eq!(fs::read_to_string(&original).unwrap(), "unrelated");
    assert_eq!(fs::read_to_string(&path).unwrap(), "package");
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    let now = SystemTime::now();
    let later = now + Duration::from_secs(8 * 24 * 3600);
    let linked = preamble::path(&roots.cache, "other").unwrap();
    symlink(&original, &linked).unwrap();
    assert_eq!(preamble::prune(&roots.cache, &Default::default(), now), 0);
    assert_eq!(
        preamble::prune(&roots.cache, &["s".into()].into(), later),
        0
    );
    assert_eq!(preamble::prune(&roots.cache, &Default::default(), later), 1);
    assert_eq!(preamble::prune(&roots.cache, &Default::default(), later), 0);
    assert!(!path.exists());
    assert!(linked.is_symlink());
}
