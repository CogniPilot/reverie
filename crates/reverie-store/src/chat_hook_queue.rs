//! Room briefings and Reverie notices waiting for each session's hook turn summary, with the owner
//! votes still settling and the car-mode reports already told. The console kept these in memory; the
//! standalone Office keeps them in one private document under its root, replaced whole under its lock,
//! so a restart loses none of them.
use crate::{
    error::{Result, StoreError, StoreFault},
    private_document::{Document, Edit, Snapshot},
    private_fs::{private_stamp, random_uuid},
};
use reverie_contracts::chat_hook::{NewNotice, Queue};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path, time::Duration};

pub const FILE: &str = "chat-hook-queue.json";
const QUEUES: Document<'static> = Document {
    name: FILE,
    lock: ".chat-hook-queue.lock",
    temporary: ".chat-hook-queue-",
    bound: 16 * 1024 * 1024,
    stamp: private_stamp,
};
const WAIT: Duration = Duration::from_secs(2);
const SCHEMA: u8 = 1;
/// The owner votes, changes or withdraws in quick succession: one note once the votes settle.
pub const VOTE_COALESCE_MS: f64 = 3000.;
/// Sessions with something waiting. Past it, the session whose newest entry is oldest is forgotten.
const MAX_SESSIONS: usize = 2048;
/// Polls with an owner vote still settling. Past it, the one due first is forgotten.
const MAX_OWNER_VOTES: usize = 256;
/// Messages whose author was already told how car mode played them. A dedupe memory, not a record:
/// the oldest go once it is this large.
const PLAYBACK_MEMORY: usize = 5000;

/// An owner vote waiting to be told to the poll's author.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct OwnerVote {
    pub room_id: String,
    /// The session that asked the poll.
    pub author: String,
    /// The owner's choice before the first vote of this burst. Nothing is told if it ends there.
    pub initial: Vec<String>,
    /// When the votes count as settled.
    pub due: f64,
}

/// A notice for one session, as its producer writes it.
pub struct Note<'a> {
    pub session: &'a str,
    pub room_id: &'a str,
    pub room_name: &'a str,
    pub text: &'a str,
    pub message_id: Option<&'a str>,
    pub at: f64,
}

/// What waits for one session, read without changing it.
#[derive(Debug, Default, PartialEq)]
pub struct Waiting {
    pub queue: Queue,
    /// Settled owner votes on this session's polls that no note was written for yet, by poll message.
    pub due_votes: Vec<(String, OwnerVote)>,
}

#[derive(Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct State {
    schema: u8,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    sessions: BTreeMap<String, Queue>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    owner_votes: BTreeMap<String, OwnerVote>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    playback_told: Vec<String>,
}

fn invalid() -> StoreError {
    StoreError::Refused(StoreFault::PrivateFile)
}

impl State {
    fn parse(snapshot: &Snapshot) -> Result<Self> {
        let Some(wire) = snapshot.existing() else {
            return Ok(Self {
                schema: SCHEMA,
                ..Self::default()
            });
        };
        let state: Self = serde_json::from_slice(wire).map_err(|_| invalid())?;
        let valid = state.schema == SCHEMA
            && state.sessions.values().all(Queue::valid)
            && state.owner_votes.values().all(|vote| vote.due.is_finite());
        if valid { Ok(state) } else { Err(invalid()) }
    }

    fn encode(&self) -> Result<Vec<u8>> {
        let mut wire = serde_json::to_vec(self).map_err(|_| invalid())?;
        wire.push(b'\n');
        Ok(wire)
    }

    fn is_empty(&self) -> bool {
        self.sessions.is_empty() && self.owner_votes.is_empty() && self.playback_told.is_empty()
    }

    /// Queues with nothing left are forgotten, and the document keeps a bounded number of sessions.
    fn prune(&mut self) {
        self.sessions.retain(|_, queue| !queue.is_empty());
        while self.sessions.len() > MAX_SESSIONS {
            let newest = |queue: &Queue| queue.queue.last().map_or(f64::NEG_INFINITY, |p| p.at);
            let stale = self
                .sessions
                .iter()
                .min_by(|(_, a), (_, b)| newest(a).total_cmp(&newest(b)))
                .map(|(id, _)| id.clone());
            let Some(stale) = stale else {
                return;
            };
            self.sessions.remove(&stale);
        }
    }

    pub(crate) fn queue(&mut self, session: &str) -> Option<&mut Queue> {
        self.sessions.get_mut(session)
    }

    /// Queue a notice under a new identity, which is returned. `None` when its text is over the bound.
    pub(crate) fn push(&mut self, note: &Note<'_>) -> Result<Option<String>> {
        let id = random_uuid()?;
        let notice = NewNotice {
            id: id.clone(),
            room_id: note.room_id,
            room_name: note.room_name,
            text: note.text,
            message_id: note.message_id,
            at: note.at,
        };
        let queued = self
            .sessions
            .entry(note.session.to_owned())
            .or_default()
            .push_notice(notice);
        Ok(queued.then_some(id))
    }

