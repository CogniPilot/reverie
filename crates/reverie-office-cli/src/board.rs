//! The Board HTTP client renders the server's cards and forwards its filters.
pub(super) mod decision;
pub(super) mod entries;
pub(super) mod import;
pub(super) mod notes;
pub(super) mod track;
pub(super) mod write;
use super::{INVALID, Result, encode_component};
use clap::{Args, Subcommand};
use reverie_contracts::{
    board_attention::WAITING_PATH,
    board_issues::{ISSUE_STATUSES, valid_id},
    board_view,
    js_json::{self, Object, Value},
};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::{collections::HashMap, fmt::Write as _};

#[derive(Subcommand)]
pub(super) enum Action {
    /// Show the Board or request a focused list of cards.
    #[command(
        after_help = "Examples\n  reverie office board show --mine --status doing,todo --json\n  reverie office board show --owner Reviewer --tag merge --json --fields id,title,status\n\nFilters run on the Office server. --mine requires an employee session."
    )]
    Show(Filters),
    /// List cards with optional server-side filters.
    #[command(
        after_help = "Example\n  reverie office board list --owner 'Casey Lee' --status doing --fields id,title --json\nSign in with reverie login, pipe an owner session with --session-stdin, or use\nyour laptop identity. --mine requires an employee session."
    )]
    List(Filters),
    /// Show decisions and polls still waiting for the owner.
    #[command(
        after_help = "Example\n  reverie office board waiting --session-stdin --json\nSign in with reverie login or pipe an owner session for this read."
    )]
    Waiting,
    /// Read, file, update or tag cards through the Board API.
    #[command(subcommand, visible_alias = "issue")]
    Card(Card),
    /// Read or record pull request heads, reviews, applied bodies, gates and CI.
    #[command(
        subcommand,
        after_help = "Examples\n  reverie board track show i-1234\n  reverie board track review i-1234 abcdef0 --kind text --verdict GO --body-file PR.md\n  reverie board track applied i-1234 abcdef0 --body-file PR.md\n\nThe Office checks grants and the latest head. Applied exits 4 if the body was saved as unapproved."
    )]
    Track(track::Action),
    /// Read decisions, propose choices, or record the owner's answer.
    #[command(
        subcommand,
        after_help = "Examples\n  reverie board decision add 'Ship today?' --option Ship --option Hold --recommend Hold\n  reverie office board decision show d-release --session-stdin --json\n  reverie office board decision choose d-release Hold --if-decision KEY --session-stdin\n\nThe owner reads the current decision key with show before choosing. The Office checks all grants."
    )]
    Decision(decision::Action),
    /// List and update Board milestones, wins, blockers and marks.
    #[command(
        subcommand,
        after_help = "Examples\n  reverie office board entries list milestones --json\n  reverie office board entries add-milestone 'Ship 1.42' --due 2026-12-18\n  reverie office board entries clear-blocker b-1234 --if-rev 9"
    )]
    Entries(entries::Action),
    /// Read or update employee focus and poll notes.
    #[command(
        subcommand,
        after_help = "Examples\n  reverie office board notes set-focus e-casey --focus 'Review the release' --receipt i-a1b2c3d4\n  reverie office board notes show-poll room-id message-id --json\n  reverie office board notes set-poll room-id message-id --recommend Ship --reason 'CI passed' --if-rev 12"
    )]
    Notes(notes::Action),
    /// Import schedule and Board content files through the Office API.
    #[command(
        after_help = "Example\n  reverie office board import --schedule schedule-data.json --content content.json --dry-run --json"
    )]
    Import(import::Import),
    /// Import schedule files into the timeline.
    #[command(subcommand)]
    Schedule(import::Schedule),
}

