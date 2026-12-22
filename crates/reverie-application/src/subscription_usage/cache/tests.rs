use super::*;
use crate::{subscription_usage::Status, test_process::fixture_directory};

fn query(path: PathBuf) -> Query {
    Query {
        codex_binary: Some(path.join("missing-codex")),
        profile: Selection {
            id: "named-account".into(),
            provider: Provider::Openai,
            config_dir: path,
        },
        version: "test".into(),
    }
}

#[test]
fn retries_login_failures_after_fifteen_seconds_and_preserves_claude_quota_budget() {
    let query = query(PathBuf::from("/unused"));
    let start = Instant::now();
    let cases = [
        (Provider::Openai, "signed-in", None, 15),
        (Provider::Anthropic, "signed-out", None, 15),
        (Provider::Anthropic, "error", None, 15),
        (Provider::Anthropic, "unavailable", None, 15),
        (Provider::Anthropic, "signed-in", None, 300),
        (Provider::Anthropic, "signed-in", Some("rate limited"), 300),
    ];
    for (provider, auth_state, usage_error, seconds) in cases {
        let mut query = query.clone();
        query.profile.provider = provider;
        let row = Stored {
            query,
            credential: Credential::Missing,
            report: Arc::new(Reading {
                status: Status::Unavailable,
                auth_state,
                updated_at: 0,
                usage: None,
                usage_error,
            }),
            collection: start,
        };
        let until = start + Duration::from_secs(seconds);
        assert!(row.fresh_at(until - Duration::from_millis(1)));
        assert!(!row.fresh_at(until));
    }
}

#[tokio::test]
async fn coalesces_reads_and_recognizes_new_or_replaced_credentials() {
    let root = fixture_directory("subscription-cache");
    let query = query(root.clone());
    let cache = Cache::default();
    let (one, two) = tokio::join!(
        cache.read(query.clone(), false),
        cache.read(query.clone(), false)
    );
    let (one, two) = (one.unwrap(), two.unwrap());
    assert!(Arc::ptr_eq(&one, &two));
    assert!(matches!(one.status, Status::SignedOut));

    let path = root.join(query.profile.provider.credential());
    fs::write(&path, "credential-test-only").unwrap();
    let logged = cache.read(query.clone(), true).await.unwrap();
    assert!(!Arc::ptr_eq(&one, &logged));
    assert!(matches!(logged.status, Status::Unavailable));
    assert_eq!(logged.auth_state, "unavailable");
    assert!(logged.usage.is_none());
    assert!(
        !serde_json::to_string(&*logged)
            .unwrap()
            .contains("credential-test-only")
    );

    fs::rename(&path, root.join("moved")).unwrap();
    fs::write(&path, "credential-test-only").unwrap();
    let replaced = cache.read(query, true).await.unwrap();
    assert!(!Arc::ptr_eq(&logged, &replaced));
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn page_reads_return_a_stale_report_and_waiting_reads_share_its_refresh() {
    let root = fixture_directory("subscription-page");
    let query = query(root.clone());
    let cache = Cache::default();
    let first = cache.read(query.clone(), false).await.unwrap();
    let slot = cache.slot(&query.profile.id).unwrap();
    slot.cached.lock().unwrap().as_mut().unwrap().collection -= Duration::from_secs(15);

    let page = cache.read(query.clone(), true).await.unwrap();
    assert!(Arc::ptr_eq(&first, &page));
    let (one, two) = tokio::join!(
        cache.read(query.clone(), false),
        cache.read(query.clone(), false)
    );
    let (one, two) = (one.unwrap(), two.unwrap());
    assert!(!Arc::ptr_eq(&first, &one));
    assert!(Arc::ptr_eq(&one, &two));

    let mut selected = query;
    selected.profile.config_dir = root.join("other");
    let current = cache.read(selected, true).await.unwrap();
    assert!(!Arc::ptr_eq(&one, &current));
    fs::remove_dir_all(root).unwrap();
}
