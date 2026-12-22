use super::*;
use std::{
    fs,
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir()
            .join(reverie_store::worker_storage::instruction_temporary_name().unwrap());
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }

    fn write(&self, contents: &[u8]) {
        fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(self.0.join("plan-agent-cost-history.json"))
            .unwrap()
            .write_all(contents)
            .unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn first_reports_are_serialized_and_older_company_samples_survive_restart() {
    let fixture = Fixture::new();
    fixture.write(br#"{"saved":[{"at":10000,"cost":1.25}]}"#);
    let store = Service::start(fixture.0.clone()).unwrap();
    let first = store.record("first".into(), 2.5, Some(60_000.0)).unwrap();
    let second = store.record("second".into(), 3.5, Some(60_000.0)).unwrap();
    first.await.unwrap().unwrap();
    second.await.unwrap().unwrap();
    store
        .record("second".into(), 100.0, Some(59_000.0))
        .unwrap()
        .await
        .unwrap()
        .unwrap();
    store
        .record("first".into(), f64::NAN, Some(60_100.0))
        .unwrap()
        .await
        .unwrap()
        .unwrap();
    store.flush().unwrap().await.unwrap().unwrap();
    let reopened = Service::start(fixture.0.clone()).unwrap();
    let costs = reopened.snapshot().unwrap().await.unwrap().unwrap();
    assert_eq!(costs["saved"][0].cost, 1.25);
    assert_eq!(costs["first"][0].cost, 2.5);
    assert_eq!(costs["second"][0].cost, 3.5);
}

#[tokio::test]
async fn reports_merge_under_the_store_lock_and_do_not_replace_damaged_history() {
    let fixture = Fixture::new();
    let first = Service::start(fixture.0.clone()).unwrap();
    let second = Service::start(fixture.0.clone()).unwrap();
    first.snapshot().unwrap().await.unwrap().unwrap();
    second.snapshot().unwrap().await.unwrap().unwrap();
    let a = first.record("a".into(), 2.0, Some(50_000.0)).unwrap();
    let b = second.record("b".into(), 1.5, Some(50_100.0)).unwrap();
    a.await.unwrap().unwrap();
    b.await.unwrap().unwrap();
    let data = plan_cost::read(&fixture.0).unwrap().unwrap();
    assert_eq!(data.len(), 2);

    fixture.write(b"damaged");
    first
        .record("b".into(), 3.0, Some(115_000.0))
        .unwrap()
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(
        fs::read(fixture.0.join("plan-agent-cost-history.json")).unwrap(),
        b"damaged"
    );
    fixture.write(br#"{"restored":[{"at":110000,"cost":4}]}"#);
    first.flush().unwrap().await.unwrap().unwrap();
    let data = plan_cost::read(&fixture.0).unwrap().unwrap();
    assert_eq!(data["restored"][0].cost, 4.0);
    assert_eq!(data["b"][0].cost, 3.0);
}