#[derive(Args, Default)]
pub(super) struct Filters {
    /// Include your assigned cards. Combine with --owner to include another owner.
    #[arg(long)]
    mine: bool,
    /// Filter by an owner ID or name. Repeat or pass a comma-separated list.
    #[arg(long)]
    owner: Vec<String>,
    /// Filter by card status. Repeat or pass a comma-separated list.
    #[arg(long)]
    status: Vec<String>,
    /// Filter by tag. Repeat or pass a comma-separated list.
    #[arg(long)]
    tag: Vec<String>,
    /// Return only the named comma-separated fields with --json.
    #[arg(long)]
    fields: Option<String>,
}

#[derive(Subcommand)]
pub(super) enum Card {
    /// Show exactly one card without loading the full Board.
    Show { id: String },
    /// File a card. The Office applies the current caller's planning permissions.
    Add(Box<write::Add>),
    /// Change several fields in a single revision. Omitted fields are kept.
    Set(Box<write::Set>),
    /// Move a card to a status. The Office requires reasons for blocked and wontdo.
    Move(write::Move),
    /// Add or remove tags using the exact revision that was read.
    Tag(write::Tag),
}

impl Filters {
    fn filtered(&self) -> bool {
        self.mine
            || !self.owner.is_empty()
            || !self.status.is_empty()
            || !self.tag.is_empty()
            || self.fields.is_some()
    }

    fn path(&self, json: bool) -> Result<String> {
        if let Some(fields) = &self.fields {
            if fields.split(',').all(|field| field.trim().is_empty()) {
                return Err((
                    "invalid_fields",
                    "--fields needs at least one field name, e.g. id,title,status",
                ));
            }
            if !json {
                return Err((
                    "fields_require_json",
                    "--fields selects JSON fields; add --json",
                ));
            }
        }
        let mut path = String::from("/api/board/issues");
        if self.mine {
            parameter(&mut path, "mine", "true");
        }
        for (name, values) in [
            ("owner", &self.owner),
            ("status", &self.status),
            ("tag", &self.tag),
        ] {
            for value in values {
                parameter(&mut path, name, value);
            }
        }
        if let Some(fields) = &self.fields {
            parameter(&mut path, "fields", fields);
        }
        Ok(path)
    }
}

fn parameter(path: &mut String, key: &str, value: &str) {
    path.push(if path.contains('?') { '&' } else { '?' });
    path.push_str(key);
    path.push('=');
    encode_component(path, value);
}

pub(super) fn path(action: &Action, json: bool) -> Result<String> {
    match action {
        Action::Waiting => Ok(WAITING_PATH.into()),
        Action::Card(Card::Show { id }) if valid_id(id) => {
            let mut path = String::from("/api/board/issues/");
            encode_component(&mut path, id);
            Ok(path)
        }
        Action::Card(_) => Err(("invalid_issue", "Use an exact Board card ID")),
        Action::Track(_)
        | Action::Decision(_)
        | Action::Entries(_)
        | Action::Notes(_)
        | Action::Import(_)
        | Action::Schedule(_) => Err(INVALID),
        Action::Show(filters) if !filters.filtered() => Ok(board_view::PATH.into()),
        Action::Show(filters) | Action::List(filters) => filters.path(json),
    }
}

#[derive(Deserialize)]
struct Reply {
    success: bool,
    data: Box<RawValue>,
}

pub(super) fn report(action: &Action, json: bool, raw: &str) -> Result<(String, String)> {
    let Reply {
        success: true,
        data,
    } = serde_json::from_str(raw).map_err(|_| INVALID)?
    else {
        return Err(INVALID);
    };
    let Value::Object(board) = js_json::parse(data.get(), 128).map_err(|_| INVALID)? else {
        return Err(INVALID);
    };
    if matches!(action, Action::Waiting) {
        return Ok((data.get().to_owned(), waiting_report(&board)?));
    }
    let Some(Value::Number(rev)) = board.get("rev") else {
        return Err(INVALID);
    };
    if !(0.0..=9_007_199_254_740_991.0).contains(rev) || rev.fract() != 0.0 {
        return Err(INVALID);
    }
    let text = match action {
        Action::Card(Card::Show { id }) => card_report(&board, id, *rev)?,
        Action::Card(_) => return Err(INVALID),
        Action::Track(_)
        | Action::Decision(_)
        | Action::Entries(_)
        | Action::Notes(_)
        | Action::Import(_)
        | Action::Schedule(_)
        | Action::Waiting => {
            return Err(INVALID);
        }
        Action::Show(_) | Action::List(_) if json => {
            array(&board, "issues").ok_or(INVALID)?;
            String::new()
        }
        Action::List(_) => filtered_report(&board, *rev)?,
        Action::Show(filters) if filters.filtered() => filtered_report(&board, *rev)?,
        Action::Show(_) => whole_report(&board, *rev)?,
    };
    Ok((data.get().to_owned(), text))
}

