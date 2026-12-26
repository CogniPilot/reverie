//! A boxed worker's hook turn summary: the Reverie notices waiting for it, in the console's shape.
//!
//! The read withdraws what waits for a room the member can no longer see, discards what its phone does
//! not allow, as the console's delivery pass does, and writes the note for an owner vote that settled.
//! A notice is cleared only when the payload included it, and a long one continues under the same
//! identity. The summary of pending messages has not moved from the console: `total` is zero and
//! `messages` is empty whatever waits in the rooms. Briefings stay queued until their text is rendered
//! here.
use super::{
    ChatProof, Error,
    agent_messages::AgentRoom,
    hook_notes::{self, Poll},
    named_record,
    pages::NoticeAudience,
    proof::{revision, selected_message},
    read_catalog,
};
use crate::{
    chat_hook_queue::{self as hook_queue, Note, OwnerVote, State, Waiting},
    chat_journal::units,
    error::Result as Stored,
    owner_account::office_identity::primary_display_zone,
};
use reverie_contracts::{
    chat_hook::{Carried, Notice, carry},
    js_json::{self, Value},
};
use reverie_core::{
    chat_delivery::{self, AlertMode, Message, Sender},
    mentions::MessageText,
    office_access::employee::Caller,
};
use rusqlite::Connection;
use serde::Serialize;
use serde_json::value::{RawValue, to_raw_value};
use std::{
    collections::{HashMap, HashSet},
    io,
    path::Path,
};

pub struct AgentHookSummary {
    caller: Caller,
    preferences: (AlertMode, Vec<u16>),
    zone: String,
    plan: Plan,
    proof: ChatProof,
}

/// What the read found, applied to the queue under its lock once the caller is still current.
#[derive(Default)]
struct Plan {
    /// Rooms the member can no longer see.
    withdrawn: Vec<String>,
    /// Notices and room briefings the member's phone does not allow.
    blocked_notices: Vec<String>,
    blocked_briefs: Vec<String>,
    votes: Vec<SettledVote>,
    /// The notices this read checked. One queued since waits for the next read.
    checked: HashSet<String>,
}

/// An owner vote that settled, and the note its poll's author reads if the vote moved.
struct SettledVote {
    message: String,
    seen: OwnerVote,
    note: Option<(String, String)>,
}

fn stored(error: crate::error::StoreError) -> Error {
    io::Error::other(error).into()
}

pub fn agent_hook_summary(
    root: &Path,
    caller: Caller,
    now: u64,
) -> Result<AgentHookSummary, Error> {
    let waiting = hook_queue::waiting(root, caller.session(), now as f64).map_err(stored)?;
    let audience = NoticeAudience::read(root, &caller, now)?;
    let preferences = audience.preferences();
    let mut proof = ChatProof::default();
    let plan = if waiting == Waiting::default() {
        Plan::default()
    } else {
        let review = Review {
            caller: &caller,
            mode: preferences.0,
            name: &preferences.1,
        };
        read_catalog(root, None, |db| {
            review.plan(db, &waiting, &mut proof).map(Some)
        })?
        .unwrap_or_else(|| Plan::without_rooms(&waiting))
    };
    Ok(AgentHookSummary {
        zone: primary_display_zone(root).map_err(stored)?,
        caller,
        preferences,
        plan,
        proof,
    })
}

struct Review<'a> {
    caller: &'a Caller,
    mode: AlertMode,
    name: &'a [u16],
}

type Rooms = HashMap<String, Option<AgentRoom>>;

