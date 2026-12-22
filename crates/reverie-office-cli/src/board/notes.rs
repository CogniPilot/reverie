//! Headless access to Board focus, receipts, and poll notes.
use super::{
    entries::Revision,
    write::{Client, Output},
};
use crate::{OfficeRequest, ReadError, RequestMethod, encode_component};
use clap::{Args, Subcommand};
use reverie_contracts::board_state::notes::{AGENTS_PATH, POLLS_PATH};
use serde_json::{Map, Value, json};

#[derive(Subcommand)]
pub(crate) enum Action {
    /// Read an employee's Board focus and receipts.
    ShowFocus { employee: String },
    /// Update an employee's focus or replace their receipt list.
    SetFocus {
        employee: String,
        /// Set the focus. Pass an empty string to clear it.
        #[arg(long)]
        focus: Option<String>,
        /// Replace the receipt list. Repeat for multiple receipts.
        #[arg(long = "receipt")]
        receipts: Vec<String>,
        /// Clear the receipt list.
        #[arg(long, conflicts_with = "receipts")]
        clear_receipts: bool,
        #[command(flatten)]
        revision: Revision,
    },
    /// Read a poll's Board annotation by exact room and message IDs.
    ShowPoll { room: String, message: String },
    /// Annotate a poll by exact room and message IDs.
    SetPoll {
        room: String,
        message: String,
        #[command(flatten)]
        fields: PollFields,
        #[command(flatten)]
        revision: Revision,
    },
}

#[derive(Args)]
pub(crate) struct PollFields {
    /// Set the annotation summary.
    #[arg(long, conflicts_with = "clear_summary")]
    summary: Option<String>,
    #[arg(long)]
    clear_summary: bool,
    /// Set the tradeoff.
    #[arg(long, conflicts_with = "clear_tradeoff")]
    tradeoff: Option<String>,
    #[arg(long)]
    clear_tradeoff: bool,
    /// Recommend an option by ID or label.
    #[arg(long, conflicts_with = "clear_recommendation")]
    recommend: Option<String>,
    /// Explain the recommended option.
    #[arg(long, requires = "recommend")]
    reason: Option<String>,
    #[arg(long)]
    clear_recommendation: bool,
}

impl Action {
    fn call(&self) -> (String, Option<String>) {
        match self {
            Self::ShowFocus { employee } => (path(AGENTS_PATH, &[employee], ""), None),
            Self::ShowPoll { room, message } => (path(POLLS_PATH, &[room, message], "/note"), None),
            Self::SetFocus {
                employee,
                focus,
                receipts,
                clear_receipts,
                revision,
            } => {
                let mut fields = Map::new();
                if let Some(focus) = focus {
                    fields.insert("focus".into(), json!(focus));
                }
                if *clear_receipts || !receipts.is_empty() {
                    fields.insert("receipts".into(), json!(receipts));
                }
                (
                    path(AGENTS_PATH, &[employee], ""),
                    Some(body(fields, revision)),
                )
            }
            Self::SetPoll {
                room,
                message,
                fields,
                revision,
            } => (
                path(POLLS_PATH, &[room, message], "/note"),
                Some(body(fields.body(), revision)),
            ),
        }
    }
}

impl PollFields {
    fn body(&self) -> Map<String, Value> {
        let mut body = Map::new();
        set_or_clear(
            &mut body,
            "summary",
            self.summary.as_ref().map(|text| json!(text)),
            self.clear_summary,
        );
        set_or_clear(
            &mut body,
            "tradeoff",
            self.tradeoff.as_ref().map(|text| json!(text)),
            self.clear_tradeoff,
        );
        let recommendation = self.recommend.as_ref()
            .map(|option| json!({"option": option, "reason": self.reason.as_deref().unwrap_or_default()}));
        set_or_clear(
            &mut body,
            "recommendation",
            recommendation,
            self.clear_recommendation,
        );
        body
    }
}

fn set_or_clear(body: &mut Map<String, Value>, key: &str, value: Option<Value>, clear: bool) {
    if let Some(value) = value.or_else(|| clear.then_some(Value::Null)) {
        body.insert(key.into(), value);
    }
}

fn path(prefix: &str, components: &[&str], suffix: &str) -> String {
    let mut path = prefix.to_owned();
    for (index, part) in components.iter().enumerate() {
        if index != 0 {
            path.push('/');
        }
        encode_component(&mut path, part);
    }
    path.push_str(suffix);
    path
}

fn body(mut fields: Map<String, Value>, revision: &Revision) -> String {
    if let Some(revision) = revision.if_rev {
        fields.insert("ifRev".into(), json!(revision));
    }
    Value::Object(fields).to_string()
}

pub(crate) fn run(
    action: &Action,
    base: &str,
    headers: Vec<(&'static str, String)>,
    worker: bool,
    send: impl FnMut(OfficeRequest<'_>) -> std::result::Result<String, ReadError>,
) -> std::result::Result<Output, String> {
    let (path, body) = action.call();
    let method = if body.is_some() {
        RequestMethod::Put
    } else {
        RequestMethod::Get
    };
    Client::new(base, headers, worker, send).json_call(method, &path, body.as_deref())
}
