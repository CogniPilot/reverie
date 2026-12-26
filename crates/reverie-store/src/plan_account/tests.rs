use super::*;
use crate::faults;
use std::{
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
};

struct Fixture {
    root: PathBuf,
    login: PathBuf,
}

const AUTH: &str = r#"{"fixture":"account"}"#;

impl Fixture {
    fn new() -> Self {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("rv-account-{}", private_fs::random_uuid().unwrap()));
        let login = root.join("login");
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&login)
            .unwrap();
        let fixture = Self { root, login };
        fixture.write(&fixture.credential(), AUTH);
        fixture
    }

    fn selection(&self) -> AccountSelection {
        AccountSelection::parse(
            &json!({
                "id": "claude",
                "provider": "anthropic",
                "configDir": self.login,
                "realDir": self.login,
                "isDefault": false,
                "profile": {"id": "claude", "label": "Claude"},
            })
            .to_string(),
        )
        .unwrap()
    }

    fn credential(&self) -> PathBuf {
        self.login.join(".credentials.json")
    }

    fn write(&self, path: &Path, contents: &str) {
        fs::write(path, contents).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    fn held_paths(&self) -> Vec<PathBuf> {
        fs::read_dir("/proc/self/fd")
            .unwrap()
            .flatten()
            .filter_map(|entry| fs::read_link(entry.path()).ok())
            .filter(|path| path.starts_with(&self.root))
            .collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        faults::reset();
        fs::remove_dir_all(&self.root).unwrap();
    }
}

#[test]
fn sticky_revocation_refuses_identical_credentials_restored_after_replacement() {
    let fixture = Fixture::new();
    let mut snapshot = Snapshot::capture(fixture.selection()).unwrap();
    assert_eq!(snapshot.auth_text().unwrap(), AUTH);
    let original = fixture.login.join("prior");
    fs::rename(fixture.credential(), &original).unwrap();
    fixture.write(&fixture.credential(), AUTH);
    assert!(snapshot.auth_text().is_err());
    fs::rename(original, fixture.credential()).unwrap();
    assert!(snapshot.require().is_err());
    snapshot.close().unwrap();
}

#[test]
fn confirmed_close_attempts_both_fds_and_consumes_the_snapshot_on_a_lost_acknowledgement() {
    for role in [CloseRole::Data, CloseRole::Store] {
        let fixture = Fixture::new();
        let mut snapshot = Snapshot::capture(fixture.selection()).unwrap();
        assert_eq!(fixture.held_paths().len(), 2);
        faults::STATE.with(|state| state.borrow_mut().close = Some(role));
        assert!(snapshot.close().unwrap_err().has_unconfirmed_close());
        assert!(fixture.held_paths().is_empty());
        assert!(snapshot.auth_text().is_err());
        faults::STATE.with(|state| state.borrow_mut().close = Some(role));
        assert!(snapshot.close().is_err());
        faults::STATE.with(|state| assert_eq!(state.borrow().close, Some(role)));
    }
}

#[test]
fn initialization_reports_cleanup_uncertainty_and_releases_both_files() {
    let fixture = Fixture::new();
    fixture.write(&fixture.credential(), "[false]");
    faults::STATE.with(|state| state.borrow_mut().close = Some(CloseRole::Data));
    let Err(error) = Snapshot::capture(fixture.selection()) else {
        panic!("array credential accepted");
    };
    assert!(error.has_unconfirmed_close());
    assert!(fixture.held_paths().is_empty());
}