impl Review<'_> {
    fn plan(
        &self,
        db: &Connection,
        waiting: &Waiting,
        proof: &mut ChatProof,
    ) -> Result<Plan, Error> {
        let mut plan = Plan::default();
        let mut rooms = Rooms::new();
        for pending in &waiting.queue.queue {
            let Some(room) = self.room(db, &pending.room_id, &mut rooms, proof)? else {
                plan.withdraw(&pending.room_id);
                continue;
            };
            let allowed = self.allows(db, room, pending.message_id.as_deref(), proof)?;
            match (&pending.notice_id, allowed) {
                (Some(id), true) => {
                    plan.checked.insert(id.clone());
                }
                (Some(id), false) => plan.blocked_notices.push(id.clone()),
                (None, false) => plan.blocked_briefs.push(pending.room_id.clone()),
                (None, true) => {}
            }
        }
        for (message, vote) in &waiting.due_votes {
            let note = self.vote_note(db, message, vote, &mut rooms, proof)?;
            plan.votes.push(SettledVote {
                message: message.clone(),
                seen: vote.clone(),
                note,
            });
        }
        Ok(plan)
    }

    /// The room, when this member still reads it: active, its own Office's, and it a member that does
    /// more than post.
    fn room<'r>(
        &self,
        db: &Connection,
        id: &str,
        rooms: &'r mut Rooms,
        proof: &mut ChatProof,
    ) -> Result<Option<&'r AgentRoom>, Error> {
        if !rooms.contains_key(id) {
            let seen = match named_record(db, id)? {
                Some((_, raw)) => {
                    proof.room(id, &raw);
                    let room: AgentRoom = serde_json::from_str(&raw)?;
                    let visible = room.active()
                        && room.admits(self.caller, id)
                        && hook_notes::hears(&room, self.caller.session());
                    visible.then_some(room)
                }
                None => None,
            };
            rooms.insert(id.to_owned(), seen);
        }
        Ok(rooms.get(id).and_then(Option::as_ref))
    }

    /// The phone decision the console applies to everything it queues for a member: a ringing phone takes
    /// all of it, and any other takes only what the message a notice is about would be let through for.
    fn allows(
        &self,
        db: &Connection,
        room: &AgentRoom,
        message: Option<&str>,
        proof: &mut ChatProof,
    ) -> Result<bool, Error> {
        if self.mode == AlertMode::Ring {
            return Ok(true);
        }
        let Some(id) = message else {
            return Ok(false);
        };
        let Some(raw) = selected_message(db, &room.id, id)? else {
            return Ok(false);
        };
        proof.message(&room.id, id, revision(&raw));
        let unique = room.unique_name(self.caller, self.name);
        self.phone_allows(&raw, unique)
    }

    fn phone_allows(&self, raw: &str, unique: bool) -> Result<bool, Error> {
        let Value::Object(message) = parse(raw)? else {
            return Ok(false);
        };
        let Some(Value::Object(from)) = message.get("from") else {
            return Ok(false);
        };
        let text = |value: Option<&Value>| units(value).map(String::from_utf16_lossy);
        let agent = text(from.get("sessionId"));
        let sender = match (text(from.get("kind")).as_deref(), &agent) {
            (Some("user"), _) => Sender::User {
                verified_owner: matches!(
                    text(from.get("mark")).as_deref(),
                    Some("owner_typed" | "owner_spoken")
                ),
            },
            (Some("agent"), Some(id)) => Sender::Agent(id.as_str()),
            (Some("system"), _) => Sender::System,
            (Some("bot"), _) => Sender::Bot,
            _ => Sender::Other,
        };
        let to: Option<Vec<String>> = match message.get("to") {
            Some(Value::Array(ids)) => Some(ids.iter().filter_map(|id| text(Some(id))).collect()),
            _ => None,
        };
        let view = Message {
            sender,
            to: to.as_deref(),
            text: MessageText::Utf16(units(message.get("text")).unwrap_or_default()),
            reply_author: None,
            deleted: false,
            poll: false,
        };
        let session = self.caller.session();
        Ok(
            chat_delivery::phone_decision(self.mode, Some(&view), session, self.name, unique)
                .allows,
        )
    }

    /// The room's label and the note for a settled vote on this member's own poll, when the vote moved
    /// and the member may still be told.
    fn vote_note(
        &self,
        db: &Connection,
        message: &str,
        vote: &OwnerVote,
        rooms: &mut Rooms,
        proof: &mut ChatProof,
    ) -> Result<Option<(String, String)>, Error> {
        let Some(room) = self.room(db, &vote.room_id, rooms, proof)? else {
            return Ok(None);
        };
        if !self.allows(db, room, Some(message), proof)? {
            return Ok(None);
        }
        let Some(raw) = selected_message(db, &vote.room_id, message)? else {
            return Ok(None);
        };
        proof.message(&vote.room_id, message, revision(&raw));
        Ok(Poll::read(&parse(&raw)?)
            .filter(|poll| poll.author == self.caller.session())
            .and_then(|poll| poll.vote_note(&vote.initial))
            .map(|text| (hook_notes::room_label(room), text)))
    }
}