fn waiting_report(board: &Object) -> Result<String> {
    let items = array(board, "items").ok_or(INVALID)?;
    if items.is_empty() {
        return Ok("Nothing is waiting for the owner.".into());
    }
    let mut lines = Vec::with_capacity(items.len());
    for item in items {
        let Value::Object(item) = item else {
            return Err(INVALID);
        };
        let kind = field(item, "kind").ok_or(INVALID)?;
        let key = field(item, "key").ok_or(INVALID)?;
        let text = field(item, "text").ok_or(INVALID)?;
        lines.push(format!("{kind} {key:?}  {text}"));
    }
    Ok(lines.join("\n"))
}

fn card_report(board: &Object, id: &str, rev: f64) -> Result<String> {
    let Some(Value::Object(card)) = board.get("item") else {
        return Err(INVALID);
    };
    if field(card, "id").as_deref() != Some(id) {
        return Err(INVALID);
    }
    let mut text = format!("Board rev {rev} · {id}\n");
    js_json::stringify(board.get("item").ok_or(INVALID)?, &mut text);
    Ok(text)
}

fn filtered_report(board: &Object, rev: f64) -> Result<String> {
    let cards = array(board, "issues").ok_or(INVALID)?;
    let suffix = if cards.len() == 1 { "" } else { "s" };
    let mut text = format!("Board rev {rev} · {} issue{suffix}", cards.len());
    for card in cards.iter().filter_map(object) {
        let owner = field(card, "owner").or_else(|| field(card, "ownerLabel"));
        print_card(&mut text, card, owner.as_deref(), true);
    }
    Ok(text)
}

fn whole_report(board: &Object, rev: f64) -> Result<String> {
    let cards = array(board, "issues").ok_or(INVALID)?;
    let time_zone = field(board, "timeZone").ok_or(INVALID)?;
    let mut text = format!("Board rev {rev} · {time_zone}");
    let names: HashMap<_, _> = array(board, "roster")
        .into_iter()
        .flatten()
        .filter_map(object)
        .filter_map(|person| Some((field(person, "id")?, field(person, "name")?)))
        .collect();
    for status in ISSUE_STATUSES {
        let matching: Vec<_> = cards
            .iter()
            .filter_map(object)
            .filter(|card| field(card, "status").as_deref() == Some(status))
            .collect();
        if matches!(status, "done" | "wontdo") {
            let _ = write!(text, "\n{status}: {}", matching.len());
            continue;
        }
        let _ = write!(text, "\n{status} ({})", matching.len());
        for card in matching {
            let id = field(card, "owner");
            let label = field(card, "ownerLabel");
            let owner = id
                .as_ref()
                .and_then(|id| names.get(id))
                .or(label.as_ref())
                .or(id.as_ref());
            print_card(&mut text, card, owner.map(String::as_str), false);
        }
    }
    append_pace(&mut text, board, &names);
    append_notices(&mut text, board);
    Ok(text)
}

