//! Recipient and interruption policy for committed chat.
use crate::{
    chat_message::lowercase,
    mentions::{Matcher, MessageText},
};
use indexmap::IndexSet;
use std::collections::HashSet;

pub mod managed_wake;
mod wake_prompt;
pub use wake_prompt::{MAX_WAKE_RECEIPTS, WakePrompt, wake_prompt};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Sender<'a> {
    User { verified_owner: bool },
    Agent(&'a str),
    System,
    Bot,
    Other,
}

pub struct Message<'a> {
    pub sender: Sender<'a>,
    /// None is a channel-wide post.
    pub to: Option<&'a [String]>,
    pub text: MessageText<'a>,
    pub reply_author: Option<&'a str>,
    pub deleted: bool,
    pub poll: bool,
}

pub struct Seat<'a> {
    pub id: &'a str,
    pub name: &'a [u16],
    pub coordinator: bool,
    pub mentions_only: bool,
    pub voice: bool,
    pub post_only: bool,
    pub running: bool,
    pub pane_accepts_chat: bool,
    pub polls_chat: bool,
}

pub struct Selection<'a> {
    pub recipients: Vec<&'a str>,
    pub awake: Vec<&'a str>,
}

#[derive(Clone, Copy)]
pub enum Wake {
    All,
    Mentions,
}

pub fn wakes_by_mention(room: Option<Wake>, office: Option<Wake>) -> bool {
    !matches!(office, Some(Wake::All)) && matches!(room.or(office), Some(Wake::Mentions))
}

/// Receipt candidates use message order for explicit addresses and roster order for broadcasts.
pub fn recipients<'a>(
    sender: Sender<'_>,
    to: Option<&'a [String]>,
    members: impl IntoIterator<Item = &'a str>,
) -> Vec<&'a str> {
    if sender == Sender::System {
        return Vec::new();
    }
    let addressed = match to {
        Some(ids) => ids
            .iter()
            .map(String::as_str)
            .filter(|id| *id != "user")
            .collect(),
        None => members.into_iter().collect::<Vec<_>>(),
    };
    addressed
        .into_iter()
        .filter(|id| sender != Sender::Agent(id))
        .collect()
}

/// Attention includes addressed system messages and excludes the sender's own posts.
pub fn attention_recipient(message: &Message<'_>, session: &str) -> bool {
    session != "user"
        && message.sender != Sender::Agent(session)
        && match message.to {
            Some(ids) => ids.iter().any(|id| id == session),
            None => message.sender != Sender::System,
        }
}

pub fn select<'a>(
    seats: &[Seat<'a>],
    message: &Message<'a>,
    direct_room: bool,
    only_mentions: bool,
    polling_phones: bool,
) -> Selection<'a> {
    let eligible: HashSet<_> = seats
        .iter()
        .filter(|seat| !seat.post_only || (polling_phones && seat.polls_chat))
        .map(|seat| seat.id)
        .collect();
    let reachable: HashSet<_> = seats
        .iter()
        .filter(|seat| {
            seat.running && (seat.pane_accepts_chat || (polling_phones && seat.polls_chat))
        })
        .map(|seat| seat.id)
        .collect();
    let recipients: Vec<_> =
        recipients(message.sender, message.to, seats.iter().map(|seat| seat.id))
            .into_iter()
            .filter(|id| eligible.contains(id))
            .collect();
    let awake = waking(
        seats,
        recipients.iter().copied(),
        message,
        direct_room,
        only_mentions,
        |id| reachable.contains(id),
    );
    Selection { recipients, awake }
}

pub fn waking<'a>(
    seats: &[Seat<'_>],
    candidates: impl IntoIterator<Item = &'a str>,
    message: &Message<'_>,
    direct_room: bool,
    only_mentions: bool,
    mut reachable: impl FnMut(&str) -> bool,
) -> Vec<&'a str> {
    let all: IndexSet<_> = candidates.into_iter().collect();
    let mut awake = room_wakes(
        seats,
        all,
        message,
        direct_room,
        only_mentions,
        &mut reachable,
    );
    if !matches!(message.sender, Sender::User { .. }) {
        let quiet: HashSet<_> = seats
            .iter()
            .filter(|seat| {
                seat.mentions_only && awake.contains(seat.id) && !directed(message, seat)
            })
            .map(|seat| seat.id)
            .collect();
        awake.retain(|id| !quiet.contains(id));
    }
    awake.into_iter().collect()
}

