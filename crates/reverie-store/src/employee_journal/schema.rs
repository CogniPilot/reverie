use super::{Error, payload::index_from_payload};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use std::{fs::OpenOptions, io, path::Path, time::Duration};

const SCHEMA: &str = include_str!("schema.sql");

pub(super) fn open_read_only(path: &Path) -> Result<Connection, Error> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(Duration::from_millis(250))?;
    Ok(db)
}

pub(super) fn open(path: &Path) -> Result<Connection, Error> {
    open_with_wait(path, Duration::from_secs(5))
}

pub(super) fn open_with_wait(path: &Path, wait: Duration) -> Result<Connection, Error> {
    let mut db = if path == Path::new(":memory:") {
        Connection::open_in_memory()?
    } else {
        open_file(path)?
    };
    db.busy_timeout(wait)?;
    db.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL;")?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(SCHEMA)?;
    ensure_stemmed(&tx, "journal_fts")?;
    ensure_stemmed(&tx, "journal_project_fts")?;
    ensure_projects(&tx)?;
    tx.commit()?;
    Ok(db)
}

fn open_file(path: &Path) -> Result<Connection, Error> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    if let Err(error) = options.open(path)
        && error.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(error.into());
    }
    Ok(Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?)
}

fn ensure_stemmed(db: &Connection, table: &str) -> Result<(), Error> {
    let creation: Option<String> = db
        .query_row(
            "SELECT sql FROM sqlite_master WHERE name = ?",
            [table],
            |row| row.get(0),
        )
        .optional()?;
    if creation.is_some_and(|sql| sql.contains("porter")) {
        return Ok(());
    }
    db.execute_batch(&format!(
        "CREATE VIRTUAL TABLE {table}_stemmed USING fts5(text, tokenize = 'porter unicode61');
         INSERT INTO {table}_stemmed(rowid, text) SELECT rowid, text FROM {table};
         DROP TABLE {table};
         ALTER TABLE {table}_stemmed RENAME TO {table};"
    ))?;
    Ok(())
}

fn ensure_projects(db: &Connection) -> Result<(), Error> {
    let has_project: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('journal_entries') WHERE name = 'project')",
        [],
        |row| row.get(0),
    )?;
    if !has_project {
        db.execute_batch("ALTER TABLE journal_entries ADD COLUMN project TEXT")?;
    }
    db.execute_batch(
        "CREATE INDEX IF NOT EXISTS journal_entries_project ON journal_entries(owner, project, id)",
    )?;
    let mut select = db.prepare(
        "SELECT id, payload FROM journal_entries WHERE project IS NOT NULL
          AND id NOT IN (SELECT rowid FROM journal_project_fts)",
    )?;
    let mut rows = select.query([])?;
    let mut insert = db.prepare("INSERT INTO journal_project_fts(rowid, text) VALUES (?, ?)")?;
    while let Some(row) = rows.next()? {
        let (id, payload): (i64, String) = (row.get(0)?, row.get(1)?);
        let text = index_from_payload(&payload, false).ok_or(Error::InvalidStoredPayload)?;
        insert.execute(params![id, text])?;
    }
    Ok(())
}
