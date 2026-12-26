use super::*;
use serde_json::{Value, json};

fn response(data: Value) -> (u16, String) {
    (200, json!({"success":true,"data":data}).to_string())
}

fn directory() -> (u16, String) {
    response(json!({"rooms":[{"id":"room","name":"Office"}]}))
}

fn proof(message: &str) -> (u16, String) {
    response(
        json!({"message":{"roomId":"room","id":message},"readToken":format!("receipt-{message}")}),
    )
}

#[test]
fn superseded_requires_a_matching_replacement_receipt_and_never_retries_a_write() {
    for (status, replacement, confirmed) in [
        (200, "room", true),
        (200, "another", false),
        (0, "room", false),
    ] {
        let options = Options {
            room: Some("office".into()),
            message: "source".into(),
            stale: false,
            superseded_by: Some("replacement".into()),
        };
        let mut calls = Vec::new();
        let result = run(options, |step| {
            calls.push(step.path.clone());
            Ok(match step.path.as_str() {
                "/api/v1/chatrooms" => directory(),
                "/api/v1/chatrooms/room/messages/source" => proof("source"),
                "/api/v1/chatrooms/room/messages/replacement" => proof("replacement"),
                RESOLVE_PATH => {
                    let value: Value = serde_json::from_str(step.body.as_deref().unwrap()).unwrap();
                    assert_eq!(value["readToken"], "receipt-source");
                    assert_eq!(value["replacement"]["readToken"], "receipt-replacement");
                    let (_, raw) = response(json!({
                        "source":{"roomId":"room","messageId":"source","digest":"a".repeat(64)},
                        "attention":{
                            "disposition":"superseded",
                            "proof":{"kind":"exact-read","recordedAt":42},
                            "replacement":{"roomId":replacement,"messageId":"replacement","digest":"b".repeat(64)}
                        }
                    }));
                    (status, raw)
                }
                other => panic!("unexpected request {other}"),
            })
        });
        assert_eq!(calls.len(), 4);
        assert_eq!(result.is_ok(), confirmed);
        if let Ok((receipt, _)) = result {
            assert!(
                !serde_json::to_string(&receipt)
                    .unwrap()
                    .contains("receipt-source")
            );
        }
    }
}

#[test]
fn bulk_rejects_a_foreign_or_repeated_page_before_any_exact_reads() {
    for foreign in [true, false] {
        let command = serde_json::from_value::<Command>(json!({
            "kind":"before","room":"Office","before":"2026-10-27T00:00:00+00:00",
            "now":2_000_000_000_000i64,"stale":true,"owner":true,
        }))
        .unwrap();
        let mut reads = 0;
        let outcome = command.run(|step| {
            assert!(step.body.is_none());
            if step.path == "/api/v1/chatrooms" {
                return Ok(directory());
            }
            assert_eq!(step.path, "/api/v1/chatrooms/notices/pending-before");
            assert_eq!(step.query.iter().any(|(key, _)| *key == "beforeAt"), reads > 0);
            reads += 1;
            Ok(response(json!({
                "sourceReferences":[{"roomId":if foreign && reads > 1 {"other"} else {"room"},"messageId":"source"}],
                "next":{"at":1_700_000_000_000i64,"id":"source"}
            })))
        });
        assert!(outcome.is_err());
        assert_eq!(reads, 2);
    }
}

#[test]
fn pending_keeps_wire_text_with_a_lone_utf16_surrogate() {
    let command =
        serde_json::from_value::<Command>(json!({"kind":"history","room":"Office"})).unwrap();
    let output = command
        .run(|step| {
            assert!(step.body.is_none());
            if step.path == "/api/v1/chatrooms" {
                return Ok(directory());
            }
            assert_eq!(step.path, reverie_contracts::chat_notice::HISTORY_PATH);
            Ok((
                200,
                r#"{"success":true,"data":{
            "text":"pending\ud800","historyCoverage":{"state":"complete","rooms":[]},
            "sourceReferences":[{"roomId":"room","messageId":"source"}]
        }}"#
                .to_owned(),
            ))
        })
        .unwrap();
    assert_eq!(output.text, "pending\u{fffd}");
    assert!(
        serde_json::to_string(&output)
            .unwrap()
            .contains(r"pending\ud800")
    );
}
