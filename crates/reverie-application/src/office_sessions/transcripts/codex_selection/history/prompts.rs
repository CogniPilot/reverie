use crate::office_sessions::transcripts::{
    observations::{blank, object, text},
    response_wire::{named, trim},
};
use reverie_contracts::js_json::{Object, Value};

const MAX_PREVIEW: usize = 200;

#[derive(Default)]
pub(super) struct Previews {
    event: Option<Vec<u16>>,
    fallback: Option<Vec<u16>>,
}

impl Previews {
    pub(super) fn observe(&mut self, row: &Object, payload: &Object, first: bool) {
        if first && self.event.is_some() {
            return;
        }
        if let Some(content) = event_content(row, payload) {
            if let Some(preview) = preview(content_text(Some(content))) {
                self.event = Some(preview);
            }
        } else if named(row, "type", "response_item")
            && named(payload, "role", "user")
            && (!first || self.fallback.is_none())
        {
            let units = content_text(payload.get("content"));
            if !matches!(trim(&units).first(), Some(35 | 60))
                && let Some(preview) = preview(units)
            {
                self.fallback = Some(preview);
            }
        }
    }

    pub(super) fn finish(self) -> Option<Vec<u16>> {
        self.event.or(self.fallback)
    }
}

fn event_content<'a>(row: &Object, payload: &'a Object) -> Option<&'a Value> {
    if !named(row, "type", "event_msg") {
        return None;
    }
    if named(payload, "type", "user_message") {
        return payload.get("message");
    }
    let item = object(payload.get("item"))?;
    if named(payload, "type", "item_completed") && named(item, "type", "UserMessage") {
        item.get("content")
    } else {
        None
    }
}

fn content_text(content: Option<&Value>) -> Vec<u16> {
    match content {
        Some(Value::String(units)) => units.clone(),
        Some(Value::Array(blocks)) => {
            let parts: Vec<_> = blocks
                .iter()
                .filter_map(|block| object(Some(block)))
                .filter_map(|block| text(block.get("text")))
                .collect();
            parts.join(&[u16::from(b'\n')][..])
        }
        _ => Vec::new(),
    }
}

fn preview(units: Vec<u16>) -> Option<Vec<u16>> {
    let mut result = Vec::new();
    let mut space = false;
    for &unit in trim(&units) {
        if blank(unit) {
            space = true;
            continue;
        }
        if std::mem::take(&mut space) {
            result.push(u16::from(b' '));
        }
        result.push(unit);
        if result.len() > MAX_PREVIEW {
            result.truncate(MAX_PREVIEW);
            result.push(0x2026);
            break;
        }
    }
    (!result.is_empty()).then_some(result)
}
