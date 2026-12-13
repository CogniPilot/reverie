//! Select directory rows from authenticated scope and observed room metadata.
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Directory {
    view: View,
    rooms: Vec<Room>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum View {
    Listed {
        owner: Option<String>,
        agent: bool,
        filtered: bool,
        reply: bool,
    },
    Public {
        owner: Option<String>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Room {
    owner: Option<String>,
    archived: bool,
    public: bool,
    joined: bool,
    member_matches: bool,
}

impl View {
    fn includes(&self, room: &Room) -> bool {
        match self {
            Self::Listed {
                owner,
                agent,
                filtered,
                reply,
            } => {
                owner
                    .as_ref()
                    .is_none_or(|owner| !owner.is_empty() && room.owner.as_ref() == Some(owner))
                    && (!agent || room.joined)
                    && (!filtered || room.member_matches)
                    && (!reply || !room.archived)
            }
            Self::Public { owner } => room.public && !room.archived && *owner == room.owner,
        }
    }
}

pub(crate) fn select(json: &[u8]) -> Option<Vec<u8>> {
    let directory: Directory = serde_json::from_slice(json).ok()?;
    let indices: Vec<_> = directory
        .rooms
        .iter()
        .enumerate()
        .filter_map(|(index, room)| directory.view.includes(room).then_some(index))
        .collect();
    serde_json::to_vec(&indices).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn rows(view: Value) -> Vec<usize> {
        let rooms = json!([
            {"owner": "alice", "archived": false, "public": false, "joined": true, "memberMatches": false},
            {"owner": "alice", "archived": false, "public": true, "joined": false, "memberMatches": true},
            {"owner": "bob", "archived": false, "public": true, "joined": true, "memberMatches": true},
            {"owner": "alice", "archived": true, "public": true, "joined": true, "memberMatches": true},
            {"archived": false, "public": true, "joined": true, "memberMatches": false}
        ]);
        let input = json!({"view": view, "rooms": rooms});
        serde_json::from_slice(&select(input.to_string().as_bytes()).unwrap()).unwrap()
    }

    #[test]
    fn listed_rooms_preserve_order_and_respect_company_session_and_reply_constraints() {
        assert_eq!(
            rows(json!({"kind": "listed", "agent": false, "filtered": false, "reply": false})),
            [0, 1, 2, 3, 4]
        );
        assert_eq!(
            rows(
                json!({"kind": "listed", "owner": "alice", "agent": true, "filtered": false, "reply": false})
            ),
            [0, 3]
        );
        assert_eq!(
            rows(
                json!({"kind": "listed", "owner": "alice", "agent": true, "filtered": true, "reply": false})
            ),
            [3]
        );
        assert_eq!(
            rows(
                json!({"kind": "listed", "owner": "alice", "agent": true, "filtered": false, "reply": true})
            ),
            [0]
        );
    }

    #[test]
    fn discovery_never_lists_private_archived_or_other_companies_channels() {
        assert_eq!(rows(json!({"kind": "public", "owner": "alice"})), [1]);
        assert_eq!(rows(json!({"kind": "public"})), [4]);
    }
}
