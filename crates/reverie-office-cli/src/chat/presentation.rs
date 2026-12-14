use super::{PART_UNITS, View, wire};
use jiff::{Timestamp, tz::TimeZone};
use reverie_contracts::js_json::{self, Object, Value};
use std::fmt::Write as _;
use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};

pub fn render(view: &View) -> String {
    let Some(data) = wire::object(Some(&view.data)) else {
        return String::new();
    };
    let zone = wire::text(data, "timeZone")
        .and_then(|key| reverie_time_zone::load_zone(&key))
        .unwrap_or(TimeZone::UTC);
    if view.exact {
        return wire::object(data.get("message")).map_or(String::new(), |message| {
            line(message, &zone, view, &view.members)
        });
    }
    let members = data.get("members").unwrap_or(&view.members);
    let messages = wire::messages(data).unwrap_or_default();
    let mut lines: Vec<_> = messages
        .iter()
        .filter_map(|message| wire::object(Some(message)))
        .map(|message| line(message, &zone, view, members))
        .collect();
    if lines.is_empty() {
        lines.push("No messages in this page.".to_owned());
    }
    if data.get("more") == Some(&Value::Bool(true)) {
        lines.push(
            "More unread messages remain. Run the same command for the next page.".to_owned(),
        );
    }
    lines.join("\n")
}

fn line(message: &Object, zone: &TimeZone, view: &View, members: &Value) -> String {
    let from = wire::object(message.get("from"));
    let name = from
        .and_then(|from| wire::units(from.get("name")))
        .unwrap_or_default();
    let kind = from.and_then(|from| wire::text(from, "kind"));
    let mut line = stamp(message.get("at"), zone);
    let id = wire::text(message, "id").filter(|id| uuid(id));
    if let Some(id) = &id {
        let _ = write!(line, " [{id}]");
    }
    let from = match kind.as_deref() {
        Some("user") => "USER".to_owned(),
        Some("system") => "*".to_owned(),
        Some("external") => format!("EXTERNAL {} [untrusted external speaker]", quoted(name, 80)),
        _ => quoted(name, 80),
    };
    let recipients = recipients(message, members);
    let _ = write!(line, " {from}{recipients}: ");
    if message.get("deleted") == Some(&Value::Bool(true))
        || wire::object(message.get("deleted")).is_some()
    {
        line.push_str("[deleted]");
        return line;
    }
    body(&mut line, message, view, id.as_deref());
    attachments(&mut line, message, &view.room);
    if wire::object(message.get("edited")).is_some() {
        line.push_str(" (edited)");
    }
    if wire::object(message.get("pinned")).is_some() {
        line.push_str(" [pinned]");
    }
    line
}

fn stamp(value: Option<&Value>, zone: &TimeZone) -> String {
    let Some(Value::Number(at)) = value else {
        return "?".to_owned();
    };
    Timestamp::from_millisecond(*at as i64).map_or("?".to_owned(), |stamp| {
        stamp
            .to_zoned(zone.clone())
            .strftime("%H:%M %Z")
            .to_string()
    })
}

fn recipients(message: &Object, members: &Value) -> String {
    let Some(rows) = wire::array(message.get("to")) else {
        return String::new();
    };
    let known = wire::array(Some(members)).unwrap_or_default();
    let names: Vec<_> = rows
        .iter()
        .filter_map(|row| wire::units(Some(row)))
        .map(|target| {
            let name = known
                .iter()
                .filter_map(|row| wire::object(Some(row)))
                .find_map(|row| {
                    (wire::units(row.get("sessionId")) == Some(target))
                        .then(|| wire::units(row.get("name")))
                        .flatten()
                })
                .unwrap_or(target);
            quoted(name, 80)
        })
        .collect();
    if names.is_empty() {
        String::new()
    } else {
        format!(" -> {}", names.join(", "))
    }
}

