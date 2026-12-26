//! Checked publication of the private plan approval journal.
use crate::{
    error::{Result, StoreError, StoreFault, need},
    private_document::{Document, Edit},
    private_fs::private_stamp,
};
use reverie_contracts::plan_request_journal::{MAX_BYTES, records};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

const INVALID: StoreError = StoreError::Refused(StoreFault::PrivateFile);
const WAIT: Duration = Duration::from_secs(5);

pub struct Journal {
    path: PathBuf,
    accepted: Mutex<Option<String>>,
}

impl Journal {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            accepted: Mutex::default(),
        }
    }

    pub fn load(&self) -> Result<String> {
        let mut accepted = self.accepted.lock().map_err(|_| INVALID)?;
        let (root, name) = self.resolve()?;
        let lock = format!(".{name}.lock");
        let snapshot = document(name, &lock).read(root)?;
        let wire = snapshot
            .existing()
            .map(std::str::from_utf8)
            .transpose()
            .map_err(|_| INVALID)?;
        if let Some(wire) = wire {
            records(wire).map_err(|_| INVALID)?;
        }
        *accepted = wire.map(str::to_owned);
        Ok(wire.unwrap_or("[]").to_owned())
    }

    pub fn save(&self, wire: String) -> Result<()> {
        records(&wire).map_err(|_| INVALID)?;
        let mut accepted = self.accepted.lock().map_err(|_| INVALID)?;
        let (root, name) = self.resolve()?;
        let lock = format!(".{name}.lock");
        document(name, &lock).update(root, WAIT, |before| {
            if before.existing() == Some(wire.as_bytes()) {
                return Ok(Edit::Confirm(()));
            }
            let previous = accepted.as_ref().map(String::as_bytes);
            need(before.existing() == previous, StoreFault::Changed)?;
            Ok(Edit::Replace(wire.as_bytes().to_owned(), ()))
        })?;
        *accepted = Some(wire);
        Ok(())
    }

    fn resolve(&self) -> Result<(&Path, &str)> {
        let root = self.path.parent().ok_or(INVALID)?;
        let name = self
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(INVALID)?;
        Ok((root, name))
    }
}

fn document<'a>(name: &'a str, lock: &'a str) -> Document<'a> {
    Document {
        name,
        lock,
        temporary: ".plan-request-journal-",
        bound: MAX_BYTES,
        stamp: private_stamp,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker_storage::instruction_temporary_name;
    use std::{
        fs::{self, DirBuilder},
        os::unix::fs::DirBuilderExt,
    };

    #[test]
    fn a_stale_writer_cannot_overwrite_the_current_approval_journal() {
        let root = std::env::temp_dir().join(instruction_temporary_name().unwrap());
        DirBuilder::new().mode(0o700).create(&root).unwrap();
        let source = root.join("plan-requests.json");
        let first = Journal::new(source.clone());
        let second = Journal::new(source);
        let pending = r#"[{"id":"request","employeeId":"employee","sessionId":"source","name":"Name","fromAccount":"first","toAccount":"second","mode":"codex","phase":"pending","createdAt":1,"expiresAt":10,"notified":false}]"#;
        assert_eq!(first.load().unwrap(), "[]");
        assert_eq!(second.load().unwrap(), "[]");
        first.save(pending.into()).unwrap();
        assert!(second.save("[]".into()).is_err());
        assert_eq!(second.load().unwrap(), pending);
        let expired = pending.replace("\"pending\"", "\"expired\"");
        second.save(expired.clone()).unwrap();
        assert!(first.save(pending.into()).is_err());
        assert_eq!(first.load().unwrap(), expired);
        fs::remove_dir_all(root).unwrap();
    }
}
