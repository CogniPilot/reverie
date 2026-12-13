//! A streamed scan of the rooms the application has already authorized.
pub(super) mod history;
use base64::Engine;
use reverie_core::mentions::{
    Cursor, Direction, Matcher, MessageFacts, MessageText, Reason, Scan, select,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    io::{self, BufRead, Read, Write},
    process::ExitCode,
};

// Each wire record represents at most one message, not an entire history window.
const MAX_RECORD_BYTES: u64 = 256 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Header<'a> {
    recent: bool,
    after: (u64, String),
    limit: usize,
    holds: bool,
    #[serde(borrow)]
    name: Text<'a>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Room {
    capped: bool,
    count: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Message<'a> {
    id: String,
    at: u64,
    own: bool,
    deleted: bool,
    addressed: bool,
    #[serde(borrow)]
    text: Text<'a>,
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Text<'a> {
    String(#[serde(borrow)] Cow<'a, str>),
    Units {
        #[serde(borrow)]
        utf16: Cow<'a, str>,
    },
}

impl Text<'_> {
    fn units(&self) -> Option<Vec<u16>> {
        match self {
            Self::String(text) => Some(text.encode_utf16().collect()),
            Self::Units { utf16 } => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(utf16.as_bytes())
                    .ok()?;
                if bytes.len() % 2 != 0 {
                    return None;
                }
                Some(
                    bytes
                        .chunks_exact(2)
                        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                        .collect(),
                )
            }
        }
    }
}

impl Message<'_> {
    fn reasons(&self, matcher: &Matcher) -> Option<Vec<Reason>> {
        let units;
        let text = match &self.text {
            Text::String(text) => MessageText::Utf8(text),
            Text::Units { .. } => {
                units = self.text.units()?;
                MessageText::Utf16(&units)
            }
        };
        Some(matcher.reasons(MessageFacts {
            text,
            own: self.own,
            deleted: self.deleted,
            addressed: self.addressed,
        }))
    }
}

#[derive(Serialize)]
struct Match {
    room: usize,
    row: usize,
    reasons: Vec<&'static str>,
}

struct Findings<T> {
    scans: Vec<Scan>,
    keys: Vec<Cursor>,
    matches: Vec<T>,
}

impl<T: Serialize> Findings<T> {
    fn new() -> Self {
        Self {
            scans: Vec::new(),
            keys: Vec::new(),
            matches: Vec::new(),
        }
    }

    fn matched(&mut self, key: &Cursor, matched: T) {
        self.keys.push(key.clone());
        self.matches.push(matched);
    }

    fn finish(self, recent: bool, after: &Cursor, limit: usize) -> Option<Value> {
        let direction = if recent {
            Direction::Latest
        } else {
            Direction::Forward
        };
        let page = select(direction, after, limit, &self.scans, &self.keys)?;
        let hits: Vec<_> = page
            .indices
            .iter()
            .map(|&index| &self.matches[index])
            .collect();
        let mut value = json!({"hits":hits,"complete":page.complete});
        if let Some(next) = page.next {
            value["next"] = json!({"at":next.at,"id":next.id});
        }
        if recent {
            value["olderOmitted"] = json!(page.older_omitted);
        }
        Some(value)
    }
}

fn record<'a, T: Deserialize<'a>>(
    input: &mut impl BufRead,
    buffer: &'a mut Vec<u8>,
) -> Result<Option<T>, ()> {
    buffer.clear();
    let length = input
        .take(MAX_RECORD_BYTES + 1)
        .read_until(b'\n', buffer)
        .map_err(|_| ())?;
    if length == 0 {
        return Ok(None);
    }
    if length as u64 > MAX_RECORD_BYTES || buffer.last() != Some(&b'\n') {
        return Err(());
    }
    serde_json::from_slice(buffer).map(Some).map_err(|_| ())
}

fn scan(
    input: &mut impl BufRead,
    buffer: &mut Vec<u8>,
    matcher: &Matcher,
    room_index: usize,
    room: Room,
    output: &mut Findings<Match>,
) -> Option<()> {
    let mut last = None;
    for row in 0..room.count {
        let message: Message<'_> = record(input, buffer).ok()??;
        let reasons = message.reasons(matcher)?;
        let key = Cursor {
            at: message.at,
            id: message.id,
        };
        if !reasons.is_empty() {
            output.matched(
                &key,
                Match {
                    room: room_index,
                    row,
                    reasons: reasons.into_iter().map(|reason| reason.as_str()).collect(),
                },
            );
        }
        last = Some(key);
    }
    if let Some(last) = last {
        output.scans.push(Scan {
            last,
            capped: room.capped,
        });
    }
    Some(())
}

fn page(mut input: impl BufRead) -> Option<Value> {
    let mut buffer = Vec::new();
    let Header {
        recent,
        after,
        limit,
        holds,
        name,
    } = record(&mut input, &mut buffer).ok()??;
    let matcher = Matcher::new(&name.units()?, holds);
    drop(name);
    let mut output = Findings::new();
    let mut room_index = 0;
    while let Some(room) = record(&mut input, &mut buffer).ok()? {
        scan(
            &mut input,
            &mut buffer,
            &matcher,
            room_index,
            room,
            &mut output,
        )?;
        room_index += 1;
    }
    let after = Cursor {
        at: after.0,
        id: after.1,
    };
    output.finish(recent, &after, limit)
}

fn run() -> Option<()> {
    let value = page(io::stdin().lock())?;
    writeln!(io::stdout().lock(), "{value}").ok()
}

pub(super) fn entry() -> ExitCode {
    if run().is_some() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_a_truncated_batch_instead_of_returning_partial_hits() {
        let header = r#"{"recent":false,"after":[0,""],"limit":5,"holds":false,"name":"A"}"#;
        let room = r#"{"capped":false,"count":1}"#;
        let message =
            r#"{"id":"m","at":1,"own":false,"deleted":false,"addressed":false,"text":"@A old"}"#;
        let input = format!("{header}\n{room}\n{message}");
        assert!(page(input.as_bytes()).is_none());
        let input = format!("{input}\n");
        assert_eq!(
            page(input.as_bytes()).unwrap()["hits"],
            json!([{"room":0,"row":0,"reasons":["mention"]}])
        );
    }
}
