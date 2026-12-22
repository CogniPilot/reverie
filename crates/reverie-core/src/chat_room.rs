//! Chat room directory, settings and membership limits.
mod profile;
mod seat;

use crate::chat_message::trim;
pub use profile::{avatar_url, normalize_icon, reaction_emoji, synopsis};
pub use seat::{FOCUS_CARDS, accent_hue, display_name, focus_title};
use std::collections::{HashMap, HashSet};

pub const MAX_ROOMS: usize = 50;
pub const MAX_DMS: usize = 200;
pub const MAX_DM_PARTICIPANTS: usize = 10;
pub const MAX_MEMBERS: usize = 50;
const MAX_NAME: usize = 80;
const MAX_TOPIC: usize = 500;
const MAX_PLACEMENT: usize = 40;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    RoomLimit,
    DirectLimit,
    MissingName,
    MissingParticipants,
    ParticipantLimit,
    DirectPlacement,
    DirectArchive,
    DirectWake,
    DirectVisibility,
    DirectTopic,
    PairName,
    Archived,
    DirectCoordinator,
    PairJoin,
    MemberLimit,
    InitialMemberLimit,
    MissingMember,
    StatusMembership,
    SameSession,
    CoordinatorMembership,
    PostOnlyVoice,
    PostOnlyCoordinator,
    InvalidIcon,
    InvalidAvatar,
}

/// A direct message has at least two participants. This is the legacy
/// distinction for both live rooms and installed data.
#[derive(Clone, Copy)]
pub enum Kind<'a> {
    Channel,
    Pair([&'a [u16]; 2]),
    Group(&'a [&'a [u16]]),
}

impl<'a> Kind<'a> {
    pub fn from_participants(dm: Option<&'a [&'a [u16]]>) -> Self {
        match dm {
            Some([a, b]) => Self::Pair([a, b]),
            Some(group) if group.len() > 2 => Self::Group(group),
            _ => Self::Channel,
        }
    }

    pub fn channel(self) -> bool {
        matches!(self, Self::Channel)
    }
}

pub struct Room<'a> {
    pub id: &'a [u16],
    pub created_at: f64,
    pub kind: DirectoryKind<'a>,
}

pub enum DirectoryKind<'a> {
    Channel,
    Direct(Option<[&'a [u16]; 2]>),
}

#[derive(Default)]
pub struct Placement<'a> {
    pub workspace: Option<&'a [u16]>,
    pub category: Option<&'a [u16]>,
}

pub fn channel_name<'a>(rooms: &[Room<'_>], name: &'a [u16]) -> Result<&'a [u16], Refusal> {
    if rooms
        .iter()
        .filter(|room| matches!(room.kind, DirectoryKind::Channel))
        .count()
        >= MAX_ROOMS
    {
        return Err(Refusal::RoomLimit);
    }
    name_for(Kind::Channel, name)
}

pub enum Direct<'a> {
    Existing(&'a [u16]),
    New {
        participants: Vec<&'a [u16]>,
        name: &'a [u16],
    },
}

pub fn direct<'a>(
    rooms: &[Room<'a>],
    mut participants: Vec<&'a [u16]>,
    name: &'a [u16],
) -> Result<Direct<'a>, Refusal> {
    participants.retain(|id| !id.is_empty());
    participants.sort_unstable();
    participants.dedup();
    if participants.len() < 2 {
        return Err(Refusal::MissingParticipants);
    }
    if participants.len() > MAX_DM_PARTICIPANTS {
        return Err(Refusal::ParticipantLimit);
    }
    if let [a, b] = participants.as_slice()
        && let Some(id) = find_pair(rooms, [a, b])
    {
        return Ok(Direct::Existing(id));
    }
    if rooms
        .iter()
        .filter(|room| matches!(room.kind, DirectoryKind::Direct(_)))
        .count()
        >= MAX_DMS
    {
        return Err(Refusal::DirectLimit);
    }
    let name = if participants.len() == 2 {
        &[]
    } else {
        clip(name, MAX_NAME)
    };
    Ok(Direct::New { participants, name })
}

/// Older data may contain several copies of a pair. Choose the oldest copy, with
/// directory insertion order breaking ties, as the installed console did.
pub fn find_pair<'a>(rooms: &[Room<'a>], [a, b]: [&[u16]; 2]) -> Option<&'a [u16]> {
    rooms.iter()
        .filter(|room| matches!(room.kind, DirectoryKind::Direct(Some([x, y])) if (x == a && y == b) || (x == b && y == a)))
        .min_by(|first, second| first.created_at.total_cmp(&second.created_at))
        .map(|room| room.id)
}

pub fn order<'a>(rooms: &[Room<'a>], ids: &[&[u16]]) -> Vec<&'a [u16]> {
    let channels: HashMap<_, _> = rooms
        .iter()
        .filter(|room| matches!(room.kind, DirectoryKind::Channel))
        .map(|room| (room.id, room.id))
        .collect();
    let mut placed = HashSet::new();
    ids.iter()
        .filter_map(|id| channels.get(id).copied())
        .filter(|id| placed.insert(*id))
        .collect()
}

