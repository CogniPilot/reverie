//! The owner's full-text search across the office's channels, from the committed catalog.
use super::super::read_catalog;
use crate::chat_database::{Error, SearchCursor, read::search};
use rusqlite::Connection;
use serde_json::value::RawValue;
use std::{collections::HashMap, path::Path};

/// A search outcome the HTTP layer can answer without reading the catalog again.
pub enum OfficeSearch {
    /// The hits, each with its channel's name, and the cursor of the next page.
    Page(Box<RawValue>),
    /// The named channel is not one the caller can search.
    MissingChannel,
    /// The search words or the channel set are outside the search limits.
    Refused(&'static str),
    /// There is no chat database to search.
    Unavailable,
}

/// Search the channels `admit` allows, or only `channel` when one is named. Direct rooms are never searched.
pub fn office_search(
    root: &Path,
    channel: Option<&str>,
    query: &str,
    before: Option<SearchCursor>,
    admit: impl Fn(&str) -> bool,
) -> Result<OfficeSearch, Error> {
    read_catalog(root, OfficeSearch::Unavailable, |db| {
        let mut names = channels(db)?;
        names.retain(|id, _| admit(id));
        if let Some(channel) = channel {
            names.retain(|id, _| id == channel);
            if names.is_empty() {
                return Ok(OfficeSearch::MissingChannel);
            }
        }
        let mut ids = names.keys().cloned().collect::<Vec<_>>();
        ids.sort_unstable();
        match search(db, &ids, query, before) {
            Ok(page) => named(&serde_json::to_value(page)?, &names).map(OfficeSearch::Page),
            Err(Error::Limit(reason)) => Ok(OfficeSearch::Refused(reason)),
            Err(error) => Err(error),
        }
    })
}

/// Every channel's name by id, leaving out direct rooms.
fn channels(db: &Connection) -> Result<HashMap<String, String>, Error> {
    let mut statement = db.prepare_cached("SELECT id, data FROM rooms")?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut names = HashMap::new();
    for row in rows {
        let (id, data) = row?;
        let room: serde_json::Value = serde_json::from_str(&data)?;
        let direct = room.get("kind").and_then(serde_json::Value::as_str) == Some("dm")
            && room
                .get("dm")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|peers| peers.len() >= 2);
        if direct {
            continue;
        }
        let name = room
            .get("name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned();
        names.insert(id, name);
    }
    Ok(names)
}

/// The page with each hit's channel name added, as the console adds it.
fn named(
    page: &serde_json::Value,
    names: &HashMap<String, String>,
) -> Result<Box<RawValue>, Error> {
    let mut page = page.clone();
    if let Some(hits) = page
        .get_mut("hits")
        .and_then(serde_json::Value::as_array_mut)
    {
        for hit in hits {
            let name = hit
                .get("roomId")
                .and_then(serde_json::Value::as_str)
                .and_then(|id| names.get(id))
                .cloned();
            if let (Some(hit), Some(name)) = (hit.as_object_mut(), name) {
                hit.insert("roomName".into(), serde_json::Value::String(name));
            }
        }
    }
    Ok(serde_json::value::to_raw_value(&page)?)
}
