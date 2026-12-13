//! Indexed mention history reads the existing store through one read-only snapshot.
use super::{Findings, Header, record};
use base64::{Engine, engine::general_purpose::STANDARD};
use reverie_contracts::js_json;
use reverie_core::mentions::{Cursor, Matcher, MessageFacts, MessageText, Scan};
use reverie_store::chat_history::{Error, Snapshot, Source};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, value::RawValue};
use std::{
    borrow::Cow,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request<'a> {
    #[serde(borrow)]
    window: Header<'a>,
    database: Database,
    rooms: Vec<String>,
    session_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Database {
    path: PathBuf,
    device: String,
    inode: String,
}

#[derive(Deserialize)]
struct Message<'a> {
    id: String,
    at: u64,
    #[serde(borrow)]
    from: Sender<'a>,
    #[serde(borrow)]
    text: Option<&'a RawValue>,
    #[serde(borrow)]
    to: Option<&'a RawValue>,
    #[serde(borrow)]
    deleted: Option<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sender<'a> {
    kind: &'a str,
    #[serde(borrow)]
    name: Option<&'a RawValue>,
    session_id: Option<&'a str>,
}

#[derive(Deserialize)]
struct ScalarText<'a>(#[serde(borrow)] Cow<'a, str>);

enum Text<'a> {
    Scalar(Cow<'a, str>),
    Units(Vec<u16>),
}

impl<'a> Text<'a> {
    fn read(value: Option<&'a RawValue>) -> Result<Self, Error> {
        let Some(value) = value else {
            return Ok(Self::Scalar(Cow::Borrowed("")));
        };
        if let Ok(ScalarText(text)) = serde_json::from_str(value.get()) {
            return Ok(Self::Scalar(text));
        }
        match js_json::parse(value.get(), 2) {
            Ok(js_json::Value::String(units)) => Ok(Self::Units(units)),
            _ => Err(Error::InvalidMessage),
        }
    }

    fn matching(&self) -> MessageText<'_> {
        match self {
            Self::Scalar(text) => MessageText::Utf8(text),
            Self::Units(units) => MessageText::Utf16(units),
        }
    }

    fn wire(&self, limit: usize) -> Value {
        match self {
            Self::Scalar(text) => {
                if let Some(prefix) = text
                    .get(..text.len().min(limit))
                    .filter(|text| text.is_ascii())
                {
                    return json!(prefix);
                }
                wire_units(&text.encode_utf16().take(limit).collect::<Vec<_>>())
            }
            Self::Units(units) => wire_units(&units[..units.len().min(limit)]),
        }
    }
}

fn wire_units(units: &[u16]) -> Value {
    if let Ok(text) = String::from_utf16(units) {
        json!(text)
    } else {
        let bytes: Vec<_> = units.iter().flat_map(|unit| unit.to_le_bytes()).collect();
        json!({"utf16":STANDARD.encode(bytes)})
    }
}

fn addressed(value: Option<&RawValue>, session: &str) -> Result<bool, Error> {
    let Some(array) = value.filter(|value| value.get().starts_with('[')) else {
        return Ok(false);
    };
    if let Ok(recipients) = serde_json::from_str::<Vec<&str>>(array.get()) {
        return Ok(recipients.contains(&session));
    }
    let Ok(js_json::Value::Array(recipients)) = js_json::parse(array.get(), 32) else {
        return Err(Error::InvalidMessage);
    };
    let session: Vec<_> = session.encode_utf16().collect();
    Ok(recipients
        .iter()
        .any(|recipient| matches!(recipient, js_json::Value::String(units) if units == &session)))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Match {
    room: usize,
    message_id: String,
    at: u64,
    from: Value,
    from_kind: String,
    reasons: Vec<&'static str>,
    excerpt: Value,
}

struct Query<'a> {
    session: &'a str,
    recent: bool,
    after: &'a Cursor,
    matcher: Matcher,
}

fn observe(
    raw: &str,
    room: usize,
    query: &Query<'_>,
    output: &mut Findings<Match>,
) -> Result<Cursor, Error> {
    let row: Message<'_> = serde_json::from_str(raw).map_err(|_| Error::InvalidMessage)?;
    let key = Cursor {
        at: row.at,
        id: row.id,
    };
    if row.deleted.is_some_and(|value| value.get() != "false")
        || (row.from.kind == "agent" && row.from.session_id == Some(query.session))
    {
        return Ok(key);
    }
    let text = Text::read(row.text)?;
    let reasons = query.matcher.reasons(MessageFacts {
        text: text.matching(),
        own: false,
        deleted: false,
        addressed: addressed(row.to, query.session)?,
    });
    if !reasons.is_empty() {
        output.matched(
            &key,
            Match {
                room,
                message_id: key.id.clone(),
                at: key.at,
                from: Text::read(row.from.name)?.wire(usize::MAX),
                from_kind: row.from.kind.to_owned(),
                reasons: reasons.into_iter().map(|reason| reason.as_str()).collect(),
                excerpt: text.wire(240),
            },
        );
    }
    Ok(key)
}

fn scan_room(
    snapshot: &Snapshot<'_>,
    room: usize,
    id: &str,
    query: &Query<'_>,
    output: &mut Findings<Match>,
) -> Result<(), Error> {
    let mut boundary = None;
    let capped = snapshot.room(id, query.after, query.recent, |raw| {
        let key = observe(raw, room, query, output)?;
        // Reverse scans read the newest message first. Forward scans end at it.
        if !query.recent || boundary.is_none() {
            boundary = Some(key);
        }
        Ok(())
    })?;
    if let Some(last) = boundary {
        output.scans.push(Scan { last, capped });
    }
    Ok(())
}

fn page(request: Request<'_>) -> Option<Value> {
    let Header {
        recent,
        after,
        limit,
        holds,
        name,
    } = request.window;
    let after = Cursor {
        at: after.0,
        id: after.1,
    };
    let query = Query {
        session: &request.session_id,
        recent,
        after: &after,
        matcher: Matcher::new(&name.units()?, holds),
    };
    let source = Source {
        path: request.database.path,
        device: request.database.device.parse().ok()?,
        inode: request.database.inode.parse().ok()?,
    };
    source
        .read(|snapshot| {
            let mut output = Findings::new();
            for (room, room_id) in request.rooms.iter().enumerate() {
                scan_room(snapshot, room, room_id, &query, &mut output)?;
            }
            Ok(output.finish(recent, &after, limit))
        })
        .ok()?
}

fn run() -> Option<()> {
    let mut input = io::stdin().lock();
    let mut buffer = Vec::new();
    let request = record(&mut input, &mut buffer).ok()??;
    let result = page(request)?;
    writeln!(io::stdout().lock(), "{result}").ok()
}

pub(crate) fn entry() -> ExitCode {
    if run().is_some() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
