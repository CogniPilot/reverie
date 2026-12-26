use super::Tree;
use crate::hook_secret::HookSecret;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
};

#[test]
fn initializes_once_and_loads_the_same_credential_with_private_permissions() {
    let tree = Tree::new();
    let secret = HookSecret::load_or_create(&tree.root).unwrap();
    let path = tree.root.join("hook-secret");
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(secret.value().len(), 64);
    assert!(
        secret.matches(
            HookSecret::load_or_create(&tree.root)
                .unwrap()
                .value()
                .as_bytes()
        )
    );
    assert!(!secret.matches(b"incorrect"));
}

#[test]
fn preserves_installed_bytes_and_refuses_a_linked_replacement() {
    let tree = Tree::new();
    let path = tree.root.join("hook-secret");
    let bytes = b" installed-test-token\n";
    fs::write(&path, bytes).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(
        HookSecret::load_or_create(&tree.root)
            .unwrap()
            .matches(b"installed-test-token")
    );
    assert_eq!(fs::read(&path).unwrap(), bytes);
    let original = tree.root.join("original");
    fs::rename(&path, &original).unwrap();
    symlink(&original, &path).unwrap();
    assert!(HookSecret::load_or_create(&tree.root).is_err());
    assert_eq!(fs::read(&original).unwrap(), bytes);
}
