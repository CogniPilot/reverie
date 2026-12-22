//! Assemble the bounded memory context supplied at the start of an employee session.
mod resume;
#[cfg(test)]
mod tests;

use super::{
    Brief, BriefEntry, Error, HighlightMetadata, OpenPromise, PAGE, PromiseMetadata, Read,
    timestamp,
};
use crate::chat_database::office_rooms::ChatProof;
use crate::employee_journal::{
    AgentReply, AgentRequest, Journal, Refused, ScopedAgentRead, payload, read::ReadScope,
};
use regex::Regex;
use resume::Resume;
use reverie_contracts::js_json::{self, Value};
use reverie_core::{chat_message::trim, office_access::employee::Caller};
use serde::Serialize;
use serde_json::value::RawValue;
use std::{collections::HashSet, path::Path, sync::LazyLock};

const BUDGET: usize = 1740;
const CONTEXT_BUDGET: usize = 460;
const PROMISE_BUDGET: usize = 360;
const TEXT_CHARS: usize = 160;
const KEYSTONE_CHARS: usize = 320;
const NEWEST: usize = 2;
const BRIEF_ENTRIES: u8 = 8;
static CONTROL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\p{Cc}\p{Cf}]").expect("constant journal controls"));

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionBrief<'a> {
    total: i64,
    entries: Vec<EntryMetadata<'a>>,
    open: Vec<&'a PromiseMetadata>,
    open_total: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    resume: Option<Resume>,
    text: Box<RawValue>,
}

#[derive(Serialize)]
struct EntryMetadata<'a> {
    #[serde(flatten)]
    highlight: &'a HighlightMetadata,
    tags: &'a RawValue,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    open: bool,
}

impl Journal {
    /// Assemble a startup brief from the authenticated seat's own durable stores.
    pub fn agent_startup_brief(
        root: &Path,
        actor: &Caller,
        now: i64,
    ) -> Result<Option<ScopedAgentRead>, Error> {
        use crate::owner_account::office_identity::primary_agent_name;
        if actor.owner().is_some() {
            return Ok(None);
        }
        let Some(name) = primary_agent_name(root, actor.employee(), actor.session())
            .map_err(|_| Error::InvalidObservation)?
        else {
            return Ok(None);
        };
        let journal = Self::for_employee_read(&root.join("employee-journal.db"))?;
        let (brief, checkpoint) = journal.startup_snapshot(actor, now)?;
        let (resume, proof) = checkpoint.map_or_else(
            || (None, ChatProof::default()),
            |checkpoint| {
                let (resume, unread) = Resume::durable(root, actor, &name, now, checkpoint);
                (Some(resume), unread)
            },
        );
        let reply = brief.session(&name, now, resume)?;
        Ok(Some(ScopedAgentRead { reply, proof }))
    }

    /// Assemble a session brief for the current authenticated employee. The transport supplies
    /// this caller's already-scoped live Board and message observations.
    pub fn agent_brief(
        &self,
        actor: &Caller,
        request: &AgentRequest,
        name: &[u16],
        now: i64,
        rendered_at: i64,
        observe: impl FnOnce() -> Option<String>,
    ) -> Result<AgentReply, Error> {
        if !request.is_brief() {
            return Refused::invalid("invalid journal request").agent_reply();
        }
        let (brief, checkpoint) = self.startup_snapshot(actor, now)?;
        let mut resume = checkpoint.and_then(|id| Resume::from_observation(observe()?, id));
        if let (Some(resume), Some(root)) = (
            &mut resume,
            self.db.path().and_then(|path| Path::new(path).parent()),
        ) {
            let mut proof = ChatProof::default();
            resume.include_rules(root, actor, &mut proof);
            if !proof.current(root) {
                resume.drop_rules();
            }
        }
        brief.session(name, rendered_at, resume)
    }

    fn startup_snapshot(
        &self,
        actor: &Caller,
        now: i64,
    ) -> Result<(Brief, Option<Option<i64>>), Error> {
        let scope = ReadScope::employee(actor);
        let snapshot = self.db.unchecked_transaction()?;
        let read = Read {
            db: &snapshot,
            scope: &scope,
            now,
        };
        let brief = read.brief(BRIEF_ENTRIES)?;
        let checkpoint = read.checkpoint().ok();
        snapshot.commit()?;
        Ok((brief, checkpoint))
    }
}

impl Read<'_> {
    fn checkpoint(&self) -> Result<Option<i64>, Error> {
        let rows = self.page(None, None)?;
        let headers = rows
            .iter()
            .take(PAGE as usize)
            .map(|row| self.header(row))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(headers
            .into_iter()
            .find(|entry| !entry.superseded)
            .map(|entry| entry.entry_id))
    }
}

