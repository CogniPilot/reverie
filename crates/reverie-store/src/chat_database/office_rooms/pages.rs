//! Agent chat directory and cursor-based reads from committed room state.
mod directory;
mod exact;
mod message;
mod notice;
mod page;
mod phone;
mod pins;
mod search;

pub use directory::{AgentDirectory, agent_directory};
pub use exact::{AgentExactMessage, agent_exact_message, new_exact_read_token};
pub(super) use message::{Authors, Row, text};
pub(super) use notice::NoticeAudience;
pub use notice::{NoticeAction, NoticeOutcome};
pub use page::{AgentPage, PageSelection, agent_page};
pub(super) use page::{recent_window, window, window_from};
pub(super) use phone::armed;
pub(super) use pins::pinned_rows;
pub use pins::{Pins, employee_pins, office_pins};
pub use search::{OfficeSearch, office_search};

use super::{Error, agent_messages::AgentRoom};
use serde::Serialize;
use serde_json::value::{RawValue, to_raw_value};

#[derive(Clone, Copy, Default)]
pub struct Presentation {
    pub owner_evidence: bool,
    pub phone_at: Option<u64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Member<'a> {
    session_id: &'a str,
    role: Option<&'a str>,
    name: Box<RawValue>,
}

fn members(room: &AgentRoom) -> Result<Vec<Member<'_>>, Error> {
    room.members
        .iter()
        .map(|member| {
            let name = member
                .last_name
                .as_ref()
                .filter(|raw| message::is_string(raw))
                .map_or_else(|| to_raw_value(&member.session_id), |name| Ok(name.clone()))?;
            Ok(Member {
                session_id: &member.session_id,
                role: member.role.as_deref(),
                name,
            })
        })
        .collect()
}
