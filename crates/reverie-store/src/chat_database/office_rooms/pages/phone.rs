//! Recheck a source's committed phone delivery against current quiet settings.
use super::{AgentRoom, Row, notice::NoticeAudience};
use crate::chat_journal::truthy;
use reverie_contracts::js_json::Value;
use reverie_core::office_access::employee::Caller;
use std::path::Path;

pub(super) struct Wake<'a> {
    audience: NoticeAudience<'a>,
    session: Vec<u16>,
    unique: bool,
}

impl<'a> Wake<'a> {
    pub(super) fn read(
        root: &Path,
        caller: &'a Caller,
        room: &AgentRoom,
        at: Option<u64>,
        messages: &[Row],
    ) -> Option<Self> {
        let at = at?;
        if !room.active() || !room.admits(caller, &room.id) {
            return None;
        }
        let session: Vec<_> = caller.session().encode_utf16().collect();
        if !messages.iter().any(|row| armed(row, &session)) {
            return None;
        }
        let audience = NoticeAudience::read(root, caller, at).ok()?;
        let unique = audience.unique_name(room);
        Some(Self {
            audience,
            session,
            unique,
        })
    }

    pub(super) fn allows(&self, row: &Row, verified_owner: bool) -> bool {
        armed(row, &self.session)
            && self
                .audience
                .alert(row, self.unique, Some(verified_owner))
                .unwrap_or(false)
    }
}

pub(in crate::chat_database::office_rooms) fn armed(row: &Row, session: &[u16]) -> bool {
    let body = row.body();
    !row.deleted()
        && !truthy(body.get("voice"))
        && matches!(body.get("phoneWakes"), Some(Value::Array(recipients))
            if recipients.iter().any(|item| matches!(item, Value::String(id) if id == session)))
}
