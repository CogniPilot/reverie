use super::{PART_UNITS, View, wire};
use jiff::{Timestamp, tz::TimeZone};
use reverie_contracts::{
    js_json::{Object, Value},
    pane_text::{Style, char_end, quote},
};
use std::fmt::Write as _;

pub fn render(view: &View) -> String {
    let Some(data) = wire::object(Some(&view.data)) else {
        return String::new();
    };
    if view.pins {
        return pins(data);
    }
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

fn pins(data: &Object) -> String {
    let pins = wire::array(data.get("pins")).unwrap_or_default();
    if pins.is_empty() {
        return "(nothing pinned)".to_owned();
    }
    pins.iter()
        .filter_map(|pin| wire::object(Some(pin)))
        .map(pin_line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn pin_line(message: &Object) -> String {
    let id = wire::text(message, "id")
        .filter(|id| uuid(id))
        .unwrap_or_else(|| "?".into());
    let by = wire::object(message.get("pinned"))
        .and_then(|pin| wire::units(pin.get("by")))
        .map_or_else(|| "?".into(), |by| quoted(by, 40));
    let body = wire::units(message.get("text")).unwrap_or_default();
    let mut line = format!("{id}  pinned by {by}: {}", quoted(body, PART_UNITS));
    if char_end(body, PART_UNITS) < body.len() && id != "?" {
        let _ = write!(line, " [full pin: use --json or read message {id}]");
    }
    line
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

fn quoted(text: &[u16], count: usize) -> String {
    quote(text, count, Style::Strict)
}
