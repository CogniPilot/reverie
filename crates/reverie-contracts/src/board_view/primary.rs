//! Compose the verified primary owner's Board from the standalone listener's stores.
use super::{Known, Object, Result, Snapshot, Value, access, decode_object, live};
use crate::{board_attention, board_attention::RoomObservation};

pub(crate) fn view(
    snapshot: Snapshot,
    mut stored: Object,
    company: &str,
    rooms: &[RoomObservation],
    known: &Known,
    at: f64,
    structured: bool,
) -> Result<String> {
    let observation = observation(company, rooms, at, structured)?;
    let notes_wire = stored.get("pollNotes").map_or_else(
        || "{}".into(),
        |notes| {
            let mut wire = String::new();
            crate::js_json::stringify(notes, &mut wire);
            wire
        },
    );
    super::view_document(
        snapshot,
        &observation,
        known,
        false,
        |_, at| board_attention::room_projection_from_rooms(rooms, &notes_wire, None, at),
        |snapshot| {
            stored.set("issues", Value::Array(snapshot.into_cards()));
            Ok(stored)
        },
    )
}

fn observation(
    company: &str,
    rooms: &[RoomObservation],
    at: f64,
    structured: bool,
) -> Result<Object> {
    let mut observation = decode_object(company)?;
    live::observe_coordinators(&mut observation, rooms)?;
    let access = access::primary(observation.get("ownerName"), at, structured);
    observation.set("access", Value::Object(access));
    Ok(observation)
}
