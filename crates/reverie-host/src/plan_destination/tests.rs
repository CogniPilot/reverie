use super::*;
use serde_json::json;
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::PathBuf,
};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let directory = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "plan-destination-{}",
            reverie_store::worker_storage::instruction_temporary_name().unwrap()
        ));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        let fixture = Self(directory);
        let path = fixture.credential();
        fs::write(&path, "{}").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        fixture
    }

    fn credential(&self) -> PathBuf {
        self.0.join("auth.json")
    }

    fn selection(&self, label: &str) -> AccountSelection {
        AccountSelection::parse(
            &json!({
                "id":"target",
                "provider":"openai",
                "configDir":self.0,
                "realDir":self.0,
                "profile":{"label":label},
            })
            .to_string(),
        )
        .unwrap()
    }

    fn pending(&self, status: &str) -> Pending {
        let snapshot = Snapshot::capture(self.selection("original")).unwrap();
        let mut command = Command::new("printf");
        command.args(["%s", status]);
        let capture = Capture::start(command, None, TIMEOUT, [OUTPUT_LIMIT; 2]).unwrap();
        Pending {
            snapshot,
            provider: Provider::Openai,
            capture,
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[tokio::test]
async fn verifies_only_the_stock_status_and_the_same_catalogue_account() {
    let fixture = Fixture::new();
    let ok = fixture
        .pending("Logged in using a synthetic account\n")
        .finish()
        .await
        .unwrap();
    assert_eq!(
        ok.seal(Some(fixture.selection("original")))
            .map(|result| result.mode()),
        Ok("codex"),
    );
    let changed = fixture
        .pending("Logged in using a synthetic account\n")
        .finish()
        .await
        .unwrap();
    assert!(matches!(
        changed.seal(Some(fixture.selection("renamed profile"))),
        Err(Failure::Changed)
    ));
    for output in [
        "Not logged in",
        "audit: previously logged in",
        "Logged in\nNot logged in",
    ] {
        assert!(matches!(
            fixture.pending(output).finish().await,
            Err(Failure::NotSignedIn)
        ));
    }
}

#[tokio::test]
async fn refuses_credential_rotation_before_or_after_observing_provider_login() {
    let fixture = Fixture::new();
    let pending = fixture.pending("Logged in");
    fs::write(fixture.credential(), r#"{"rotated":1}"#).unwrap();
    assert!(matches!(pending.finish().await, Err(Failure::Changed)));
    let confirmed = fixture.pending("Logged in").finish().await.unwrap();
    fs::write(fixture.credential(), r#"{"rotated":2}"#).unwrap();
    assert!(matches!(
        confirmed.seal(Some(fixture.selection("original"))),
        Err(Failure::Changed)
    ));
}

#[tokio::test]
async fn sealed_login_matches_only_the_exact_live_reservation() {
    let fixture = Fixture::new();
    let pending = fixture.pending("Logged in");
    let digest = pending
        .snapshot
        .descriptor()
        .unwrap()
        .snapshot_digest()
        .to_owned();
    let verified = pending
        .finish()
        .await
        .unwrap()
        .seal(Some(fixture.selection("original")))
        .unwrap();
    assert_eq!(
        verified.require_selection(Some(&fixture.selection("original"))),
        Ok(())
    );
    assert_eq!(
        verified.require_selection(Some(&fixture.selection("changed"))),
        Err(Failure::Changed)
    );
    assert_eq!(
        verified.require_reservation("target", "openai", &digest),
        Ok(())
    );
    assert_eq!(
        verified.require_current(Some(&fixture.selection("original"))),
        Ok(())
    );
    for (account, provider, hash) in [
        ("other", "openai", digest.as_str()),
        ("target", "anthropic", digest.as_str()),
        ("target", "openai", "replacement"),
    ] {
        assert_eq!(
            verified.require_reservation(account, provider, hash),
            Err(Failure::Changed)
        );
    }
    fs::write(fixture.credential(), r#"{"rotated":true}"#).unwrap();
    assert_eq!(
        verified.require_reservation("target", "openai", &digest),
        Err(Failure::Changed)
    );
    assert_eq!(
        verified.require_current(Some(&fixture.selection("original"))),
        Err(Failure::Changed)
    );
}
