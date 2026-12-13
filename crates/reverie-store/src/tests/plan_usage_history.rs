use super::{Point, Tree, faults, fs, inject, injected};
use crate::plan_usage_history::refresh;
use reverie_contracts::plan_usage_history_v1::{FILE, History, MARKS_FILE, Observation, Request};
use std::{fs::File, os::unix::fs::PermissionsExt, path::Path, time::SystemTime};

fn request(root: &Path, at: u64, observations: Vec<Observation>) -> Request {
    Request {
        root: root.to_str().unwrap().into(),
        at: at.into(),
        observations,
        pending: History::new(),
        forecasts: Vec::new(),
        move_impact: None,
    }
}

fn provider(account: &str, weekly: u64) -> Observation {
    Observation::Provider {
        account: account.into(),
        weekly: weekly.into(),
        reset_at: None,
    }
}

#[test]
fn concurrent_refreshes_keep_each_accounts_samples() {
    let tree = Tree::new();
    std::thread::scope(|scope| {
        for account in ["primary", "secondary"] {
            let root = &tree.root;
            scope.spawn(move || {
                let receipt = refresh(request(root, 600_000, vec![provider(account, 23)]));
                assert!(receipt.saved, "{:?}", receipt.error_code);
                assert_eq!(receipt.error_code, None);
            });
        }
    });
    let file = tree.root.join(FILE);
    let history: History = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(history.len(), 2);
    for samples in history.values() {
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].weekly.as_u64(), Some(23));
    }
    assert_eq!(
        fs::metadata(file).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn lock_metadata_refresh_keeps_the_same_private_inode() {
    let tree = Tree::new();
    let lock = tree.root.join("plan-usage-history.lock");
    let mut checked = false;
    inject(move |point, _| {
        if point == Point::BeforeLockPathCheck && !checked {
            File::open(&lock)
                .unwrap()
                .set_modified(SystemTime::UNIX_EPOCH)
                .unwrap();
            checked = true;
        }
        Ok(())
    });
    let receipt = refresh(request(&tree.root, 600_000, vec![provider("primary", 23)]));
    assert!(receipt.saved, "{:?}", receipt.error_code);
}

#[test]
fn retries_an_uncertain_write_without_duplicating_its_samples() {
    let tree = Tree::new();
    inject(|point, _| {
        if point == Point::DirectorySync {
            Err(injected())
        } else {
            Ok(())
        }
    });
    let first = refresh(request(&tree.root, 600_000, vec![provider("primary", 23)]));
    assert_eq!(
        first.error_code,
        Some("COMMIT_OUTCOME_UNCERTAIN_RETAIN_EVIDENCE")
    );
    assert!(!first.saved);
    assert!(tree.root.join(FILE).is_file());

    faults::reset();
    let mut retry = request(&tree.root, 660_000, vec![]);
    retry.pending = first.pending;
    let second = refresh(retry);
    assert!(second.saved);
    assert!(second.pending.is_empty());
    assert_eq!(second.history.unwrap()["primary"].len(), 1);
}

#[test]
fn preserves_existing_fields_and_marks_exact_points_within_retention() {
    let tree = Tree::new();
    let now = 9 * 24 * 3_600_000;
    let marker = now - 600_000;
    let bytes = format!(
        r#"{{"primary":[{{"at":0,"weekly":2}},{{"at":{marker},"weekly":20,"resetAt":700000000,"label":"old"}}]}}"#
    );
    fs::write(tree.root.join(FILE), bytes).unwrap();
    fs::write(
        tree.root.join(MARKS_FILE),
        format!(r#"[{{"account":"primary","at":{marker}.0}}]"#),
    )
    .unwrap();
    let receipt = refresh(request(&tree.root, now, vec![provider("primary", 25)]));
    let data = receipt.history.unwrap();
    let samples = &data["primary"];
    assert_eq!(samples.len(), 2);
    assert_eq!(samples[0].at.as_u64(), Some(marker));
    assert_eq!(samples[0].misattributed, Some(true));
    assert_eq!(
        samples[0].reset_at.as_ref().unwrap().as_u64(),
        Some(700_000_000)
    );
    assert_eq!(samples[0].extensions["label"], "old");
    assert_eq!(samples[1].weekly.as_u64(), Some(25));
}