fn body(line: &mut String, message: &Object, view: &View, id: Option<&str>) {
    let text = wire::units(message.get("text")).unwrap_or_default();
    if let Some(part) = view.part {
        let part = part as usize;
        let start = char_end(text, (part - 1) * PART_UNITS);
        let end = start + char_end(&text[start..], PART_UNITS);
        let count = char::decode_utf16(text.iter().copied())
            .count()
            .div_ceil(PART_UNITS)
            .max(1);
        let _ = write!(
            line,
            "{} [part {part} of {count}",
            quoted(&text[start..end], PART_UNITS)
        );
        if part < count {
            continuation(line, &view.room, id, part + 1, "next");
        }
        line.push(']');
    } else if view.exact {
        line.push_str(&quoted(text, usize::MAX));
    } else {
        line.push_str(&quoted(text, PART_UNITS));
        let count = char::decode_utf16(text.iter().copied()).count();
        if count > PART_UNITS {
            let _ = write!(line, " [{} characters omitted", count - PART_UNITS);
            continuation(line, &view.room, id, 2, "continue");
            line.push(']');
        }
    }
}

fn continuation(line: &mut String, room: &str, id: Option<&str>, part: usize, label: &str) {
    if let Some(id) = id.filter(|_| uuid(room)) {
        let _ = write!(
            line,
            "; {label}: reverie chat read --room {room} --message {id} --part {part}"
        );
    }
}

fn attachments(line: &mut String, message: &Object, room: &str) {
    let attachments = wire::array(message.get("attachments")).unwrap_or_default();
    for file in attachments
        .iter()
        .filter_map(|file| wire::object(Some(file)))
    {
        let name = wire::units(file.get("name")).unwrap_or_default();
        if file.get("linked") == Some(&Value::Bool(true))
            && let Some(path) = wire::units(file.get("path"))
        {
            let _ = write!(line, " [linked file: {}]", quoted(path, 400));
            continue;
        }
        let _ = write!(line, " [attached: {}", quoted(name, 200));
        if let Some(id) = wire::text(file, "id").filter(|id| uuid(id) && uuid(room)) {
            let _ = write!(line, " /api/v1/chatrooms/{room}/files/{id}");
        }
        line.push(']');
    }
}

fn uuid(value: &str) -> bool {
    uuid::Uuid::parse_str(value)
        .is_ok_and(|id| id.hyphenated().to_string().eq_ignore_ascii_case(value))
}

fn char_end(text: &[u16], count: usize) -> usize {
    char::decode_utf16(text.iter().copied())
        .take(count)
        .map(|decoded| decoded.map_or(1, char::len_utf16))
        .sum()
}

fn quoted(text: &[u16], count: usize) -> String {
    let end = char_end(text, count);
    let mut units = text[..end].to_vec();
    if end < text.len() {
        units.push(0x2026);
    }
    let mut json = String::new();
    js_json::quote(&mut json, &units);
    let mut output = String::new();
    for character in json.chars() {
        if escape(character) {
            for code in character.encode_utf16(&mut [0; 2]) {
                let _ = write!(output, "\\u{code:04x}");
            }
        } else {
            output.push(character);
        }
    }
    output
}

fn escape(character: char) -> bool {
    matches!(
        character.general_category(),
        GeneralCategory::Control
            | GeneralCategory::Format
            | GeneralCategory::LineSeparator
            | GeneralCategory::ParagraphSeparator
    ) || matches!(character,
            '\u{00a0}' | '\u{034f}' | '\u{115f}' | '\u{1160}' | '\u{1680}' | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}'
            | '\u{2000}'..='\u{200a}' | '\u{201c}'..='\u{201f}' | '\u{202f}' | '\u{2033}' | '\u{205f}' | '\u{2800}'
            | '\u{3000}' | '\u{301d}'..='\u{301f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{ff02}' | '\u{ffa0}' | '\u{e0100}'..='\u{e01ef}')
}
