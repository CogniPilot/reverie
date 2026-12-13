use super::Tree;
use crate::chat_history::{Error, Source};
use reverie_core::mentions::Cursor;
use rusqlite::Connection;
use std::{fs, os::unix::fs::MetadataExt, path::Path};

fn source(path: &Path) -> Source {
    let path = path.canonicalize().unwrap();
    let meta = fs::metadata(&path).unwrap();
    Source {
        path,
        device: meta.dev(),
        inode: meta.ino(),
    }
}

fn setup(path: &Path) -> Connection {
    let db = Connection::open(path).unwrap();
    db.execute_batch("PRAGMA journal_mode = WAL;
        CREATE TABLE messages(room_id TEXT NOT NULL, id TEXT NOT NULL, at INTEGER NOT NULL, data TEXT NOT NULL, PRIMARY KEY(room_id, id));
        CREATE INDEX messages_room_at ON messages(room_id, at, id);").unwrap();
    db
}

fn start() -> Cursor {
    Cursor {
        at: 0,
        id: String::new(),
    }
}

#[test]
fn reads_committed_wal_rows_without_mixing_concurrent_room_snapshots() {
    let tree = Tree::new();
    let path = tree.root.join("chat.db");
    let writer = setup(&path);
    writer
        .execute_batch("INSERT INTO messages VALUES ('one','a',1,'first'), ('two','b',2,'second');")
        .unwrap();
    let source = source(&path);
    let snapshot = source
        .read(|db| {
            let mut seen = Vec::new();
            db.room("one", &start(), false, |row| {
                seen.push(row.to_owned());
                Ok(())
            })?;
            writer.execute_batch("INSERT INTO messages VALUES ('two','c',3,'later');")?;
            db.room("two", &start(), true, |row| {
                seen.push(row.to_owned());
                Ok(())
            })?;
            Ok(seen)
        })
        .unwrap();
    assert_eq!(snapshot, ["first", "second"]);
    let latest = source
        .read(|db| {
            let mut rows = Vec::new();
            db.room("two", &start(), true, |row| {
                rows.push(row.to_owned());
                Ok(())
            })?;
            Ok(rows)
        })
        .unwrap();
    assert_eq!(latest, ["later", "second"]);
}

#[test]
fn bounds_both_index_directions_and_refuses_a_different_inode() {
    let tree = Tree::new();
    let path = tree.root.join("chat.db");
    let writer = setup(&path);
    writer
        .execute_batch(
            "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n < 2002)
        INSERT INTO messages SELECT 'room', CAST(n AS text), n, CAST(n AS text) FROM seq;",
        )
        .unwrap();
    let source = source(&path);
    let after = Cursor {
        at: 1,
        id: "1".into(),
    };
    source
        .read(|snapshot| {
            for (recent, first, last) in [(false, "2", "2001"), (true, "2002", "3")] {
                let mut seen = Vec::new();
                assert!(snapshot.room("room", &after, recent, |row| {
                    seen.push(row.to_owned());
                    Ok(())
                })?);
                assert_eq!(seen.len(), 2000);
                assert_eq!(seen.first().unwrap(), first);
                assert_eq!(seen.last().unwrap(), last);
            }
            Ok(())
        })
        .unwrap();
    drop(writer);
    fs::rename(&path, tree.root.join("old.db")).unwrap();
    let _other = setup(&path);
    assert!(matches!(
        source.read(|_| panic!("a replaced source was opened")),
        Err::<(), _>(Error::Replaced)
    ));
}