fn parse(raw: &str) -> Result<Value, Error> {
    js_json::parse(raw, 32).map_err(|_| Error::Refused("Invalid Office chat JSON".into()))
}

impl Plan {
    /// With no chat database there is no room left to see.
    fn without_rooms(waiting: &Waiting) -> Self {
        let mut plan = Self::default();
        for pending in &waiting.queue.queue {
            plan.withdraw(&pending.room_id);
        }
        for (message, vote) in &waiting.due_votes {
            plan.votes.push(SettledVote {
                message: message.clone(),
                seen: vote.clone(),
                note: None,
            });
        }
        plan
    }

    fn withdraw(&mut self, room: &str) {
        if !self.withdrawn.iter().any(|gone| gone == room) {
            self.withdrawn.push(room.to_owned());
        }
    }

    fn idle(&self) -> bool {
        self.withdrawn.is_empty()
            && self.blocked_notices.is_empty()
            && self.blocked_briefs.is_empty()
            && self.votes.is_empty()
            && self.checked.is_empty()
    }

    /// Withdraw, discard and settle, then deliver exactly what fits ahead of `summary`.
    fn apply(&self, state: &mut State, session: &str, summary: &str) -> Stored<Carried> {
        let mut checked = self.checked.clone();
        for vote in &self.votes {
            let settled = state.settle_vote(&vote.message, &vote.seen);
            if let (true, Some((label, text))) = (settled, &vote.note) {
                let note = Note {
                    session,
                    room_id: &vote.seen.room_id,
                    room_name: label,
                    text,
                    message_id: Some(&vote.message),
                    at: vote.seen.due,
                };
                checked.extend(state.push(&note)?);
            }
        }
        let Some(queue) = state.queue(session) else {
            return Ok(Carried::default());
        };
        for room in &self.withdrawn {
            queue.drop_room(room);
        }
        for id in &self.blocked_notices {
            queue.drop_notice(id);
        }
        for room in &self.blocked_briefs {
            queue.drop_brief(room);
        }
        let mut owed = queue.owed_notices();
        owed.retain(|notice| checked.contains(&notice.id));
        let carried = carry(
            None,
            &owed,
            queue.notice_drops,
            summary.encode_utf16().count(),
        );
        // A payload over the bound would be dropped by the hook, so nothing is consumed for it.
        if carried.payload(summary).is_none() {
            return Ok(Carried::default());
        }
        queue.deliver(&carried);
        Ok(carried)
    }
}

/// The console's hook payload for a member with no pending messages listed.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Summary<'a> {
    phone_mode: &'static str,
    time_zone: &'a str,
    generated_at: u64,
    total: u8,
    omitted: u8,
    messages: [u8; 0],
    text: String,
    #[serde(skip_serializing_if = "none")]
    notices: &'a [Notice],
}

fn none(notices: &&[Notice]) -> bool {
    notices.is_empty()
}

fn clock(zone: &str) -> String {
    format!(
        "Display timezone: {zone}. Use this timezone and include its abbreviation for human-facing chat/deadline/reset times; retain explicit offsets for machine timestamps.\n"
    )
}

impl AgentHookSummary {
    /// Consume what the payload carries and return it, or `None` when the caller, its rooms or its phone
    /// changed since the read: nothing is consumed then.
    pub fn finish(
        self,
        root: &Path,
        now: u64,
        current: impl FnOnce() -> bool,
    ) -> Result<Option<Box<RawValue>>, Error> {
        let audience = NoticeAudience::read(root, &self.caller, now)?;
        if audience.preferences() != self.preferences || !self.proof.current(root) || !current() {
            return Ok(None);
        }
        let summary = clock(&self.zone);
        let carried = if self.plan.idle() {
            Carried::default()
        } else {
            hook_queue::update(root, |state| {
                self.plan.apply(state, self.caller.session(), &summary)
            })
            .map_err(stored)?
        };
        let text = carried.payload(&summary).unwrap_or(summary);
        Ok(Some(to_raw_value(&Summary {
            phone_mode: match self.preferences.0 {
                AlertMode::Ring => "ring",
                AlertMode::Vibrate => "vibrate",
                AlertMode::Silent => "silent",
            },
            time_zone: &self.zone,
            generated_at: now,
            total: 0,
            omitted: 0,
            messages: [],
            text,
            notices: &carried.notices,
        })?))
    }
}
