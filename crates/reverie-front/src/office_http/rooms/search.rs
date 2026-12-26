//! The primary owner's full-text channel search, `GET /api/chatrooms/search?q=&roomId=&before=`.
use super::{Office, Problem, Reply, UNAVAILABLE, refusal};
use crate::office_http::{headers::form_arguments, serialize_success};
use crate::owner_identity::CurrentStatus;
use reverie_store::{
    chat_database::{
        SearchCursor,
        office_rooms::{OfficeSearch, office_search},
    },
    owner_account::office_identity::{Role, primary_display_zone, roster},
};
use serde::Deserialize;
use serde_json::value::RawValue;
use tokio::task::spawn_blocking;

pub(super) const PATH: &str = "/api/chatrooms/search";
const FORBIDDEN: Problem = Problem::new(403, "Verified owner browser required for channel search");
const SHAPE: &str = "Expected search words and optional channel/cursor";

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Query {
    q: String,
    room_id: Option<String>,
    before: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Before {
    at: u64,
    id: String,
    room_id: String,
}

/// The query as the console's schema takes it: 1 to 160 characters after trimming, an optional
/// channel of 1 to 100, and an optional cursor of at most 400.
fn read(query: Option<&str>) -> Result<(String, Option<String>, Option<String>), Problem> {
    let shape = || Problem::new(400, SHAPE);
    let map = form_arguments(query).ok_or_else(shape)?;
    let query: Query =
        serde_json::from_value(serde_json::Value::Object(map)).map_err(|_| shape())?;
    let words = query.q.trim();
    let units = |text: &str| text.encode_utf16().count();
    if !(1..=160).contains(&units(words))
        || query
            .room_id
            .as_deref()
            .is_some_and(|id| !(1..=100).contains(&units(id)))
        || query
            .before
            .as_deref()
            .is_some_and(|cursor| units(cursor) > 400)
    {
        return Err(shape());
    }
    Ok((words.to_owned(), query.room_id, query.before))
}

fn cursor(before: Option<&str>) -> Result<Option<SearchCursor>, Problem> {
    let Some(before) = before else {
        return Ok(None);
    };
    let invalid = || Problem::new(400, "Invalid search cursor");
    let cursor: Before = serde_json::from_str(before).map_err(|_| invalid())?;
    let bounded = |text: &str| (1..=100).contains(&text.encode_utf16().count());
    if !bounded(&cursor.id) || !bounded(&cursor.room_id) {
        return Err(invalid());
    }
    Ok(Some(SearchCursor {
        at: cursor.at as f64,
        id: cursor.id,
        room_id: cursor.room_id,
    }))
}

impl Office {
    pub(super) async fn search_channels(
        &self,
        query: Option<String>,
        browser: CurrentStatus,
    ) -> Result<Reply, Problem> {
        if browser.scope != "owner" || browser.account.identity.role != Role::Owner {
            return Err(FORBIDDEN);
        }
        let (words, channel, before) = read(query.as_deref())?;
        let before = cursor(before.as_deref())?;
        let root = self.root.clone();
        let outcome = spawn_blocking(move || {
            let outcome = office_search(&root, channel.as_deref(), &words, before, |id| {
                roster::can_access_room(&root, "owner", id).unwrap_or(false)
            })
            .map_err(|_| UNAVAILABLE)?;
            let zone = primary_display_zone(&root).unwrap_or_else(|_| "UTC".into());
            Ok::<_, Problem>((outcome, zone))
        })
        .await
        .map_err(|_| UNAVAILABLE)??;
        match outcome {
            (OfficeSearch::Page(page), time_zone) => serialize_success(found(&page, time_zone)?),
            (OfficeSearch::MissingChannel, _) => Ok(refusal(404, "NOT_FOUND", "Channel not found")),
            (OfficeSearch::Refused(reason), _) => Ok(refusal(400, "INVALID_INPUT", reason)),
            (OfficeSearch::Unavailable, _) => Ok(refusal(
                503,
                "OPERATION_FAILED",
                "History search requires the chat database",
            )),
        }
    }
}

/// The page with the console's order and the owner's display zone beside it.
fn found(page: &RawValue, time_zone: String) -> Result<serde_json::Value, Problem> {
    let mut page: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(page.get()).map_err(|_| UNAVAILABLE)?;
    page.insert("order".into(), "newest".into());
    page.insert("timeZone".into(), time_zone.into());
    Ok(serde_json::Value::Object(page))
}
