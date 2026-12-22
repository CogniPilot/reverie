//! Node transport for native chat delivery decisions.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::{
    chat_delivery::{self, AlertMode, Message, Seat, Sender, Wake},
    chat_post::{Author, keep_owner_mark},
    mentions::{Matcher, MessageText},
};
use std::collections::HashSet;

#[napi]
#[derive(Default)]
pub struct OfficeManagedHookWake {
    wake: chat_delivery::managed_wake::ManagedWake,
}

#[napi]
impl OfficeManagedHookWake {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn begin(&mut self, now: f64) -> bool {
        self.wake.begin(now)
    }

    #[napi]
    pub fn next_check(&mut self) -> Option<u32> {
        self.wake.next_check()
    }

    #[napi]
    pub fn can_offer(&self, now: f64) -> bool {
        self.wake.can_offer(now)
    }

    #[napi]
    pub fn offer(&mut self, now: f64) -> bool {
        self.wake.offer(now)
    }

    #[napi(getter)]
    pub fn offered_at(&self) -> Option<f64> {
        self.wake.offered_at()
    }

    #[napi]
    pub fn end(&mut self) {
        self.wake.end();
    }

    #[napi]
    pub fn unavailable(&self, now: f64) -> bool {
        self.wake.unavailable(now)
    }
}

#[napi]
pub fn office_chat_delivery_ready(elapsed_ms: f64) -> bool {
    chat_delivery::managed_wake::delivery_ready(elapsed_ms)
}

#[napi(object)]
pub struct OfficeDeliveryMessage {
    pub kind: String,
    pub session_id: Option<String>,
    pub owner_mark: Option<Utf16String>,
    pub to: Option<Vec<String>>,
    pub text: Utf16String,
    pub reply_author: Option<String>,
    pub deleted: bool,
    pub poll: bool,
}

impl OfficeDeliveryMessage {
    fn message(&self) -> Message<'_> {
        let sender = match self.kind.as_str() {
            "user" => Sender::User {
                verified_owner: self
                    .owner_mark
                    .as_deref()
                    .is_some_and(|mark| keep_owner_mark(Author::User, mark)),
            },
            "agent" => Sender::Agent(self.session_id.as_deref().unwrap_or_default()),
            "system" => Sender::System,
            "bot" => Sender::Bot,
            _ => Sender::Other,
        };
        Message {
            sender,
            to: self.to.as_deref(),
            text: MessageText::Utf16(&self.text),
            reply_author: self.reply_author.as_deref(),
            deleted: self.deleted,
            poll: self.poll,
        }
    }
}

#[napi(object)]
pub struct OfficeDeliverySeat {
    pub id: String,
    pub name: Utf16String,
    pub coordinator: bool,
    pub mentions_only: bool,
    pub voice: bool,
    pub post_only: bool,
    pub running: bool,
    pub pane_accepts_chat: bool,
    pub polls_chat: bool,
}

impl OfficeDeliverySeat {
    fn seat(&self) -> Seat<'_> {
        Seat {
            id: &self.id,
            name: &self.name,
            coordinator: self.coordinator,
            mentions_only: self.mentions_only,
            voice: self.voice,
            post_only: self.post_only,
            running: self.running,
            pane_accepts_chat: self.pane_accepts_chat,
            polls_chat: self.polls_chat,
        }
    }
}

#[napi(object)]
pub struct OfficeChatSelection {
    pub recipients: Vec<String>,
    pub awake: Vec<String>,
}

#[napi(object)]
pub struct OfficePhoneDecision {
    pub allows: bool,
    pub forces_wake: bool,
}

#[napi(object)]
pub struct OfficeWakePointer {
    pub room_id: String,
    pub message_id: String,
}

#[napi]
pub fn office_chat_wake(pointers: Vec<OfficeWakePointer>) -> String {
    chat_delivery::wake_prompt(
        pointers
            .iter()
            .map(|pointer| (pointer.room_id.as_str(), pointer.message_id.as_str())),
    )
}

