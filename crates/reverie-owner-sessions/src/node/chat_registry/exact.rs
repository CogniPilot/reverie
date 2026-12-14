//! Resolve a scoped exact message before any historical lookup or output.
use super::super::chat_read::{OfficeExactReadKey, read_pid};
use napi::bindgen_prelude::{Array, Env, Function, JsValue, Object, Unknown, Utf16String};
use napi::{Error, Result};
use reverie_core::chat_read::exact_visible;

pub(super) fn read<'env>(
    env: &'env Env,
    room: Option<Object<'env>>,
    key: &OfficeExactReadKey,
    session: Option<Object<'env>>,
    history: Function<'env, (), Option<Object<'env>>>,
) -> Result<Object<'env>> {
    let mut response = Object::new(env)?;
    let (Some(room), Some(session)) = (room, session) else {
        return no_room(response);
    };
    let session_owner = session.get::<Utf16String>("owner")?;
    let room_owner = room.get::<Utf16String>("owner")?;
    let member = find(&room, "members", "sessionId", &key.session_id)?.is_some();
    if !exact_visible(
        read_pid(&session)?,
        session_owner.as_deref(),
        room_owner.as_deref(),
        member,
    ) {
        return no_room(response);
    }
    let message = match find(&room, "messages", "id", &key.message_id)? {
        Some(current) => Some(current),
        None => history.call(())?,
    };
    let Some(message) = message else {
        return fail(response, "NOT_FOUND", "No such message in this room");
    };
    if !matches_text(&message, "id", &key.message_id)?
        || !matches_text(&message, "roomId", &key.room_id)?
    {
        return fail(response, "NOT_FOUND", "No such message in this room");
    }
    if let Some(deleted) = message.get::<Unknown<'_>>("deleted")?
        && deleted.coerce_to_bool()?
    {
        return fail(
            response,
            "CONFLICT",
            "Deleted messages require separate owner resolution",
        );
    }
    response.set("value", message)?;
    Ok(response)
}

fn find<'env>(
    room: &Object<'env>,
    collection: &str,
    field: &str,
    key: &[u16],
) -> Result<Option<Object<'env>>> {
    let rows = room
        .get::<Array<'env>>(collection)?
        .ok_or_else(|| Error::from_reason("Live chat room projection is incomplete"))?;
    for index in 0..rows.len() {
        if let Some(row) = rows.get::<Object<'env>>(index)?
            && matches_text(&row, field, key)?
        {
            return Ok(Some(row));
        }
    }
    Ok(None)
}

fn matches_text(row: &Object<'_>, field: &str, key: &[u16]) -> Result<bool> {
    Ok(row.get::<Utf16String>(field)?.as_deref() == Some(key))
}

fn no_room(response: Object<'_>) -> Result<Object<'_>> {
    fail(
        response,
        "NOT_FOUND",
        "No visible room for this live session",
    )
}

fn fail<'env>(
    mut response: Object<'env>,
    code: &'static str,
    message: &'static str,
) -> Result<Object<'env>> {
    response.set("code", code)?;
    response.set("error", message)?;
    Ok(response)
}
