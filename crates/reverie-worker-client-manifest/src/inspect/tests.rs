use super::*;
use crate::{Entry, NODE_MAJOR};
use std::{
    os::unix::fs::{DirBuilderExt, PermissionsExt, symlink},
    sync::atomic::{AtomicU64, Ordering},
};

static SERIAL: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    root: PathBuf,
    digest: String,
}

fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

impl Fixture {
    fn new() -> Self {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!(
                "reverie-capsule-test-{}-{}",
                std::process::id(),
                SERIAL.fetch_add(1, Ordering::Relaxed)
            ));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        fs::create_dir(root.join("bin")).unwrap();
        let files = [
            ("bin/node", 0o555),
            ("bin/reverie", 0o555),
            ("bin/reverie.mjs", 0o444),
            ("claude-hooks.json", 0o444),
        ]
        .into_iter()
        .map(|(name, mode)| {
            let path = root.join(name);
            fs::write(&path, name.as_bytes()).unwrap();
            chmod(&path, mode);
            Entry {
                path: name.into(),
                sha256: format!("{:x}", Sha256::digest(name.as_bytes())),
                bytes: name.len() as u64,
                mode,
            }
        })
        .collect();
        let manifest = Manifest::encode(files).unwrap();
        let file = root.join("manifest.json");
        fs::write(&file, &manifest).unwrap();
        chmod(&file, 0o444);
        chmod(&root.join("bin"), 0o555);
        chmod(&root, 0o555);
        Self {
            root,
            digest: format!("{:x}", Sha256::digest(&manifest)),
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        chmod(&self.root, 0o700);
        chmod(&self.root.join("bin"), 0o700);
        let _removed = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn checks_real_files_and_reports_the_actual_capsule_owner() {
    let fixture = Fixture::new();
    let result = inspect(&fixture.root, &fixture.digest).unwrap();
    result.current().unwrap();
    let readback = result.readback(NODE_MAJOR);
    assert_eq!(
        readback.owner_uid,
        fs::metadata(&fixture.root).unwrap().uid()
    );
    assert_eq!(readback.files_checked, 4);
    assert_eq!(readback.manifest_digest, fixture.digest);
    assert!(result.require_installed().is_err());
}

#[test]
fn refuses_equal_length_mutation_and_the_wrong_manifest() {
    let fixture = Fixture::new();
    assert_eq!(
        inspect(&fixture.root, &"0".repeat(64)).err(),
        Some(Error::ManifestDiffers)
    );
    let path = fixture.root.join("bin/reverie.mjs");
    chmod(&path, 0o600);
    fs::write(&path, "x".repeat("bin/reverie.mjs".len())).unwrap();
    chmod(&path, 0o444);
    assert_eq!(
        inspect(&fixture.root, &fixture.digest).err(),
        Some(Error::ArtifactDiffers)
    );
}

#[test]
fn refuses_changed_descriptor_identity_even_with_identical_bytes() {
    let fixture = Fixture::new();
    let result = inspect(&fixture.root, &fixture.digest).unwrap();
    let path = fixture.root.join("bin/node");
    let backup = path.with_extension("old");
    chmod(&fixture.root.join("bin"), 0o700);
    fs::rename(&path, &backup).unwrap();
    fs::copy(&backup, &path).unwrap();
    chmod(&fixture.root.join("bin"), 0o555);
    assert_eq!(result.current().err(), Some(Error::PathChanged));
    chmod(&fixture.root.join("bin"), 0o700);
    fs::remove_file(&path).unwrap();
    symlink(&backup, &path).unwrap();
    chmod(&fixture.root.join("bin"), 0o555);
    assert_eq!(
        inspect(&fixture.root, &fixture.digest).err(),
        Some(Error::PathChanged)
    );
}