pub fn name_for<'a>(kind: Kind<'_>, value: &'a [u16]) -> Result<&'a [u16], Refusal> {
    let name = clip(value, MAX_NAME);
    match kind {
        Kind::Pair(_) => Err(Refusal::PairName),
        Kind::Channel if name.is_empty() => Err(Refusal::MissingName),
        _ => Ok(name),
    }
}

pub fn topic_for<'a>(kind: Kind<'_>, value: &'a [u16]) -> Result<&'a [u16], Refusal> {
    if kind.channel() {
        Ok(trim(clip(value, MAX_TOPIC)))
    } else {
        Err(Refusal::DirectTopic)
    }
}

pub fn placement_for<'a>(kind: Kind<'_>, input: Placement<'a>) -> Result<Placement<'a>, Refusal> {
    if !kind.channel() {
        return Err(Refusal::DirectPlacement);
    }
    Ok(Placement {
        workspace: input.workspace.map(|value| clip(value, MAX_PLACEMENT)),
        category: input.category.map(|value| clip(value, MAX_PLACEMENT)),
    })
}

pub fn archive(
    kind: Kind<'_>,
    archived: bool,
    current: Option<f64>,
    now: f64,
) -> Result<Option<f64>, Refusal> {
    if !kind.channel() {
        return Err(Refusal::DirectArchive);
    }
    Ok(archived.then_some(current.unwrap_or(now)))
}

#[derive(Clone, Copy)]
pub enum Wake {
    Default,
    All,
    Mentions,
}

pub fn wake(kind: Kind<'_>, setting: Wake) -> Result<Option<Wake>, Refusal> {
    if !kind.channel() {
        return Err(Refusal::DirectWake);
    }
    Ok(match setting {
        Wake::Default => None,
        other => Some(other),
    })
}

pub fn visibility(kind: Kind<'_>, public: bool) -> Result<bool, Refusal> {
    if kind.channel() {
        Ok(public)
    } else {
        Err(Refusal::DirectVisibility)
    }
}

pub fn advance_cursor(before: f64, requested: Option<f64>, newest: Option<f64>) -> Option<f64> {
    let target = match (requested, newest) {
        (Some(at), Some(bound)) if !at.is_nan() && !bound.is_nan() => at.min(bound),
        (None, Some(bound)) => bound,
        (Some(at), None) => at,
        _ => return None,
    };
    (target.is_finite() && target > before).then_some(target)
}

pub struct Join<'a> {
    pub member: &'a [u16],
    pub existing: bool,
    pub coordinator: bool,
    pub archived: bool,
    pub member_count: usize,
}

/// Return a changed group participant list when joining alters the group.
/// An existing membership does not consume a new slot.
pub fn join<'a>(kind: Kind<'a>, request: Join<'a>) -> Result<Option<Vec<&'a [u16]>>, Refusal> {
    if request.archived {
        return Err(Refusal::Archived);
    }
    if !kind.channel() && request.coordinator {
        return Err(Refusal::DirectCoordinator);
    }
    if request.existing {
        return Ok(None);
    }
    validate_join(kind, request.member_count)?;
    Ok(match kind {
        Kind::Group(peers) => {
            let mut next = peers.to_vec();
            next.push(request.member);
            next.sort_unstable();
            Some(next)
        }
        _ => None,
    })
}

fn validate_join(kind: Kind<'_>, member_count: usize) -> Result<(), Refusal> {
    match kind {
        Kind::Pair(_) => return Err(Refusal::PairJoin),
        Kind::Group(group) if group.len() >= MAX_DM_PARTICIPANTS => {
            return Err(Refusal::ParticipantLimit);
        }
        _ => {}
    }
    if member_count >= MAX_MEMBERS {
        Err(Refusal::MemberLimit)
    } else {
        Ok(())
    }
}

pub fn check_initial_members(count: usize) -> Result<(), Refusal> {
    if count > MAX_MEMBERS {
        Err(Refusal::InitialMemberLimit)
    } else {
        Ok(())
    }
}

pub fn depart<'a>(kind: Kind<'a>, member: &[u16]) -> Option<Vec<&'a [u16]>> {
    let Kind::Group(peers) = kind else {
        return None;
    };
    Some(
        peers
            .iter()
            .copied()
            .filter(|peer| *peer != member)
            .collect(),
    )
}

pub fn replace<'a>(kind: Kind<'a>, old: &[u16], new: &'a [u16]) -> Option<Vec<&'a [u16]>> {
    let peers = match &kind {
        Kind::Channel => return None,
        Kind::Pair(pair) => pair.as_slice(),
        Kind::Group(group) => group,
    };
    let mut seen = HashSet::new();
    Some(
        peers
            .iter()
            .copied()
            .map(|peer| if peer == old { new } else { peer })
            .filter(|peer| seen.insert(*peer))
            .collect(),
    )
}

fn clip(value: &[u16], limit: usize) -> &[u16] {
    let value = trim(value);
    &value[..value.len().min(limit)]
}
