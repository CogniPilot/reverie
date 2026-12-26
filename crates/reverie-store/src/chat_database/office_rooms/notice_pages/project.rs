use super::{Cursor, Disposition, Error, NoticeSelection};
use reverie_contracts::pane_text::{Style, quote};
use reverie_core::chat_delivery::AlertMode;
use serde_json::{
    Value, json,
    value::{RawValue, to_raw_value},
};
use std::fmt::Write as _;

pub(super) struct Entry {
    pub(super) id: String,
    pub(super) at: f64,
    pub(super) disposition: Option<Disposition>,
    pub(super) state: &'static str,
    pub(super) digest: String,
    pub(super) sender: String,
    pub(super) excerpt: String,
}

impl Entry {
    fn reference(&self, room: &str) -> Value {
        json!({"roomId":room,"messageId":self.id,"at":self.at,"sourceDigest":self.digest})
    }

    fn disposition(&self) -> &'static str {
        self.disposition.map_or("pending", Disposition::as_str)
    }

    fn message(&self, room: &str) -> Value {
        json!({
            "roomId":room,"messageId":self.id,"at":self.at,"room":room,
            "sourceDigest":self.digest,
            "sender":self.sender,"role":"owner","excerpt":self.excerpt,
            "state":self.state,"attention":{"disposition":self.disposition()},
        })
    }
}

pub(super) fn render(
    selection: &NoticeSelection,
    room: &str,
    mode: AlertMode,
    mut entries: Vec<Entry>,
    next: Option<Cursor>,
    inconclusive: bool,
) -> Result<Box<RawValue>, Error> {
    entries.sort_by(|a, b| b.at.total_cmp(&a.at).then_with(|| b.id.cmp(&a.id)));
    let references: Vec<_> = entries.iter().map(|entry| entry.reference(room)).collect();
    if let NoticeSelection::Bulk { .. } = selection {
        if inconclusive {
            return Err(Error::Limit(
                "Office could not verify a complete notice selection",
            ));
        }
        let mut payload = json!({"sourceReferences":references});
        if let Some(next) = next {
            payload["next"] = json!(next);
        }
        return Ok(to_raw_value(&payload)?);
    }
    let shown = entries.iter().take(6).collect::<Vec<_>>();
    let coverage = coverage(room, next, inconclusive);
    let text = render_text(room, entries.len(), &shown, &coverage);
    Ok(to_raw_value(&json!({
        "phoneMode":match mode { AlertMode::Ring => "ring", AlertMode::Vibrate => "vibrate", AlertMode::Silent => "silent" },
        "total":entries.len(),"omitted":entries.len()-shown.len(),
        "messages":shown.iter().map(|entry| entry.message(room)).collect::<Vec<_>>(),
        "text":text,"sourceReferences":references,"historyCoverage":coverage,
    }))?)
}

fn coverage(room: &str, next: Option<Cursor>, inconclusive: bool) -> Value {
    let mut covered = json!({"roomId":room});
    if let Some(next) = next {
        covered["before"] = json!(next);
    }
    let bounded = inconclusive || covered.get("before").is_some();
    json!({"state":if bounded {"bounded"} else {"complete"}, "rooms":if bounded {vec![covered]} else {Vec::new()}})
}

fn render_text(room: &str, total: usize, shown: &[&Entry], coverage: &Value) -> String {
    let mut summary = format!("{} notices in {}.", total, quoted(room));
    for entry in shown {
        let _ = write!(
            summary,
            "\n{} [{}] {} {}",
            quoted(&entry.id),
            entry.disposition(),
            entry.sender,
            entry.excerpt
        );
    }
    if let Some(before) = coverage["rooms"][0].get("before") {
        let at = before["at"].as_u64().unwrap_or_default();
        let id = before["id"].as_str().unwrap_or_default();
        let _ = write!(
            summary,
            "\nNext page uses --before-at {at} --before-id {}.",
            quoted(id)
        );
    } else if coverage["state"] == "bounded" {
        summary
            .push_str("\nHistory coverage is bounded by available reply or replacement evidence.");
    }
    summary
}

fn quoted(value: &str) -> String {
    quote(
        &value.encode_utf16().collect::<Vec<_>>(),
        200,
        Style::Strict,
    )
}
