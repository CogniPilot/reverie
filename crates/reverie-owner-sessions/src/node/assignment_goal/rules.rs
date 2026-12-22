//! Feed paired Office observations into the rules reminder policy.
use super::super::session_terminal::OfficeSessionContextReset;
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::{
    orientation::{Context, RulesContent, RulesMessage, RulesReminders, RulesRoom, rules_reminder},
    session_terminal::context::{ContextReset, ResetCause},
};

#[napi(object)]
pub struct OfficeRulesRoom {
    pub name: Utf16String,
    pub owner: Option<String>,
    pub direct: bool,
    pub archived: bool,
}

#[napi(object)]
pub struct OfficeRulesMessage {
    pub kind: String,
    pub deleted: bool,
    pub pinned: bool,
}

#[napi(object)]
pub struct OfficeRulesContent {
    pub messages: u32,
    pub has_pins: bool,
}

#[napi]
pub fn office_rules_room(room: OfficeRulesRoom, owner: Option<String>) -> bool {
    RulesRoom {
        name: &room.name,
        owner: room.owner.as_deref(),
        direct: room.direct,
        archived: room.archived,
    }
    .eligible(owner.as_deref())
}

#[napi]
pub fn office_rules_content(messages: Vec<OfficeRulesMessage>) -> OfficeRulesContent {
    let content = RulesContent::observe(messages.into_iter().map(|message| RulesMessage {
        deleted: message.deleted,
        system: message.kind == "system",
        pinned: message.pinned,
    }));
    OfficeRulesContent {
        messages: content.messages,
        has_pins: content.has_pins,
    }
}

#[napi]
pub fn office_rules_reminder(cause: String, messages: u32, has_pins: bool) -> napi::Result<String> {
    let context = match ResetCause::parse(&cause) {
        Some(ResetCause::Compaction) => Context::Compacted,
        Some(ResetCause::NewConversation | ResetCause::SessionStart) => Context::New,
        None => return Err(napi::Error::from_reason("unknown context reset cause")),
    };
    Ok(rules_reminder(context, messages, has_pins))
}

#[napi(object)]
pub struct OfficePendingReminder {
    pub cause: String,
    pub at: f64,
    pub revision: f64,
}

#[derive(Default)]
#[napi]
pub struct OfficeRulesReminders {
    reminders: RulesReminders,
}

#[napi]
impl OfficeRulesReminders {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn observe(&mut self, employee: String, session: String, reset: OfficeSessionContextReset) {
        let Some(count) = integer(reset.count) else {
            return;
        };
        self.reminders.observe(
            &employee,
            &session,
            ContextReset {
                count,
                at: reset.at,
                cause: ResetCause::parse(&reset.cause),
                conversation_at: reset.conversation_at,
            },
        );
    }

    #[napi]
    pub fn pending(&self, employee: String) -> bool {
        self.reminders.pending(&employee)
    }

    #[napi]
    pub fn conversation_at(&self, employee: String) -> f64 {
        self.reminders.conversation_at(&employee)
    }

    #[napi]
    pub fn due(
        &mut self,
        employee: String,
        eligible: bool,
        now: f64,
    ) -> Option<OfficePendingReminder> {
        self.reminders
            .due(&employee, eligible, now)
            .map(|pending| OfficePendingReminder {
                cause: pending.cause.label().into(),
                at: pending.at,
                revision: pending.revision as f64,
            })
    }

    #[napi]
    pub fn sent(&mut self, employee: String, revision: f64, at: f64) -> bool {
        integer(revision).is_some_and(|revision| self.reminders.sent(&employee, revision, at))
    }
}

fn integer(number: f64) -> Option<u64> {
    ((0.0..=9_007_199_254_740_991.0).contains(&number) && number.fract() == 0.0)
        .then_some(number as u64)
}
