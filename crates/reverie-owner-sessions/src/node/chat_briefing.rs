//! Project the installed room observations into the native chat prompt protocol.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_contracts::{
    chat_briefing::{Briefing, Direct, Pin, Seat},
    pane_text,
};

#[napi(object)]
pub struct OfficeBriefingSeat {
    pub session_id: Utf16String,
    pub name: Utf16String,
    pub goal: Utf16String,
    pub coordinator: bool,
}

impl OfficeBriefingSeat {
    fn observation(&self) -> Seat<'_> {
        Seat {
            session_id: &self.session_id,
            name: &self.name,
            goal: &self.goal,
            coordinator: self.coordinator,
        }
    }
}

#[napi(object)]
pub struct OfficeBriefingDirect {
    pub group: bool,
    pub with_user: bool,
}

#[napi(object)]
pub struct OfficeBriefingPin {
    pub text: Utf16String,
    pub at: f64,
    pub deleted: bool,
    pub coordinator_name: Option<Utf16String>,
}

impl OfficeBriefingPin {
    fn observation(&self) -> Pin<'_> {
        Pin {
            text: &self.text,
            at: self.at,
            deleted: self.deleted,
            coordinator_name: self.coordinator_name.as_deref(),
        }
    }
}

#[napi(object)]
pub struct OfficeBriefingRequest {
    pub name: Utf16String,
    pub direct: Option<OfficeBriefingDirect>,
    pub recipient: OfficeBriefingSeat,
    pub members: Vec<OfficeBriefingSeat>,
    pub pins: Vec<OfficeBriefingPin>,
    pub wakes_by_mention: bool,
    pub notify_mentions: bool,
    pub employee_context: Utf16String,
}

#[napi]
pub fn office_chat_briefing(request: OfficeBriefingRequest) -> Utf16String {
    let members: Vec<_> = request
        .members
        .iter()
        .map(OfficeBriefingSeat::observation)
        .collect();
    let pins: Vec<_> = request
        .pins
        .iter()
        .map(OfficeBriefingPin::observation)
        .collect();
    let direct = request.direct.map(|direct| Direct {
        group: direct.group,
        with_user: direct.with_user,
    });
    let briefing = Briefing {
        name: &request.name,
        direct,
        recipient: request.recipient.observation(),
        members: &members,
        pins: &pins,
        wakes_by_mention: request.wakes_by_mention,
        notify_mentions: request.notify_mentions,
        employee_context: &request.employee_context,
    };
    Utf16String::from(briefing.render())
}

#[napi]
pub fn office_pane_quote(text: Utf16String, max: f64) -> String {
    pane_text::quote_javascript(&text, max)
}
