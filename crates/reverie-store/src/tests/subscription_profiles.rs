use super::*;
use crate::subscription_profiles::{Update, UpdateError, update};
use reverie_contracts::subscription_profiles_v1::FILE_NAME;

#[test]
fn a_failed_sync_reports_uncertainty_with_the_published_catalogue_intact() {
    let tree = Tree::new();
    let file = tree.root.join(FILE_NAME);
    inject(|point, _| {
        if point == Point::DirectorySync {
            Err(injected())
        } else {
            Ok(())
        }
    });
    let failure = update(&tree.root, |profiles| {
        assert!(profiles.is_none());
        Update::Write(Vec::new(), ())
    })
    .unwrap_err();
    assert!(matches!(failure, UpdateError::Store(error) if error.is_uncertain()));
    faults::reset();
    assert_eq!(fs::read(&file).unwrap(), b"[]\n");
    update(&tree.root, |profiles| {
        assert_eq!(profiles, Some(Vec::new()));
        Update::Keep(())
    })
    .unwrap();
    assert_eq!(fs::read(file).unwrap(), b"[]\n");
}

#[test]
fn refuses_mutating_a_linked_catalogue_and_keeps_its_target() {
    let tree = Tree::new();
    let linked = tree.root.join(FILE_NAME);
    tree.write(b"[]\n");
    std::os::unix::fs::symlink(tree.data(), &linked).unwrap();
    assert!(update::<()>(&tree.root, |_| panic!("linked data reached mutation")).is_err());
    assert!(linked.is_symlink());
    assert_eq!(fs::read(tree.data()).unwrap(), b"[]\n");
}
