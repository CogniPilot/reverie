use super::{Observation, field, headers, json_reply, unavailable};
use crate::owner_identity::now_ms;
use reverie_contracts::chat_notice::{
    BEFORE_TAIL, Cursor, HISTORY_TAIL, STALE_MIN_AGE_MS, epoch_ms,
};
use reverie_core::office_access::employee::Caller;
use reverie_store::chat_database::office_rooms::{NoticeSelection, agent_notices};
use serde_json::{Map, Value, json};
use std::path::Path;

pub(in crate::office_http) struct Request {
    room: String,
    selection: NoticeSelection,
}

impl Request {
    pub(super) fn at(path: &str, raw: Option<&str>) -> Option<Option<Self>> {
        match path {
            HISTORY_TAIL | BEFORE_TAIL => Some(Self::parse(path, raw)),
            _ => None,
        }
    }

    fn parse(path: &str, raw: Option<&str>) -> Option<Self> {
        let mut query = headers::form_arguments(raw.filter(|query| query.len() <= 8192))?;
        let room = field(&mut query, "roomId")
            .ok()
            .flatten()
            .filter(|id| valid_id(id))?;
        let before = cursor(&mut query)?;
        let selection = if path == HISTORY_TAIL {
            NoticeSelection::History {
                before,
                stale: flag(&mut query, "stale")?,
            }
        } else {
            let cutoff = epoch_ms(&field(&mut query, "before").ok()??)?;
            let humans = flag(&mut query, "humans")?;
            if before
                .as_ref()
                .is_some_and(|before| !humans || before.at >= cutoff)
            {
                return None;
            }
            NoticeSelection::Bulk {
                cutoff,
                humans,
                before,
            }
        };
        query.is_empty().then_some(Self { room, selection })
    }

    pub(super) fn read(self, root: &Path, caller: Caller) -> Observation {
        let now = now_ms();
        if matches!(self.selection, NoticeSelection::Bulk { humans: true, cutoff, .. }
            if cutoff > now.saturating_sub(STALE_MIN_AGE_MS))
        {
            return Observation::Reply(json_reply(
                400,
                &json!({
                    "success":false,"error":"Human notices can be set aside only when older than 72 hours"
                }),
            ));
        }
        match agent_notices(root, caller, &self.room, self.selection, now) {
            Ok(Some(observed)) => Observation::Notices(Box::new(observed)),
            Ok(None) => Observation::Reply(json_reply(
                404,
                &json!({"success":false,"error":"No visible notice room"}),
            )),
            Err(_) => Observation::Reply(unavailable()),
        }
    }
}

fn valid_id(id: &str) -> bool {
    (1..=200).contains(&id.encode_utf16().count()) && !id.contains('\0')
}

fn flag(query: &mut Map<String, Value>, name: &str) -> Option<bool> {
    match field(query, name).ok()?.as_deref() {
        None => Some(false),
        Some("1") => Some(true),
        _ => None,
    }
}

fn cursor(query: &mut Map<String, Value>) -> Option<Option<Cursor>> {
    match (
        field(query, "beforeAt").ok()?,
        field(query, "beforeId").ok()?,
    ) {
        (None, None) => Some(None),
        (Some(at), Some(id)) if valid_id(&id) => Some(Some(Cursor {
            at: epoch_ms(&at)?,
            id,
        })),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_pairs_are_bounded_and_consistent_with_the_selection() {
        let accepts = |path, query| Request::at(path, Some(query)).unwrap().is_some();
        assert!(accepts(
            HISTORY_TAIL,
            "roomId=Office&stale=1&beforeAt=9&beforeId=m"
        ));
        assert!(accepts(
            BEFORE_TAIL,
            "roomId=r&before=10&humans=1&beforeAt=9&beforeId=m"
        ));
        assert!(!accepts(
            BEFORE_TAIL,
            "roomId=r&before=10&beforeAt=9&beforeId=m"
        ));
        assert!(!accepts(
            BEFORE_TAIL,
            "roomId=r&before=10&humans=1&beforeAt=10&beforeId=m"
        ));
        assert!(!accepts(HISTORY_TAIL, "roomId=r&roomId=s"));
        assert!(!accepts(HISTORY_TAIL, "roomId=r&beforeId=m"));
        assert!(!accepts(HISTORY_TAIL, "roomId=r&sessionId=another"));
        assert!(!accepts(
            HISTORY_TAIL,
            "roomId=r&beforeAt=9007199254740992&beforeId=m"
        ));
    }
}
