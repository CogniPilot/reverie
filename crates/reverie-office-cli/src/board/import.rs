//! Read the selected import files and send the same Board API request for both clients.
use super::{
    Action, Result,
    entries::Revision,
    write::{Client, Output, message},
};
use crate::{OfficeRequest, ReadError, RequestMethod};
use clap::{Args, Subcommand};
use reverie_contracts::board_state::import::{MAX_BYTES, PATH};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Args)]
pub(crate) struct Import {
    /// Schedule JSON containing planned work and timeline marks.
    #[arg(long, required_unless_present = "content", value_name = "FILE")]
    schedule: Option<PathBuf>,
    /// Content JSON containing focus, plans, wins, blockers, and decisions.
    #[arg(long, value_name = "FILE")]
    content: Option<PathBuf>,
    /// Preview counts and unmatched employee names without saving.
    #[arg(long)]
    dry_run: bool,
    #[command(flatten)]
    revision: Revision,
}

#[derive(Subcommand)]
pub(crate) enum Schedule {
    /// Import a schedule file. Re-importing updates the same cards.
    Set {
        file: PathBuf,
        /// Also import the Board content file.
        #[arg(long, value_name = "FILE")]
        content: Option<PathBuf>,
        /// Preview counts and unmatched employee names without saving.
        #[arg(long)]
        dry_run: bool,
        #[command(flatten)]
        revision: Revision,
    },
}

pub(crate) struct Files<'a> {
    schedule: Option<&'a Path>,
    content: Option<&'a Path>,
    dry_run: bool,
    revision: Option<u64>,
}

pub(crate) fn files(action: &Action) -> Option<Files<'_>> {
    match action {
        Action::Import(import) => Some(Files {
            schedule: import.schedule.as_deref(),
            content: import.content.as_deref(),
            dry_run: import.dry_run,
            revision: import.revision.if_rev,
        }),
        Action::Schedule(Schedule::Set {
            file,
            content,
            dry_run,
            revision,
        }) => Some(Files {
            schedule: Some(file),
            content: content.as_deref(),
            dry_run: *dry_run,
            revision: revision.if_rev,
        }),
        _ => None,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ImportBody {
    #[serde(skip_serializing_if = "Option::is_none")]
    schedule: Option<Box<RawValue>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<Box<RawValue>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dry_run: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    if_rev: Option<u64>,
}

#[derive(Deserialize)]
struct Receipt<'a> {
    rev: u64,
    #[serde(borrow)]
    item: &'a RawValue,
}

const INVALID_FILE: (&str, &str) = (
    "invalid_import_file",
    "Use readable JSON files with a combined payload under 1 MiB",
);

fn json_file(path: &Path) -> Result<Box<RawValue>> {
    let mut wire = Vec::new();
    File::open(path)
        .and_then(|file| file.take(MAX_BYTES as u64 + 1).read_to_end(&mut wire))
        .map_err(|_| INVALID_FILE)?;
    if wire.len() > MAX_BYTES {
        return Err(INVALID_FILE);
    }
    serde_json::from_slice(&wire).map_err(|_| INVALID_FILE)
}

impl Files<'_> {
    fn body(&self) -> Result<String> {
        let schedule = self.schedule.map(json_file).transpose()?;
        let content = self.content.map(json_file).transpose()?;
        let wire = serde_json::to_string(&ImportBody {
            schedule,
            content,
            dry_run: self.dry_run.then_some(true),
            if_rev: self.revision,
        })
        .map_err(|_| INVALID_FILE)?;
        if wire.len() > MAX_BYTES {
            return Err(INVALID_FILE);
        }
        Ok(wire)
    }
}

pub(crate) fn run(
    files: &Files<'_>,
    base: &str,
    headers: Vec<(&'static str, String)>,
    worker: bool,
    send: impl FnMut(OfficeRequest<'_>) -> std::result::Result<String, ReadError>,
) -> std::result::Result<Output, String> {
    let body = files.body().map_err(message)?;
    let mut result = Client::new(base, headers, worker, send).json_call(
        RequestMethod::Post,
        PATH,
        Some(&body),
    )?;
    let receipt: Receipt<'_> =
        serde_json::from_str(&result.data).map_err(|_| message(super::INVALID))?;
    let action = if files.dry_run {
        "would import"
    } else {
        "imported"
    };
    result.text = format!("{action} {} (rev {})", receipt.item.get(), receipt.rev);
    Ok(result)
}
