//! Append immutable rows from the exact live revision. The caller removes the
//! returned rows in the next atomic publication under the same original lock.
use super::Revision;
use crate::{
    audit_line,
    error::{Result, StoreError, StoreFault, finalized, need},
    private_fs::{CloseRole, Directory, close},
};
use reverie_contracts::js_json::{self, Object, Value};
use std::{collections::HashSet, fs::File};

pub(in crate::plan_move_journal_lock) struct JournalHistory {
    revision: Revision,
    lock: File,
    ids: Vec<Vec<u16>>,
}

impl JournalHistory {
    pub(super) fn new(revision: Revision, lock: File, ids: Vec<Vec<u16>>) -> Self {
        Self {
            revision,
            lock,
            ids,
        }
    }

    pub(in crate::plan_move_journal_lock) fn append(self) -> Result<Vec<Vec<u16>>> {
        let directory = self.revision.location.open();
        let appended = directory.and_then(|directory| {
            let result = finalized(self.append_in(&directory), directory.check());
            finalized(result, directory.close())
        });
        finalized(
            appended,
            close(self.lock, CloseRole::Lock, &self.revision.location.root),
        )
    }

    fn append_in(&self, directory: &Directory) -> Result<Vec<Vec<u16>>> {
        let document = self.revision.location.document();
        directory.check_lock_named(&self.lock, document.lock)?;
        let installed = document.load(directory)?;
        need(
            installed.stamp() == self.revision.stamp.as_ref(),
            StoreFault::Changed,
        )?;
        if installed.existing().is_none() {
            return Ok(Vec::new());
        }
        let text = std::str::from_utf8(&installed.bytes)
            .map_err(|_| StoreError::Refused(StoreFault::PrivateFile))?;
        let (archived, lines) = selected(text.strip_prefix('\u{feff}').unwrap_or(text), &self.ids)?;
        if !archived.is_empty() {
            directory.check()?;
            directory.check_lock_named(&self.lock, document.lock)?;
            need(
                directory.stamp(document.name)? == self.revision.stamp,
                StoreFault::Changed,
            )?;
            audit_line::append_private(
                directory,
                &format!("{}.history.jsonl", document.name),
                lines.as_bytes(),
            )?;
            directory.check_lock_named(&self.lock, document.lock)?;
        }
        Ok(archived)
    }
}

fn selected(text: &str, ids: &[Vec<u16>]) -> Result<(Vec<Vec<u16>>, String)> {
    let Ok(Value::Array(values)) = js_json::parse_unique(text, 128) else {
        return Err(StoreError::Refused(StoreFault::PrivateFile));
    };
    need(values.len() <= 100, StoreFault::StoreBound)?;
    let wanted: HashSet<&[u16]> = ids.iter().map(Vec::as_slice).collect();
    let mut archived = Vec::new();
    let mut lines = String::new();
    for value in values {
        let Value::Object(row) = &value else {
            return Err(StoreError::Refused(StoreFault::PrivateFile));
        };
        let Some(Value::String(id)) = row.get("id") else {
            return Err(StoreError::Refused(StoreFault::PrivateFile));
        };
        if wanted.contains(id.as_slice()) {
            need(can_archive(row), StoreFault::UnsettledPlanMove)?;
            archived.push(id.clone());
            js_json::stringify(&value, &mut lines);
            lines.push('\n');
        }
    }
    Ok((archived, lines))
}

pub(super) fn can_archive(row: &Object) -> bool {
    let Some(Value::String(phase)) = row.get("phase") else {
        return false;
    };
    let failed = phase.iter().copied().eq("failed".encode_utf16());
    let complete = phase.iter().copied().eq("completed".encode_utf16());
    let publication_owed = matches!(row.get("dockerReplacement"), Some(Value::Object(cursor)) if cursor.get("companyPublication").is_some());
    row.get("dockerAbandonment").is_none() && (complete || (failed && !publication_owed))
}
