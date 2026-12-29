use super::*;
use crate::test_process::fixture_directory;
use serde_json::Value;
use std::{
    fs,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

const CREATED: &str = include_str!("../../../tests/fixtures/mux-sessions/created.json");
const CHANGED: &str = include_str!("../../../tests/fixtures/mux-sessions/changed.json");

struct Saved {
    root: PathBuf,
    publisher: MetadataPublisher,
}

impl Saved {
    fn new(label: &str) -> Self {
        let root = fixture_directory(label);
        Self {
            publisher: MetadataPublisher::new(&root.join("mux-sessions.json")).unwrap(),
            root,
        }
    }

    fn file(&self) -> Option<String> {
        fs::read_to_string(self.root.join("mux-sessions.json")).ok()
    }

    fn status(&self) -> Value {
        serde_json::to_value(self.publisher.status()).unwrap()
    }
}

impl Drop for Saved {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[tokio::test]
async fn the_file_holds_the_requested_document_byte_for_byte_and_the_newest_wins() {
    crate::test_process::owning_case!(
        the_file_holds_the_requested_document_byte_for_byte_and_the_newest_wins
    );
    let saved = Saved::new("mux-metadata-write");
    assert_eq!(saved.status()["kind"], "no-hold-observed");
    saved.publisher.request(Some(CREATED.into()));
    assert_eq!(saved.publisher.flush().await, Ok(()));
    assert_eq!(saved.file().as_deref(), Some(CREATED));

    // Requests made while a write is in flight are not queued one behind the other.
    for _ in 0..20 {
        saved.publisher.request(Some(CREATED.into()));
    }
    saved.publisher.request(Some(CHANGED.into()));
    assert_eq!(saved.publisher.flush().await, Ok(()));
    assert_eq!(saved.file().as_deref(), Some(CHANGED));
    assert_eq!(saved.status()["kind"], "no-hold-observed");
    assert!(saved.publisher.resource_id().starts_with("mux-metadata:"));
}

#[tokio::test]
async fn an_old_idle_notice_cannot_acknowledge_a_newer_write() {
    let saved = Saved::new("mux-metadata-idle");
    let publisher = &saved.publisher;
    publisher.request(Some(CREATED.into()));
    // The previous drain released the writer, then sent its last idle notice
    // after the new drain had started. No task has yielded to the writer yet.
    publisher
        .0
        .changed
        .send_modify(|(_, running)| *running = false);
    tokio::select! {
        biased;
        outcome = publisher.flush() => panic!("acknowledged an active write: {outcome:?}"),
        () = std::future::ready(()) => {}
    }
    assert_eq!(publisher.flush().await, Ok(()));
    assert_eq!(saved.file().as_deref(), Some(CREATED));
}

#[tokio::test]
async fn a_write_that_fails_before_it_replaces_the_file_is_tried_again_by_itself() {
    let saved = Saved::new("mux-metadata-retry");
    saved.publisher.request(Some(CREATED.into()));
    assert_eq!(saved.publisher.flush().await, Ok(()));
    // A document the store refuses never replaces the file. The refusal is not an incident.
    saved.publisher.request(Some("{".into()));
    let Err(Unsaved::Deferred(failure)) = saved.publisher.flush().await else {
        panic!("the write is deferred");
    };
    assert!(!failure.uncertain);
    assert_eq!(saved.status()["kind"], "retrying");
    assert_eq!(saved.status()["retryInMs"], 1000);
    assert_eq!(saved.file().as_deref(), Some(CREATED));
    // The registry changes meanwhile. The retry writes the newest document.
    saved.publisher.request(Some(CHANGED.into()));
    let mut notices = saved.publisher.notices();
    let resumed = notices.wait_for(|(notice, running)| {
        !running
            && notice.as_ref().is_some_and(|status| {
                serde_json::to_value(status).unwrap()["kind"] == "no-hold-observed"
            })
    });
    tokio::time::timeout(Duration::from_secs(20), resumed)
        .await
        .expect("the retry ran")
        .unwrap();
    assert_eq!(saved.publisher.flush().await, Ok(()));
    assert_eq!(saved.file().as_deref(), Some(CHANGED));
}

#[tokio::test]
async fn an_incident_holds_writes_until_its_reconciliation_and_gives_one_receipt() {
    crate::test_process::owning_case!(
        an_incident_holds_writes_until_its_reconciliation_and_gives_one_receipt
    );
    let saved = Saved::new("mux-metadata-repair");
    saved.publisher.request(Some(CREATED.into()));
    assert_eq!(saved.publisher.flush().await, Ok(()));
    // The registry could not be captured: what the file should hold is unknown.
    saved.publisher.request(None);
    let Err(Unsaved::Unconfirmed(failure)) = saved.publisher.flush().await else {
        panic!("the publication is unconfirmed");
    };
    assert_eq!(failure.code, "MUX_METADATA_SNAPSHOT");
    let status = saved.status();
    assert_eq!(status["kind"], "unconfirmed");
    assert_eq!(status["incidentOrdinal"], "1");
    let (writer, incident) = (
        status["writerId"].as_str().unwrap().to_owned(),
        status["incidentId"].as_str().unwrap().to_owned(),
    );
    // Nothing is written while the incident is open.
    saved.publisher.request(Some(CHANGED.into()));
    assert!(saved.publisher.flush().await.is_err());
    assert_eq!(saved.file().as_deref(), Some(CREATED));

    let read = || CHANGED.to_owned();
    let refusals = [
        (
            "00000000-0000-4000-8000-000000000000",
            incident.as_str(),
            true,
        ),
        (writer.as_str(), "another-incident", true),
        (writer.as_str(), incident.as_str(), false),
    ];
    for (writer, incident, admitted) in refusals {
        let refused = saved
            .publisher
            .reconcile(writer, incident, read, move || admitted)
            .await;
        assert_eq!(refused, Err(Unreconciled::Changed));
    }
    // Authorization withdrawn while the repair is written: no receipt, the incident stays.
    let admitted = Arc::new(AtomicBool::new(true));
    let withdrawn = admitted.clone();
    let refused = saved
        .publisher
        .reconcile(
            &writer,
            &incident,
            move || {
                withdrawn.store(false, Ordering::SeqCst);
                CHANGED.to_owned()
            },
            move || admitted.load(Ordering::SeqCst),
        )
        .await;
    assert_eq!(refused, Err(Unreconciled::Changed));
    assert_eq!(saved.status()["kind"], "unconfirmed");
    assert_eq!(saved.file().as_deref(), Some(CREATED));

    let receipt = saved
        .publisher
        .reconcile(&writer, &incident, read, || true)
        .await
        .unwrap();
    let receipt = serde_json::to_value(receipt).unwrap();
    assert_eq!(receipt["kind"], "reconciled");
    assert_eq!(receipt["repairedIncidentId"], incident.as_str());
    assert_eq!(receipt["repairedThrough"], "1");
    assert_eq!(saved.file().as_deref(), Some(CHANGED));
    assert_eq!(saved.status(), receipt);
    // The same request again is answered with the same receipt and writes nothing.
    let replayed = saved
        .publisher
        .reconcile(&writer, &incident, || CREATED.to_owned(), || true)
        .await
        .unwrap();
    assert_eq!(serde_json::to_value(replayed).unwrap(), receipt);
    assert_eq!(saved.file().as_deref(), Some(CHANGED));
    // Ordinary writes go on.
    saved.publisher.request(Some(CREATED.into()));
    assert_eq!(saved.publisher.flush().await, Ok(()));
    assert_eq!(saved.file().as_deref(), Some(CREATED));
}

/// A registry change locks the registry and then the writer. A repair must never read the
/// registry while it holds the writer, or the two orders deadlock (a repair beside a muxPut).
#[tokio::test]
async fn a_repair_reads_the_registry_without_holding_the_writer() {
    let saved = Saved::new("mux-metadata-repair-order");
    saved.publisher.request(Some(CREATED.into()));
    assert_eq!(saved.publisher.flush().await, Ok(()));
    saved.publisher.request(None);
    assert!(saved.publisher.flush().await.is_err());
    let status = saved.status();
    let (writer, incident) = (
        status["writerId"].as_str().unwrap().to_owned(),
        status["incidentId"].as_str().unwrap().to_owned(),
    );
    let publisher = saved.publisher.clone();
    let reads = Arc::new(AtomicUsize::new(0));
    let crossed = Arc::new(AtomicBool::new(false));
    let read = {
        let (reads, crossed) = (reads.clone(), crossed.clone());
        move || {
            reads.fetch_add(1, Ordering::SeqCst);
            // What a concurrent muxPut does while it holds the registry: take the writer.
            crossed.fetch_or(publisher.0.writer.try_lock().is_err(), Ordering::SeqCst);
            CHANGED.to_owned()
        }
    };
    let receipt = saved
        .publisher
        .reconcile(&writer, &incident, read, || true)
        .await;
    assert!(receipt.is_ok(), "{receipt:?}");
    assert!(
        reads.load(Ordering::SeqCst) >= 2,
        "the guard read the registry"
    );
    assert!(
        !crossed.load(Ordering::SeqCst),
        "the registry was read under the writer"
    );
}