    /// The owner voted on `message`, having chosen `before` until then. A vote still settling keeps
    /// its first choice and waits again. One that had settled is returned to be told, and `before`,
    /// which is where it settled, starts the next.
    pub(crate) fn owner_voted(
        &mut self,
        message: &str,
        mut vote: OwnerVote,
        at: f64,
    ) -> Option<OwnerVote> {
        vote.due = at + VOTE_COALESCE_MS;
        if let Some(pending) = self.owner_votes.get_mut(message)
            && pending.due > at
        {
            pending.due = vote.due;
            return None;
        }
        let settled = self.owner_votes.insert(message.to_owned(), vote);
        while self.owner_votes.len() > MAX_OWNER_VOTES {
            let first = self
                .owner_votes
                .iter()
                .min_by(|(_, a), (_, b)| a.due.total_cmp(&b.due))
                .map(|(id, _)| id.clone());
            let Some(first) = first else {
                break;
            };
            self.owner_votes.remove(&first);
        }
        settled
    }

    /// The vote waiting on a poll, settled or not, taken to be told now.
    pub(crate) fn take_vote(&mut self, message: &str) -> Option<OwnerVote> {
        self.owner_votes.remove(message)
    }

    /// Forget a settled vote that was read as `seen`. False when the owner voted again since.
    pub(crate) fn settle_vote(&mut self, message: &str, seen: &OwnerVote) -> bool {
        let same = self.owner_votes.get(message) == Some(seen);
        if same {
            self.owner_votes.remove(message);
        }
        same
    }

    /// Remember that a message's author was told how car mode played it. False when it already was.
    pub(crate) fn tell_playback(&mut self, message: &str) -> bool {
        if self.playback_told.iter().any(|told| told == message) {
            return false;
        }
        self.playback_told.push(message.to_owned());
        let over = self.playback_told.len().saturating_sub(PLAYBACK_MEMORY);
        self.playback_told.drain(..over);
        true
    }

    fn waiting(mut self, session: &str, now: f64) -> Waiting {
        Waiting {
            queue: self.sessions.remove(session).unwrap_or_default(),
            due_votes: self
                .owner_votes
                .into_iter()
                .filter(|(_, vote)| vote.author == session && vote.due <= now)
                .collect(),
        }
    }
}

/// Change the document under its lock. It is rewritten only when the change left a difference.
pub(crate) fn update<T>(root: &Path, apply: impl FnOnce(&mut State) -> Result<T>) -> Result<T> {
    QUEUES.update(root, WAIT, |snapshot| {
        let mut state = State::parse(snapshot)?;
        let value = apply(&mut state)?;
        state.prune();
        let wire = state.encode()?;
        let unchanged = match snapshot.existing() {
            Some(before) => before == wire,
            None => state.is_empty(),
        };
        Ok(if unchanged {
            Edit::Keep(value)
        } else {
            Edit::Replace(wire, value)
        })
    })
}

/// What waits for `session`: its queue, and the owner votes on its polls that settled by `now`.
pub fn waiting(root: &Path, session: &str, now: f64) -> Result<Waiting> {
    Ok(State::parse(&QUEUES.read(root)?)?.waiting(session, now))
}

/// Queue a notice for a session's hook. False when its text is over the bound.
pub fn queue_notice(root: &Path, note: &Note<'_>) -> Result<bool> {
    update(root, |state| Ok(state.push(note)?.is_some()))
}

/// Queue the briefing a member reads when it joins a room or its role changes. One per room per session
/// is kept, and its text is rendered from the room as it is when the hook reads it.
pub fn queue_briefing(
    root: &Path,
    session: &str,
    room_id: &str,
    room_name: &str,
    at: f64,
) -> Result<bool> {
    update(root, |state| {
        let queue = state.sessions.entry(session.to_owned()).or_default();
        Ok(queue.push_brief(room_id, room_name, at))
    })
}

/// Does the session still have an undelivered briefing for this room? Its briefing names the room's
/// coordinator, so a coordinator notice would be redundant.
pub fn has_briefing(root: &Path, session: &str, room_id: &str) -> Result<bool> {
    Ok(waiting(root, session, f64::NEG_INFINITY)?
        .queue
        .has_brief(room_id))
}

/// Withdraw the notices about a deleted message from every session.
pub fn drop_message(root: &Path, room_id: &str, message_id: &str) -> Result<()> {
    update(root, |state| {
        for queue in state.sessions.values_mut() {
            queue.drop_message(room_id, message_id);
        }
        state.owner_votes.remove(message_id);
        Ok(())
    })
}

/// Withdraw what waits for a room: from one session that left it, or from every session when the room
/// is gone.
pub fn drop_room(root: &Path, room_id: &str, session: Option<&str>) -> Result<()> {
    update(root, |state| {
        for (id, queue) in &mut state.sessions {
            if session.is_none_or(|only| only == id) {
                queue.drop_room(room_id);
            }
        }
        state.owner_votes.retain(|_, vote| {
            vote.room_id != room_id || session.is_some_and(|only| only != vote.author)
        });
        Ok(())
    })
}

/// Forget everything waiting for a session that is gone.
pub fn forget(root: &Path, session: &str) -> Result<()> {
    update(root, |state| {
        state.sessions.remove(session);
        state.owner_votes.retain(|_, vote| vote.author != session);
        Ok(())
    })
}
