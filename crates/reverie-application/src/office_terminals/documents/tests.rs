use super::*;
use serde::Serializer;

fn reject(_: String) -> Result<(String, u32), Refusal> {
    Err(Refusal::INVALID)
}
fn upload(documents: &mut Documents<u32>) -> RequestId {
    let units: Vec<u16> = "\"synthetic\"".encode_utf16().collect();
    let TransferReply::Upload { handle } = documents
        .read(
            Transfer::Begin {
                units: units.len() as u64,
            },
            reject,
        )
        .reply
        .unwrap()
    else {
        panic!()
    };
    documents
        .read(
            Transfer::Append {
                handle,
                offset: 0,
                units,
            },
            reject,
        )
        .reply
        .unwrap();
    handle
}

#[test]
fn inspecting_an_uncertain_result_never_reexecutes_its_original_commit() {
    let mut documents = Documents::default();
    let handle = upload(&mut documents);
    let mut calls = 0;
    let original = documents
        .read(Transfer::Commit { handle }, |_: String| {
            calls += 1;
            Ok(("reply", 37))
        })
        .reply
        .unwrap();
    assert_eq!(
        documents
            .read(Transfer::Inspect { handle }, reject)
            .reply
            .unwrap(),
        original
    );
    assert!(
        documents
            .read(Transfer::Commit { handle }, |_: String| {
                calls += 1;
                Ok(("replayed", 38))
            })
            .reply
            .is_err()
    );
    assert_eq!(calls, 1);
    assert_eq!(
        documents
            .read(
                Transfer::Release {
                    handle,
                    accepted: false
                },
                reject
            )
            .abandoned,
        Some(37)
    );
    assert!(documents.is_empty());
}

struct Unserializable;
impl Serialize for Unserializable {
    fn serialize<S: Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
        Err(serde::ser::Error::custom("synthetic serialization failure"))
    }
}

#[test]
fn failed_reply_serialization_returns_the_original_result_to_its_owner() {
    let mut documents = Documents::default();
    let handle = upload(&mut documents);
    let result = documents.read(Transfer::Commit { handle }, |_: String| {
        Ok((Unserializable, 42))
    });
    assert_eq!(result.reply, Err(Refusal::UNKNOWN));
    assert_eq!(result.abandoned, Some(42));
    assert!(
        documents
            .read(Transfer::Inspect { handle }, reject)
            .reply
            .is_err()
    );
    assert!(
        documents
            .read(Transfer::Commit { handle }, reject)
            .reply
            .is_err()
    );
}
