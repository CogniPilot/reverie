use super::*;
use crate::{faults, worker_storage::instruction_temporary_name};
use serde_json::json;
use std::{fs, os::unix::fs::DirBuilderExt};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(instruction_temporary_name().unwrap());
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        Self(root)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        faults::reset();
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn record(message: &str) -> Record {
    serde_json::from_value(json!({
        "recipient":{"owner":null,"kind":"employee","id":"worker"},
        "source":{"roomId":"room","messageId":message,"digest":"a".repeat(64)},
        "disposition":"handled","recordedAt":1000,
        "proof":{"kind":"exact-read","receiptDigest":"b".repeat(64)}
    }))
    .unwrap()
}

#[test]
fn uncertain_publication_withholds_the_cached_view_and_reopens_disk_evidence() {
    let fixture = Fixture::new();
    let mut journal = Journal::open(Some(&fixture.0.join(NAME))).unwrap();
    journal.commit(record("original"), || true).unwrap();
    let root = fixture.0.clone();
    faults::STATE.with(|state| {
        state.borrow_mut().hook = Some(Box::new(move |point, path| {
            if point == faults::Point::DirectorySync && path == root {
                Err(StoreError::io(std::io::Error::other(
                    "injected directory sync failure",
                )))
            } else {
                Ok(())
            }
        }));
    });
    let outcome = journal.commit(record("published"), || true).unwrap_err();
    assert!(outcome.is_uncertain());
    assert!(journal.snapshot().is_none());
    assert!(journal.commit(record("replayed"), || true).is_err());
    faults::reset();

    let snapshot = installed_snapshot(&fixture.0).unwrap();
    let recipient = Recipient::primary_employee("worker");
    let room: Vec<_> = "room".encode_utf16().collect();
    for message in ["original", "published"] {
        let id: Vec<_> = message.encode_utf16().collect();
        assert_eq!(snapshot.source(&recipient, &room, &id).count(), 1);
    }
}
