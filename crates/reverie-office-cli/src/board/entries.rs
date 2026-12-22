//! Headless access to the Board's entry collections and actions.
use super::{
    INVALID, Result,
    write::{Client, Output, message},
};
use crate::{OfficeRequest, ReadError, RequestMethod, encode_component};
use clap::{Args, Subcommand, ValueEnum};
use reverie_contracts::{board_issues::valid_id, board_state::entries::Collection};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum EntryList {
    Milestones,
    Wins,
    Blockers,
    Marks,
}

impl EntryList {
    fn collection(self) -> Collection {
        match self {
            Self::Milestones => Collection::Milestones,
            Self::Wins => Collection::Wins,
            Self::Blockers => Collection::Blockers,
            Self::Marks => Collection::Marks,
        }
    }
}

#[derive(Args)]
pub(crate) struct Revision {
    /// Save only if the Board is still at this revision.
    #[arg(long, value_parser = clap::value_parser!(u64).range(..=9_007_199_254_740_991))]
    pub(super) if_rev: Option<u64>,
}

#[derive(Subcommand)]
pub(crate) enum Action {
    /// Read an entry collection.
    List { collection: EntryList },
    /// Add a milestone with an Office calendar date.
    AddMilestone {
        title: String,
        #[arg(long, value_name = "YYYY-MM-DD")]
        due: String,
        #[command(flatten)]
        revision: Revision,
    },
    /// Update a milestone by exact ID.
    SetMilestone {
        id: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long, value_name = "YYYY-MM-DD")]
        due: Option<String>,
        #[command(flatten)]
        revision: Revision,
    },
    /// Record a win. The Office attributes wins using the caller's grant.
    RecordWin {
        text: String,
        #[arg(long)]
        who: Option<String>,
        #[command(flatten)]
        revision: Revision,
    },
    /// Record a blocker for an owner.
    AddBlocker {
        text: String,
        #[arg(long)]
        who: String,
        #[arg(long)]
        owner: String,
        #[arg(long, value_parser = ["low", "med", "high"])]
        severity: Option<String>,
        #[command(flatten)]
        revision: Revision,
    },
    /// Clear an existing blocker and keep its record.
    ClearBlocker {
        id: String,
        #[command(flatten)]
        revision: Revision,
    },
    /// Replace timeline marks from a JSON array of {t, label} entries.
    SetMarks {
        #[arg(long, value_name = "FILE")]
        file: PathBuf,
        #[command(flatten)]
        revision: Revision,
    },
}

struct Call {
    method: RequestMethod,
    path: String,
    body: Option<String>,
}

impl Action {
    fn call(&self) -> Result<Call> {
        use RequestMethod::{Get, Patch, Post, Put};
        let (method, path, payload, revision) = match self {
            Self::List { collection } => {
                return Ok(Call {
                    method: Get,
                    path: collection.collection().path().into(),
                    body: None,
                });
            }
            Self::AddMilestone {
                title,
                due,
                revision,
            } => (
                Post,
                Collection::Milestones.path().into(),
                json!({ "title": title, "due": due }),
                revision,
            ),
            Self::SetMilestone {
                id,
                title,
                due,
                revision,
            } => (
                Patch,
                exact(Collection::Milestones, id, "")?,
                json!({ "title": title, "due": due }),
                revision,
            ),
            Self::RecordWin {
                text,
                who,
                revision,
            } => (
                Post,
                Collection::Wins.path().into(),
                json!({ "text": text, "who": who }),
                revision,
            ),
            Self::AddBlocker {
                text,
                who,
                owner,
                severity,
                revision,
            } => (
                Post,
                Collection::Blockers.path().into(),
                json!({ "text": text, "who": who, "owner": owner, "sev": severity }),
                revision,
            ),
            Self::ClearBlocker { id, revision } => (
                Post,
                exact(Collection::Blockers, id, "/clear")?,
                json!({}),
                revision,
            ),
            Self::SetMarks { file, revision } => (
                Put,
                Collection::Marks.path().into(),
                json!({ "marks": read_marks(file)? }),
                revision,
            ),
        };
        let Value::Object(mut body) = payload else {
            return Err(INVALID);
        };
        body.retain(|_, value| !value.is_null());
        if let Some(revision) = revision.if_rev {
            body.insert("ifRev".into(), json!(revision));
        }
        Ok(Call {
            method,
            path,
            body: Some(Value::Object(body).to_string()),
        })
    }
}

fn exact(collection: Collection, id: &str, suffix: &str) -> Result<String> {
    if !valid_id(id) {
        return Err(("invalid_board_entry", "Use an exact Board entry ID"));
    }
    let mut path = format!("{}/", collection.path());
    encode_component(&mut path, id);
    path.push_str(suffix);
    Ok(path)
}

fn read_marks(path: &Path) -> Result<Value> {
    const LIMIT: u64 = 1024 * 1024;
    const BAD_FILE: (&str, &str) = (
        "invalid_marks_file",
        "Use a JSON array of timeline marks under 1 MiB",
    );
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|_| BAD_FILE)?;
    if bytes.len() as u64 > LIMIT {
        return Err(BAD_FILE);
    }
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| BAD_FILE)?;
    if !value.is_array() {
        return Err(BAD_FILE);
    }
    Ok(value)
}

pub(crate) fn run(
    action: &Action,
    base: &str,
    headers: Vec<(&'static str, String)>,
    worker: bool,
    send: impl FnMut(OfficeRequest<'_>) -> std::result::Result<String, ReadError>,
) -> std::result::Result<Output, String> {
    let Call { method, path, body } = action.call().map_err(message)?;
    Client::new(base, headers, worker, send).json_call(method, &path, body.as_deref())
}