fn room_wakes<'a>(
    seats: &[Seat<'_>],
    candidates: IndexSet<&'a str>,
    message: &Message<'_>,
    direct_room: bool,
    only_mentions: bool,
    reachable: &mut impl FnMut(&str) -> bool,
) -> IndexSet<&'a str> {
    if !only_mentions
        || message.to.is_some()
        || direct_room
        || message.poll
        || message.sender == Sender::System
        || message.text.mentions_everyone()
    {
        return candidates;
    }
    let coordinator = seats
        .iter()
        .find(|seat| seat.coordinator)
        .map(|seat| seat.id);
    let mut selected: HashSet<&str> = coordinator
        .into_iter()
        .chain(message.reply_author)
        .collect();
    selected.extend(
        seats
            .iter()
            .filter(|seat| mentions(message, seat.name))
            .map(|seat| seat.id),
    );
    if selected.is_empty() {
        return candidates;
    }
    let awake: IndexSet<_> = candidates
        .iter()
        .copied()
        .filter(|id| selected.contains(id))
        .collect();
    if !matches!(message.sender, Sender::Agent(_)) && !awake.iter().copied().any(&mut *reachable) {
        let live: IndexSet<_> = candidates
            .iter()
            .copied()
            .filter(|id| reachable(id))
            .collect();
        if !live.is_empty() {
            return live;
        }
    }
    awake
}

fn directed(message: &Message<'_>, seat: &Seat<'_>) -> bool {
    addressed(message, seat.id)
        || mentions(message, seat.name)
        || message.reply_author == Some(seat.id)
}

fn addressed(message: &Message<'_>, id: &str) -> bool {
    message.to.is_some_and(|ids| ids.iter().any(|to| to == id))
}

fn mentions(message: &Message<'_>, name: &[u16]) -> bool {
    Matcher::new(name, false).mentions(message.text)
}

pub fn voice_turn(message: &Message<'_>, seats: &[Seat<'_>], id: &str) -> bool {
    if message.deleted
        || matches!(message.sender, Sender::System)
        || message.sender == Sender::Agent(id)
    {
        return false;
    }
    let Some(seat) = seats.iter().find(|seat| seat.id == id && seat.voice) else {
        return false;
    };
    addressed(message, id)
        || message.reply_author == Some(id)
        || (mentions(message, seat.name)
            && unique_name(seats.iter().map(|member| member.name), seat.name))
}

pub fn unique_name<'a>(names: impl IntoIterator<Item = &'a [u16]>, name: &[u16]) -> bool {
    let folded = lowercase(name);
    names
        .into_iter()
        .filter(|other| lowercase(other) == folded)
        .take(2)
        .count()
        == 1
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AlertMode {
    Ring,
    Vibrate,
    Silent,
}

pub struct PhoneDecision {
    pub allows: bool,
    pub forces_wake: bool,
}

pub fn phone_decision(
    mode: AlertMode,
    message: Option<&Message<'_>>,
    session: &str,
    name: &[u16],
    unique: bool,
) -> PhoneDecision {
    let allows = alert_allows(mode, message, session, name, unique);
    PhoneDecision {
        allows,
        forces_wake: if mode == AlertMode::Ring {
            message.is_some_and(|message| {
                message.sender
                    == (Sender::User {
                        verified_owner: true,
                    })
            })
        } else {
            allows
        },
    }
}

fn alert_allows(
    mode: AlertMode,
    message: Option<&Message<'_>>,
    session: &str,
    name: &[u16],
    unique: bool,
) -> bool {
    if mode == AlertMode::Ring {
        return true;
    }
    let Some(message) = message else {
        return false;
    };
    let owner = message.sender
        == (Sender::User {
            verified_owner: true,
        });
    let direct = unique && mentions(message, name);
    if owner {
        return mode == AlertMode::Vibrate || direct || message.text.mentions_everyone();
    }
    let called = !session.is_empty()
        && matches!(message.sender, Sender::Bot | Sender::System)
        && matches!(message.to, Some([id]) if id == session);
    mode == AlertMode::Vibrate && (direct || called)
}

#[cfg(test)]
mod tests;