#[napi]
pub fn office_chat_mentions_name(body: Utf16String, name: Utf16String) -> bool {
    Matcher::new(&name, false).mentions(MessageText::Utf16(&body))
}

#[napi]
pub fn office_chat_wakes_by_mention(room: Option<bool>, office: Option<bool>) -> bool {
    let mode = |mentions| if mentions { Wake::Mentions } else { Wake::All };
    chat_delivery::wakes_by_mention(room.map(mode), office.map(mode))
}

#[napi]
pub fn office_chat_recipients(
    members: Vec<String>,
    to: Option<Vec<String>>,
    sending_session: Option<String>,
    system: bool,
) -> Vec<String> {
    let sender = if system {
        Sender::System
    } else {
        sending_session
            .as_deref()
            .map_or(Sender::Other, Sender::Agent)
    };
    chat_delivery::recipients(sender, to.as_deref(), members.iter().map(String::as_str))
        .into_iter()
        .map(str::to_owned)
        .collect()
}

#[napi]
pub fn office_chat_waking(
    members: Vec<OfficeDeliverySeat>,
    candidates: Vec<String>,
    message: OfficeDeliveryMessage,
    direct_room: bool,
    only_mentions: bool,
    reachable: Vec<String>,
) -> Vec<String> {
    let live: HashSet<_> = reachable.iter().map(String::as_str).collect();
    let seats: Vec<_> = members.iter().map(OfficeDeliverySeat::seat).collect();
    chat_delivery::waking(
        &seats,
        candidates.iter().map(String::as_str),
        &message.message(),
        direct_room,
        only_mentions,
        |id| live.contains(id),
    )
    .into_iter()
    .map(str::to_owned)
    .collect()
}

#[napi]
pub fn office_chat_delivery_select(
    members: Vec<OfficeDeliverySeat>,
    message: OfficeDeliveryMessage,
    direct_room: bool,
    only_mentions: bool,
    polling_phones: bool,
) -> OfficeChatSelection {
    let seats: Vec<_> = members.iter().map(OfficeDeliverySeat::seat).collect();
    let plan = chat_delivery::select(
        &seats,
        &message.message(),
        direct_room,
        only_mentions,
        polling_phones,
    );
    OfficeChatSelection {
        recipients: plan.recipients.into_iter().map(str::to_owned).collect(),
        awake: plan.awake.into_iter().map(str::to_owned).collect(),
    }
}

#[napi]
pub fn office_chat_voice_turn(
    members: Vec<OfficeDeliverySeat>,
    message: OfficeDeliveryMessage,
    session: String,
) -> bool {
    let seats: Vec<_> = members.iter().map(OfficeDeliverySeat::seat).collect();
    chat_delivery::voice_turn(&message.message(), &seats, &session)
}

#[napi]
pub fn office_chat_unique_name(members: Vec<Utf16String>, name: Utf16String) -> bool {
    chat_delivery::unique_name(members.iter().map(|member| &**member), &name)
}

#[napi]
pub fn office_chat_phone_decision(
    mode: String,
    message: Option<OfficeDeliveryMessage>,
    session: String,
    name: Utf16String,
    unique: bool,
) -> napi::Result<OfficePhoneDecision> {
    let mode = match mode.as_str() {
        "ring" => AlertMode::Ring,
        "vibrate" => AlertMode::Vibrate,
        "silent" => AlertMode::Silent,
        _ => return Err(napi::Error::from_reason("Invalid phone alert mode")),
    };
    let message = message.as_ref().map(OfficeDeliveryMessage::message);
    let decision = chat_delivery::phone_decision(mode, message.as_ref(), &session, &name, unique);
    Ok(OfficePhoneDecision {
        allows: decision.allows,
        forces_wake: decision.forces_wake,
    })
}
