use super::{Error, Journal, SaveReply, SaveRequest, VisibleMessage};
use rusqlite::params;
use serde_json::{Value, value::RawValue};

const NOW: i64 = 1_793_347_200_001;
const OLD_PAYLOAD: &str = r#"{"classification":"source-linked agent account; interpretation is not verified fact","draft":{"annotations":{"due":"2026-11-03T20:00:00.000Z","topics":["Work"]},"sources":[{"id":"m","quote":"private words","roomId":"r"},{"ref":"release"}],"tags":["promise"],"text":"🦊\ud800"},"turn":{"at":1793347200000,"id":"m","roomId":"r"}}"#;
const OLD_HASH: &str = "e7063ae0da99c2eb98097fc34a48bf71f99b6cc97e5a5faac5fe603612a65272";

fn request() -> SaveRequest {
    SaveRequest {
        owner: "owner".into(),
        employee_id: "employee".into(),
        now: NOW,
        room_id: "r".into(),
        turn_id: "m".into(),
        project: None,
        draft: RawValue::from_string(r#"{"text":"🦊\ud800","tags":["promise"],"sources":[{"roomId":"r","id":"m","quote":"private words"},{"ref":"release"}],"annotations":{"topics":["Work"],"due":"2026-11-03T20:00:00.000Z"}}"#.into()).unwrap(),
    }
}

fn read(room: &str, message: &str) -> Result<Option<VisibleMessage>, Error> {
    assert_eq!((room, message), ("r", "m"));
    Ok(Some(VisibleMessage {
        room_id: room.into(),
        id: message.into(),
        at: (NOW - 1) as f64,
        text: "Remember this: private words".encode_utf16().collect(),
        from_self: false,
    }))
}

#[test]
fn agent_receipt_uses_the_same_wire_read_and_scopes_existing_entries() {
    use reverie_core::office_access::employee::{Employee, Request, Session, Workspace};
    let actor = |employee| {
        let session = "11111111-1111-4111-8111-111111111111";
        Request {
            session: Some(session),
            parent: Some(session),
            owner: Some("owner"),
            service_present: false,
            workspace: Workspace::Shared,
        }
        .admit(
            Session {
                id: session,
                owner: Some("owner"),
                exited: false,
                pid: Some(4.0),
            },
            std::iter::once(Employee {
                id: employee,
                session,
                owner: Some("owner"),
                stopped: false,
                vacation: false,
                migrating: false,
            }),
        )
        .unwrap()
        .1
    };
    let holder = fixture_directory();
    let file = holder.join("journal.sqlite");
    let current = actor("employee");
    let absent = Journal::agent_receipt(&file, &current, "m".to_owned(), NOW).unwrap();
    assert_eq!(absent.status, 200);
    assert!(absent.body.contains("not_found"));
    assert!(!file.exists());
    let store = Journal::open(&file).unwrap();
    assert!(matches!(
        store.save(request(), read).unwrap(),
        SaveReply::Committed(_)
    ));
    let before = std::fs::read(&file).unwrap();
    let request = super::AgentRequest::decode(r#"{"operation":"receipt","input":{"turnId":"m"}}"#)
        .ok()
        .unwrap();
    let installed = store
        .agent(&current, &request, NOW, |_, _| {
            panic!("receipt consulted chat")
        })
        .unwrap();
    let standalone = Journal::agent_receipt(&file, &current, "m".to_owned(), NOW).unwrap();
    assert_eq!(standalone.status, installed.status);
    assert_eq!(standalone.body, installed.body);
    assert_eq!(std::fs::read(&file).unwrap(), before);
    let foreign = Journal::agent_receipt(&file, &actor("another"), "m".to_owned(), NOW).unwrap();
    assert_eq!(foreign.body, absent.body);
    drop(store);
    std::fs::remove_dir_all(holder).unwrap();
}

#[test]
fn reopens_a_legacy_receipt_and_replays_the_original_id_with_lone_surrogate() {
    let holder = fixture_directory();
    let file = holder.join("journal.sqlite");
    {
        let old = Journal::open(&file).unwrap();
        old.db.execute(
            "INSERT INTO journal_entries(id, owner, employee_id, room_id, turn_id, committed_ms, payload_hash, payload)
             VALUES (42, 'owner', 'employee', 'r', 'm', ?, ?, ?)",
            params![NOW - 1, OLD_HASH, OLD_PAYLOAD],
        ).unwrap();
    }
    {
        let store = Journal::open(&file).unwrap();
        let reply = store.save(request(), read).unwrap();
        let reply = serde_json::to_string(&reply).unwrap();
        assert!(reply.contains(OLD_HASH), "{reply}");
        assert!(reply.contains(r#""entryId":42"#), "{reply}");
        assert!(reply.contains(r#""replayed":true"#), "{reply}");
        assert_eq!(table_count(&store, "journal_entries"), 1);
        assert_eq!(table_count(&store, "journal_attempts"), 1);
    }
    std::fs::remove_dir_all(holder).unwrap();
}

#[test]
fn failed_audit_insert_rolls_back_entry_and_search_index_before_retry() {
    let store = Journal::open(":memory:".as_ref()).unwrap();
    store
        .db
        .execute_batch(
            "CREATE TRIGGER refuse_attempt BEFORE INSERT ON journal_attempts
         BEGIN SELECT RAISE(ABORT, 'fixture audit failure'); END;",
        )
        .unwrap();
    assert!(store.save(request(), read).is_err());
    assert_eq!(table_count(&store, "journal_entries"), 0);
    assert_eq!(table_count(&store, "journal_fts"), 0);
    assert_eq!(table_count(&store, "journal_attempts"), 0);
    store
        .db
        .execute_batch("DROP TRIGGER refuse_attempt")
        .unwrap();
    let reply = store.save(request(), read).unwrap();
    assert!(matches!(reply, SaveReply::Committed(_)));
    assert_eq!(table_count(&store, "journal_entries"), 1);
    assert_eq!(table_count(&store, "journal_fts"), 1);
    let matched = store.read(serde_json::from_value::<super::ReadRequest>(
        serde_json::json!({"scope":{"owner":"owner","employeeId":"employee"},"now":NOW,"kind":"recall","query":"private"}),
    ).unwrap(), read).unwrap();
    let Ok(reverie_contracts::js_json::Value::Array(entries)) =
        reverie_contracts::js_json::parse(&matched, 32)
    else {
        panic!("invalid journal view {matched}");
    };
    assert_eq!(entries.len(), 1);
    assert!(matched.contains(r#"🦊\ud800"#), "{matched}");
}

#[test]
fn recall_applies_the_budget_to_escaped_bytes_after_the_first_result() {
    let store = Journal::open(":memory:".as_ref()).unwrap();
    for id in ["older", "newer"] {
        let mut entry = request();
        entry.turn_id = id.to_owned();
        entry.draft = RawValue::from_string(
            serde_json::json!({
                "text": "\u{1}".repeat(1024), "tags": ["decision"], "sources": [{"ref": "fixture report"}]
            }).to_string()
        ).unwrap();
        let saved = store
            .save(entry, |room, id| {
                let mut turn = read(room, "m")?.unwrap();
                turn.id = id.to_owned();
                Ok(Some(turn))
            })
            .unwrap();
        assert!(matches!(saved, SaveReply::Committed(_)));
    }
    let selected = store.read(
        serde_json::from_value(serde_json::json!({
            "scope":{"owner":"owner","employeeId":"employee"},"now":NOW,"kind":"recall","query":"decision"
        })).unwrap(),
        |_, _| panic!("references don't request chat observations"),
    ).unwrap();
    let entries: Vec<Value> = serde_json::from_str(&selected).unwrap();
    assert_eq!(entries.len(), 1, "escaped texts exceed the combined budget");
    assert_eq!(entries[0]["turnId"], "newer");
    assert!(selected.len() > 6 * 1024);
}

#[test]
fn two_sqlite_connections_can_submit_one_entry_and_one_replay() {
    let holder = fixture_directory();
    let file = holder.join("journal.sqlite");
    let first = Journal::open(&file).unwrap();
    let second = Journal::open(&file).unwrap();
    let ready = std::sync::Barrier::new(2);
    let submissions = std::thread::scope(|scope| {
        let first = scope.spawn(|| submit(first, &ready));
        let second = scope.spawn(|| submit(second, &ready));
        [first.join().unwrap(), second.join().unwrap()]
    });
    assert_eq!(
        submissions
            .iter()
            .filter(|reply| reply["replayed"] == true)
            .count(),
        1
    );
    assert_eq!(submissions[0]["entryId"], submissions[1]["entryId"]);
    let check = Journal::open(&file).unwrap();
    assert_eq!(table_count(&check, "journal_entries"), 1);
    assert_eq!(table_count(&check, "journal_attempts"), 2);
    drop(check);
    std::fs::remove_dir_all(holder).unwrap();
}

fn submit(store: Journal, ready: &std::sync::Barrier) -> Value {
    let mut first = true;
    let reply = store
        .save(request(), |room, id| {
            if std::mem::replace(&mut first, false) {
                ready.wait();
            }
            read(room, id)
        })
        .unwrap();
    serde_json::from_str(&serde_json::to_string(&reply).unwrap()).unwrap()
}

fn table_count(store: &Journal, table: &str) -> i64 {
    store
        .db
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
}

fn fixture_directory() -> std::path::PathBuf {
    let mut random = [0_u8; 16];
    getrandom::getrandom(&mut random).unwrap();
    let folder = std::env::temp_dir().join(format!(
        "reverie-journal-{:032x}",
        u128::from_ne_bytes(random)
    ));
    let mut directory = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut directory, 0o700);
    directory.create(&folder).unwrap();
    folder
}
