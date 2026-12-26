use super::{Call, Output, Request, directory_request, discovery, segment_allowed, wire};
use clap::Args;
use reverie_contracts::{
    chat_notice::{HISTORY_PATH, epoch_ms},
    js_json::{Object, Value},
};
use serde::Deserialize;
use serde_json::value::RawValue;

#[derive(Args, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Options {
    /// Channel name or ID.
    #[arg(short = 'r', long)]
    room: Option<String>,
    /// Millisecond timestamp from the previous page.
    #[arg(long, requires = "before_id")]
    before_at: Option<String>,
    /// Message ID from the previous page.
    #[arg(long, requires = "before_at")]
    before_id: Option<String>,
    /// Show messages you previously set aside as stale.
    #[arg(long)]
    #[serde(default)]
    stale: bool,
}

impl Options {
    fn cursor(&self) -> Result<Vec<(&'static str, String)>, String> {
        match (&self.before_at, &self.before_id) {
            (None, None) => Ok(Vec::new()),
            (Some(at), Some(id)) if epoch_ms(at).is_some() && segment_allowed(id) => {
                Ok(vec![("beforeAt", at.clone()), ("beforeId", id.clone())])
            }
            _ => Err("Use paired --before-at EPOCH_MS and --before-id MESSAGE_ID".into()),
        }
    }
}

pub(super) fn run(
    options: Options,
    mut call: impl FnMut(Request) -> Call,
) -> Result<Output, String> {
    let mut query = options.cursor()?;
    let selector = options.room.as_deref().filter(|room| !room.is_empty());
    let (status, raw) = call(directory_request(false, selector))?;
    let room = discovery::resolve(&wire::successful_data(status, &raw)?, selector)?;
    query.push(("roomId", room.id.clone()));
    if options.stale {
        query.push(("stale", "1".to_owned()));
    }
    let (status, raw) = call(Request {
        path: HISTORY_PATH.to_owned(),
        query,
        body: None,
    })?;
    let data = wire::successful_data(status, &raw)?;
    let text =
        validated(&data, &room.id).ok_or("Office did not confirm the notice history page")?;
    let text = String::from_utf16_lossy(text)
        .chars()
        .filter(|&ch| ch == '\n' || !ch.is_control())
        .collect();
    Ok(Output {
        data: RawValue::from_string(wire::encode(&Value::Object(data)))
            .map_err(|_| "Unexpected notice history response")?,
        text,
        partial: false,
    })
}

fn validated<'a>(data: &'a Object, room: &str) -> Option<&'a [u16]> {
    let sources = wire::array(data.get("sourceReferences"))?;
    let valid = wire::object(data.get("historyCoverage")).is_some()
        && sources.len() <= 1000
        && sources.iter().all(|source| {
            wire::object(Some(source)).is_some_and(|item| {
                wire::text(item, "roomId").as_deref() == Some(room)
                    && wire::text(item, "messageId")
                        .as_deref()
                        .is_some_and(segment_allowed)
            })
        });
    valid
        .then_some(wire::units(data.get("text"))?)
        .filter(|text| text.len() <= 64 * 1024)
}
