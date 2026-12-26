use super::{Archive, Fixture, Journal, JournalOutcome, Store, WindowInput, WindowRoom, fs};
use crate::{
    StoreError,
    chat_database::{Retirement, SyncResult, rebuild_from_archive},
    chat_retired,
    faults::{self, Point},
};
use std::{io, os::unix::fs::PermissionsExt, path::Path};

const BEFORE: &str = "[]";
const AFTER: &str = r#"[{"sessionId":"old","successorId":"new","rooms":[]}]"#;
const OLD_ROOM: &str =
    r#"{"id":"room","name":"Office","createdAt":1,"members":[{"sessionId":"old"}]}"#;
const NEW_ROOM: &str =
    r#"{"id":"room","name":"Office","createdAt":1,"members":[{"sessionId":"new"}]}"#;

fn room<'a>(ids: &'a [String], data: &'a str) -> WindowInput<'a> {
    WindowInput {
        live: ids,
        limit: 20,
        selected: vec![WindowRoom {
            id: "room",
            data,
            week: Some("2026-W40"),
            messages: Vec::new(),
            visible: None,
        }],
    }
}

fn journal(archive: &Archive) -> Journal<'_> {
    Journal {
        archive,
        at: 15.0,
        default_week: "2026-W40".into(),
    }
}

fn begin() -> (Fixture, Store, Archive) {
    let fixture = Fixture::new();
    fs::set_permissions(&fixture.0, fs::Permissions::from_mode(0o700)).unwrap();
    let archive = Archive::new(fixture.0.join("archive"));
    let mut store = Store::open(&fixture.0.join("chat.db")).unwrap();
    store
        .sync_window(room(&["room".into()], OLD_ROOM), None)
        .unwrap();
    chat_retired::publish(&fixture.0.join("chatrooms.json.retired.json"), None, BEFORE).unwrap();
    (fixture, store, archive)
}

fn commit(store: &mut Store, archive: &Archive, file: &Path) -> SyncResult {
    store
        .commit_room_retirement(
            room(&["room".into()], NEW_ROOM),
            journal(archive),
            Retirement {
                file,
                expected: Some(BEFORE),
                wire: AFTER,
            },
        )
        .unwrap()
}

fn fail_publish(point: Point, nth: usize) {
    let mut seen = 0;
    let hook = move |here, _: &Path| {
        if here != point {
            return Ok(());
        }
        seen += 1;
        if seen == nth {
            Err(StoreError::io(io::Error::other(
                "interrupted room retirement",
            )))
        } else {
            Ok(())
        }
    };
    faults::STATE.with(|state| state.borrow_mut().hook = Some(Box::new(hook)));
}

#[test]
fn retirement_replays_after_restart_from_the_archive_receipt() {
    let (fixture, mut store, archive) = begin();
    let file = fixture.0.join("chatrooms.json.retired.json");
    let db = fixture.0.join("chat.db");
    fail_publish(Point::FileSync, 2);
    let result = commit(&mut store, &archive, &file);
    assert!(matches!(result.outcome, JournalOutcome::Committed));
    assert!(result.retirement_pending);
    assert_eq!(
        chat_retired::read_wire(&file).unwrap().as_deref(),
        Some(BEFORE)
    );
    assert_eq!(
        chat_retired::publish(&file, Some(BEFORE), BEFORE)
            .unwrap_err()
            .code(),
        "STORE_CHANGED"
    );
    faults::reset();
    drop(store);
    let rebuilt = fixture.0.join("rebuilt.db");
    rebuild_from_archive(&fixture.0.join("archive"), &rebuilt).unwrap();
    fs::rename(&rebuilt, &db).unwrap();
    let reopened = Store::open(&db).unwrap();
    assert_eq!(
        reopened
            .recover_room_retirement(&file, journal(&archive))
            .unwrap()
            .as_deref(),
        Some(AFTER)
    );
    assert_eq!(
        chat_retired::read_wire(&file).unwrap().as_deref(),
        Some(AFTER)
    );
    assert_eq!(
        reopened
            .recover_room_retirement(&file, journal(&archive))
            .unwrap()
            .as_deref(),
        Some(AFTER)
    );
    assert!(!file.with_extension("json.pending").exists());
    assert_eq!(reopened.rooms(None).unwrap()[0].data, NEW_ROOM);
}

#[test]
fn retirement_is_discarded_only_after_a_negative_receipt_from_the_original_database() {
    let (fixture, mut store, archive) = begin();
    let file = fixture.0.join("chatrooms.json.retired.json");
    let db = fixture.0.join("chat.db");
    fail_publish(Point::AfterRename, 1);
    assert!(matches!(
        commit(&mut store, &archive, &file).outcome,
        JournalOutcome::Held { .. }
    ));
    faults::reset();
    drop(store);
    let saved = fixture.0.join("original.db");
    fs::rename(&db, &saved).unwrap();
    let other = Store::open(&db).unwrap();
    assert!(
        other
            .recover_room_retirement(&file, journal(&archive))
            .is_err()
    );
    drop(other);
    fs::rename(&saved, &db).unwrap();
    let reopened = Store::open(&db).unwrap();
    assert_eq!(
        reopened
            .recover_room_retirement(&file, journal(&archive))
            .unwrap()
            .as_deref(),
        Some(BEFORE)
    );
    assert!(!file.with_extension("json.pending").exists());
    assert_eq!(
        chat_retired::read_wire(&file).unwrap().as_deref(),
        Some(BEFORE)
    );
    assert_eq!(reopened.rooms(None).unwrap()[0].data, OLD_ROOM);
    chat_retired::publish(&file, Some(BEFORE), BEFORE).unwrap();
}