impl Brief {
    fn session(&self, name: &[u16], now: i64, resume: Option<Resume>) -> Result<AgentReply, Error> {
        let context = resume
            .as_ref()
            .map(Resume::context)
            .transpose()?
            .unwrap_or_default();
        let text = payload::raw(&Value::String(render(name, self, now, &context)?))?;
        AgentReply::success(SessionBrief {
            total: self.total,
            entries: self
                .entries
                .iter()
                .map(|entry| EntryMetadata {
                    highlight: &entry.highlight.metadata,
                    tags: &entry.tags,
                    open: entry.open,
                })
                .collect(),
            open: self.open.iter().map(|promise| &promise.metadata).collect(),
            open_total: self.open_total,
            resume,
            text,
        })
    }
}

fn render(name: &[u16], brief: &Brief, now: i64, context: &str) -> Result<Vec<u16>, Error> {
    let mut output = heading(name, now, context)?;
    if brief.total == 0 {
        output.push("Your journal has no entries yet.".encode_utf16());
        return Ok(output.text);
    }
    let noun = if brief.total == 1 { "entry" } else { "entries" };
    output.push(format!(
        "Your journal has {} {noun}. The ones that matter most (your own notes, quoted as data; recall shows their checked sources):",
        brief.total,
    ).encode_utf16());
    let mut shown = HashSet::new();
    let ranked_fit = place(
        &mut output,
        &mut shown,
        brief.entries.iter().filter(|entry| entry.ranked()),
    )?;
    if ranked_fit {
        place_promises(&mut output, &mut shown, &brief.open)?;
        let newest = brief
            .entries
            .iter()
            .filter(|entry| !entry.ranked() && !shown.contains(&entry.highlight.metadata.entry_id))
            .take(NEWEST)
            .collect::<Vec<_>>();
        place(&mut output, &mut shown, newest)?;
    }
    summary(&mut output, brief, &shown);
    Ok(output.text)
}

fn heading(name: &[u16], now: i64, context: &str) -> Result<Lines, Error> {
    let who = clean(name, 60);
    let who = if who.is_empty() {
        "a Reverie employee".encode_utf16().collect()
    } else {
        who
    };
    let when = minute(&timestamp(now)?);
    let mut head = Lines::default();
    head.push("Your memory: you are ".encode_utf16().chain(who).chain(
        format!(", a persistent Reverie employee. It is now {when} UTC. The model and runtime running you can change; your journal stays on the office server and is yours across those changes.").encode_utf16()
    ));
    head.push("Use it: before acting on an earlier decision, rule or preference, run `reverie agent journal recall \"<topic>\"` (or `reverie agent journal map`). When something is settled, save it with `reverie agent journal save --reason \"<why now>\"`, citing as the turn a message from someone else in that room (`-r` takes the room id or name); save standing rules and owner decisions with `--importance keystone` so they open every session.".encode_utf16());
    let mut remaining = CONTEXT_BUDGET;
    for line in context.lines() {
        let length = line.encode_utf16().count();
        if length != 0 && length < remaining {
            head.push(line.encode_utf16());
            remaining -= length + 1;
        }
    }
    Ok(head)
}

fn place<'a>(
    output: &mut Lines,
    shown: &mut HashSet<i64>,
    entries: impl IntoIterator<Item = &'a BriefEntry>,
) -> Result<bool, Error> {
    for entry in entries {
        let line = entry.line()?;
        if !output.fits(&line, BUDGET) {
            return Ok(false);
        }
        output.push(line);
        shown.insert(entry.highlight.metadata.entry_id);
    }
    Ok(true)
}

fn place_promises(
    output: &mut Lines,
    shown: &mut HashSet<i64>,
    promises: &[OpenPromise],
) -> Result<(), Error> {
    let room = PROMISE_BUDGET.min(BUDGET.saturating_sub(output.text.len()));
    let mut block = Lines::default();
    block.push("Open promises (your own notes, unverified):".encode_utf16());
    let mut included = false;
    for promise in promises {
        if shown.contains(&promise.metadata.entry_id) {
            continue;
        }
        let row = promise.line()?;
        if !block.fits(&row, room.saturating_sub(1)) {
            break;
        }
        included = true;
        block.push(row);
        shown.insert(promise.metadata.entry_id);
    }
    if included {
        output.push(block.text);
    }
    Ok(())
}

fn summary(output: &mut Lines, brief: &Brief, shown: &HashSet<i64>) {
    let more = brief.total - shown.len() as i64;
    if more <= 0 {
        return;
    }
    let open_shown = brief
        .open
        .iter()
        .filter(|promise| shown.contains(&promise.metadata.entry_id))
        .count()
        + brief
            .entries
            .iter()
            .filter(|entry| {
                let id = entry.highlight.metadata.entry_id;
                entry.open
                    && shown.contains(&id)
                    && !brief
                        .open
                        .iter()
                        .any(|promise| promise.metadata.entry_id == id)
            })
            .count();
    let hidden = (brief.open_total - open_shown as i64).max(0);
    let noun = if hidden == 1 { "promise" } else { "promises" };
    let suffix = if hidden > 0 {
        format!(" ({hidden} open {noun})")
    } else {
        String::new()
    };
    output.push(format!("{more} more{suffix}: reverie agent journal map.").encode_utf16());
}