fn append_pace(text: &mut String, board: &Object, names: &HashMap<String, String>) {
    let pace = board.get("pace").and_then(object);
    let milestones = pace
        .and_then(|pace| pace.get("milestones"))
        .and_then(object);
    for row in array(board, "milestones")
        .into_iter()
        .flatten()
        .filter_map(object)
    {
        let id = field(row, "id").unwrap_or_default();
        let title = field(row, "title").unwrap_or_default();
        let due = field(row, "due").unwrap_or_default();
        let _ = write!(text, "\nmilestone {id}  {title}  due {due}");
        if let Some(pace) = milestones
            .and_then(|milestones| milestones.get(&id))
            .and_then(object)
        {
            let verdict = field(pace, "verdict").unwrap_or_default();
            let _ = write!(
                text,
                "  {}/{} {verdict}",
                number(pace, "done"),
                number(pace, "total")
            );
        }
    }
    let Some(owners) = pace.and_then(|pace| pace.get("owners")).and_then(object) else {
        return;
    };
    for (owner, pace) in owners.entries() {
        let Some(pace) = object(pace) else { continue };
        let due = number(pace, "plannedToDate");
        let early = number(pace, "early");
        if due == 0.0 && early == 0.0 {
            continue;
        }
        let id = display_units(owner);
        let owner = names.get(&id).unwrap_or(&id);
        let verdict = field(pace, "verdict").unwrap_or_default();
        let _ = write!(
            text,
            "\npace {owner}: {verdict} ({}/{due} due done, {} h overdue, {early} early)",
            number(pace, "doneOfPlanned"),
            number(pace, "overdueHours")
        );
    }
}

fn append_notices(text: &mut String, board: &Object) {
    for blocker in open_cards(board, "blockers") {
        let _ = write!(
            text,
            "\nblocker {}  [{}] {} · {}",
            field(blocker, "id").unwrap_or_default(),
            field(blocker, "sev").unwrap_or_default(),
            field(blocker, "text").unwrap_or_default(),
            field(blocker, "owner").unwrap_or_default()
        );
    }
    for decision in open_cards(board, "decisions") {
        let _ = write!(
            text,
            "\ndecision {}  {}",
            field(decision, "id").unwrap_or_default(),
            field(decision, "text").unwrap_or_default()
        );
        if let Some(source) = field(decision, "where").filter(|source| !source.is_empty()) {
            let _ = write!(text, " · {source}");
        }
    }
}

fn open_cards<'a>(board: &'a Object, key: &str) -> impl Iterator<Item = &'a Object> {
    array(board, key)
        .into_iter()
        .flatten()
        .filter_map(object)
        .filter(|row| number(row, "clearedAt") == 0.0)
}

fn number(object: &Object, key: &str) -> f64 {
    match object.get(key) {
        Some(Value::Number(value)) => *value,
        _ => 0.0,
    }
}

fn print_card(output: &mut String, card: &Object, owner: Option<&str>, show_status: bool) {
    let id = field(card, "id").unwrap_or_default();
    let title = field(card, "title").unwrap_or_default();
    let _ = write!(output, "\n  {id}  ");
    if show_status {
        let _ = write!(output, "{}  ", field(card, "status").unwrap_or_default());
    }
    let _ = write!(output, "{title}  · {}", owner.unwrap_or("-"));
    let tags: Vec<_> = array(card, "tags")
        .into_iter()
        .flatten()
        .filter_map(display)
        .collect();
    if !tags.is_empty() {
        let _ = write!(output, "  [{}]", tags.join(", "));
    }
    if let Some(reason) = field(card, "reason").filter(|reason| !reason.is_empty()) {
        let _ = write!(output, "  — {reason}");
    }
}

fn array<'a>(object: &'a Object, key: &str) -> Option<&'a [Value]> {
    match object.get(key)? {
        Value::Array(values) => Some(values),
        _ => None,
    }
}

fn object(value: &Value) -> Option<&Object> {
    match value {
        Value::Object(value) => Some(value),
        _ => None,
    }
}

fn field(object: &Object, key: &str) -> Option<String> {
    display(object.get(key)?)
}

fn display(value: &Value) -> Option<String> {
    let Value::String(units) = value else {
        return None;
    };
    Some(display_units(units))
}

fn display_units(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

#[cfg(test)]
mod tests;
