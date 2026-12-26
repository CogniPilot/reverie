//! What a car-mode report about a message needs, read from the committed room and message.
use super::{Audience, Error, LiveChat, RoomSnapshot, edit::stored_message};
use crate::chat_database::office_rooms::PlaybackFacts;

pub enum Playback {
    /// The room is not one the primary owner reads.
    Missing,
    NoMessage,
    /// Nobody is told: the message is deleted or not an agent's, or its author no longer reads the room.
    Quiet,
    Author(Box<PlaybackFacts>),
}

impl LiveChat {
    /// Read the message car mode reports on and the member that wrote it.
    pub fn playback_facts(&self, room: &str, message: &str) -> Result<Playback, Error> {
        let Some(database) = self.open()? else {
            return Ok(Playback::Missing);
        };
        let Some(snapshot) = RoomSnapshot::read(&database.db, room, None, Audience::PrimaryOwner)?
        else {
            return Ok(Playback::Missing);
        };
        let Some(stored) = stored_message(&database.db, room, message, snapshot.after)? else {
            return Ok(Playback::NoMessage);
        };
        Ok(PlaybackFacts::read(&snapshot.data, &stored)?
            .map_or(Playback::Quiet, |facts| Playback::Author(Box::new(facts))))
    }
}