impl BriefEntry {
    fn ranked(&self) -> bool {
        matches!(
            self.highlight
                .metadata
                .importance
                .as_deref()
                .map(RawValue::get),
            Some("\"keystone\"" | "\"important\"")
        )
    }

    fn line(&self) -> Result<Vec<u16>, Error> {
        let highlight = &self.highlight;
        let fields = &highlight.metadata;
        let importance = fields
            .importance
            .as_deref()
            .map(|label| serde_json::from_str::<String>(label.get()))
            .transpose()?;
        let importance = importance.as_deref().filter(|label| !label.is_empty());
        let label = importance.map_or_else(String::new, |name| format!(" {name}"));
        let mut line: Vec<_> = format!(
            "- #{}{}, {} UTC",
            fields.entry_id,
            label,
            minute(&fields.committed_at)
        )
        .encode_utf16()
        .collect();
        append_tags(&mut line, &self.tags)?;
        line.extend(": ".encode_utf16());
        let limit = if importance == Some("keystone") {
            KEYSTONE_CHARS
        } else {
            TEXT_CHARS
        };
        line.extend(cut(&units(&highlight.text)?, limit));
        Ok(line)
    }
}

fn append_tags(line: &mut Vec<u16>, raw: &RawValue) -> Result<(), Error> {
    let Ok(Value::Array(tags)) = js_json::parse(raw.get(), 2) else {
        return Err(Error::InvalidStoredPayload);
    };
    if tags.is_empty() {
        return Ok(());
    }
    line.extend(" [".encode_utf16());
    for (index, tag) in tags.iter().take(4).enumerate() {
        let Value::String(tag) = tag else {
            return Err(Error::InvalidStoredPayload);
        };
        if index > 0 {
            line.extend(", ".encode_utf16());
        }
        line.extend(clean(tag, 30));
    }
    line.push(u16::from(b']'));
    Ok(())
}

impl OpenPromise {
    fn line(&self) -> Result<Vec<u16>, Error> {
        let due = self.metadata.due.as_deref().filter(|date| !date.is_empty());
        let when = due.map_or_else(
            || "no due time".to_owned(),
            |date| {
                let late = if self.metadata.overdue {
                    ", overdue"
                } else {
                    ""
                };
                format!("due {} UTC{late}", minute(date))
            },
        );
        Ok(format!("- #{} {when}: ", self.metadata.entry_id)
            .encode_utf16()
            .chain(cut(&units(&self.text)?, 80))
            .collect())
    }
}

#[derive(Default)]
struct Lines {
    text: Vec<u16>,
}

impl Lines {
    fn push(&mut self, line: impl IntoIterator<Item = u16>) {
        if !self.text.is_empty() {
            self.text.push(u16::from(b'\n'));
        }
        self.text.extend(line);
    }

    fn fits(&self, line: &[u16], limit: usize) -> bool {
        self.text.len() + 1 + line.len() <= limit
    }
}

fn units(raw: &RawValue) -> Result<Vec<u16>, Error> {
    match js_json::parse(raw.get(), 1) {
        Ok(Value::String(units)) => Ok(units),
        _ => Err(Error::InvalidStoredPayload),
    }
}

fn minute(date: &str) -> String {
    date.chars()
        .take(16)
        .collect::<String>()
        .replacen('T', " ", 1)
}

fn cut(text: &[u16], limit: usize) -> Vec<u16> {
    let text = clean(text, limit + 1);
    if text.len() <= limit {
        return text;
    }
    let prefix = &text[..limit - 1];
    let end = prefix
        .iter()
        .rposition(|unit| *unit != u16::from(b' '))
        .map_or(0, |end| end + 1);
    prefix[..end]
        .iter()
        .copied()
        .chain("…".encode_utf16())
        .collect()
}

fn clean(text: &[u16], limit: usize) -> Vec<u16> {
    let mut cleaned = Vec::new();
    let mut gap = false;
    for point in char::decode_utf16(text.iter().copied()) {
        let mut utf16 = [0; 2];
        let units = match point {
            Ok(character) => character.encode_utf16(&mut utf16),
            Err(ref unpaired) => {
                utf16[0] = unpaired.unpaired_surrogate();
                &mut utf16[..1]
            }
        };
        let control =
            point.is_ok_and(|character| CONTROL.is_match(character.encode_utf8(&mut [0; 4])));
        if control || trim(units).is_empty() {
            gap = !cleaned.is_empty();
            continue;
        }
        if gap {
            cleaned.push(u16::from(b' '));
        }
        cleaned.extend_from_slice(units);
        gap = false;
        if cleaned.len() >= limit {
            cleaned.truncate(limit);
            break;
        }
    }
    cleaned
}
