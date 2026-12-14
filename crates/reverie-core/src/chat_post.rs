//! Decisions for one message posting against the current room.
use std::collections::HashSet;

pub const MAX_MESSAGE_UNITS: usize = 8_000;
pub const MAX_REPLY_TARGETS: usize = 8;
const USER: &[u16] = &[b'u' as u16, b's' as u16, b'e' as u16, b'r' as u16];

pub struct Room<'a> {
    pub id: &'a [u16],
    pub archived: bool,
    pub participants: Option<&'a [Vec<u16>]>,
    pub members: &'a [Vec<u16>],
    pub last_at: Option<f64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Author<'a> {
    User,
    Agent(&'a [u16]),
    Bot,
    System,
    External,
    Other,
}

pub struct Draft<'a> {
    pub author: Author<'a>,
    pub text: &'a [u16],
    pub attachments: bool,
    pub reply_to: Option<&'a [u16]>,
    pub also_answers: Option<&'a [Vec<u16>]>,
    pub addresses: Option<&'a [Vec<u16>]>,
    pub now: f64,
}

pub struct ReplyEvidence {
    pub id: Vec<u16>,
    pub room_id: Vec<u16>,
    pub deleted: bool,
}

#[derive(Debug, PartialEq)]
pub struct Post<'a> {
    pub text: &'a [u16],
    pub addresses: Option<Vec<&'a [u16]>>,
    pub at: f64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal<'a> {
    Archived,
    ExternalDm,
    BotDm,
    ParticipantLeft,
    OutsideDm,
    Empty,
    InvalidReplyLinks,
    MissingReply,
    OutsideRoom(&'a [u16]),
    EmptyAddresses,
    InvalidTimestamp,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error<'a, E> {
    Refused(Refusal<'a>),
    Observation(E),
}

impl<'a, E> From<Refusal<'a>> for Error<'a, E> {
    fn from(refusal: Refusal<'a>) -> Self {
        Self::Refused(refusal)
    }
}

/// Use the latest live message or a durable observation supplied by the caller.
/// A present tombstone is a refusal, even if an earlier record was readable.
pub fn prepare<'a, E>(
    room: &Room<'_>,
    draft: &Draft<'a>,
    mut observe: impl FnMut(&[u16]) -> Result<Option<ReplyEvidence>, E>,
) -> Result<Post<'a>, Error<'a, E>> {
    permit_author(room, draft.author)?;
    let text = clip(draft.text, MAX_MESSAGE_UNITS);
    if text.is_empty() && !draft.attachments {
        return Err(Refusal::Empty.into());
    }
    for target in targets(draft)? {
        let found = observe(target).map_err(Error::Observation)?;
        if !found.is_some_and(|row| row.id == target && row.room_id == room.id && !row.deleted) {
            return Err(Refusal::MissingReply.into());
        }
    }
    let addresses = addresses(room, draft.addresses)?;
    let at = match room.last_at {
        Some(last) if draft.now <= last => last + 1.,
        _ => draft.now,
    };
    if !at.is_finite() {
        return Err(Refusal::InvalidTimestamp.into());
    }
    Ok(Post {
        text,
        addresses,
        at,
    })
}

/// Only marked user messages carry owner speech or typing evidence.
pub fn keep_owner_mark(author: Author<'_>, mark: &[u16]) -> bool {
    author == Author::User
        && (mark.iter().copied().eq("owner_typed".encode_utf16())
            || mark.iter().copied().eq("owner_spoken".encode_utf16()))
}

fn permit_author<'a>(room: &Room<'_>, author: Author<'_>) -> Result<(), Refusal<'a>> {
    if author == Author::System {
        return Ok(());
    }
    if room.archived {
        return Err(Refusal::Archived);
    }
    let Some(participants) = room.participants else {
        return Ok(());
    };
    match author {
        Author::External => return Err(Refusal::ExternalDm),
        Author::Bot => return Err(Refusal::BotDm),
        _ => {}
    }
    if participants
        .iter()
        .any(|id| id != USER && !room.members.contains(id))
    {
        return Err(Refusal::ParticipantLeft);
    }
    if let Author::Agent(id) = author
        && !participants.iter().any(|participant| participant == id)
    {
        return Err(Refusal::OutsideDm);
    }
    Ok(())
}

fn targets<'a>(draft: &Draft<'a>) -> Result<Vec<&'a [u16]>, Refusal<'a>> {
    let primary = draft.reply_to.filter(|id| !id.is_empty());
    if draft.also_answers.is_some()
        && (primary.is_none() || !matches!(draft.author, Author::Agent(_)))
    {
        return Err(Refusal::InvalidReplyLinks);
    }
    let targets: Vec<_> = primary
        .into_iter()
        .chain(
            draft
                .also_answers
                .unwrap_or_default()
                .iter()
                .map(Vec::as_slice),
        )
        .take(MAX_REPLY_TARGETS + 1)
        .collect();
    let mut seen = HashSet::new();
    if targets.len() > MAX_REPLY_TARGETS || targets.iter().any(|id| !seen.insert(*id)) {
        return Err(Refusal::InvalidReplyLinks);
    }
    Ok(targets)
}

fn addresses<'a>(
    room: &Room<'_>,
    selected: Option<&'a [Vec<u16>]>,
) -> Result<Option<Vec<&'a [u16]>>, Refusal<'a>> {
    let Some(selected) = selected else {
        return Ok(None);
    };
    let mut seen = HashSet::new();
    let mut addressees = Vec::new();
    for id in selected
        .iter()
        .map(Vec::as_slice)
        .filter(|id| seen.insert(*id))
    {
        if id != USER && !room.members.iter().any(|member| member == id) {
            return Err(Refusal::OutsideRoom(id));
        }
        addressees.push(id);
    }
    if addressees.is_empty() {
        return Err(Refusal::EmptyAddresses);
    }
    Ok(Some(addressees))
}

fn clip(text: &[u16], max: usize) -> &[u16] {
    // ECMAScript trim uses WhiteSpace and LineTerminator. Clipping uses
    // code units so a message cut at its limit retains its original bytes.
    let start = text
        .iter()
        .position(|&unit| !whitespace(unit))
        .unwrap_or(text.len());
    let end = text
        .iter()
        .rposition(|&unit| !whitespace(unit))
        .map_or(start, |last| last + 1);
    &text[start..end.min(start.saturating_add(max))]
}

fn whitespace(unit: u16) -> bool {
    matches!(
        unit,
        0x0009..=0x000d
            | 0x0020
            | 0x00a0
            | 0x1680
            | 0x2000..=0x200a
            | 0x2028..=0x2029
            | 0x202f
            | 0x205f
            | 0x3000
            | 0xfeff
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dm_permissions_are_checked_before_reading_replies() {
        let agent = [b'a' as u16];
        let target = [b'p' as u16];
        let participants = [USER.to_vec(), agent.to_vec()];
        let draft = Draft {
            author: Author::Agent(&agent),
            text: &agent,
            attachments: false,
            reply_to: Some(&target),
            also_answers: None,
            addresses: None,
            now: 0.,
        };
        let mut room = Room {
            id: &target,
            archived: true,
            participants: Some(&participants),
            members: &[],
            last_at: None,
        };
        let unexpected =
            |_: &[u16]| -> Result<Option<ReplyEvidence>, ()> { panic!("denied post read a reply") };
        assert_eq!(
            prepare(&room, &draft, unexpected),
            Err(Error::Refused(Refusal::Archived))
        );
        room.archived = false;
        assert_eq!(
            prepare(&room, &draft, unexpected),
            Err(Error::Refused(Refusal::ParticipantLeft))
        );
        let members = [agent.to_vec()];
        room.members = &members;
        let foreign = Draft {
            author: Author::Agent(&target),
            ..draft
        };
        assert_eq!(
            prepare(&room, &foreign, unexpected),
            Err(Error::Refused(Refusal::OutsideDm))
        );
        let bot = Draft {
            author: Author::Bot,
            ..draft
        };
        assert_eq!(
            prepare(&room, &bot, unexpected),
            Err(Error::Refused(Refusal::BotDm))
        );
    }

    #[test]
    fn clipping_uses_ecmascript_whitespace_and_counts_utf16_code_units() {
        let mut padded = vec![0xfeff; MAX_MESSAGE_UNITS];
        padded.extend(std::iter::repeat_n(0x61, MAX_MESSAGE_UNITS - 1));
        padded.extend([0xd834, 0xdd1e, 0x2028]);
        let text = clip(&padded, MAX_MESSAGE_UNITS);
        assert_eq!(text.len(), MAX_MESSAGE_UNITS);
        assert_eq!(text.last(), Some(&0xd834));
        assert_eq!(clip(&[0x0085, 0x2029], MAX_MESSAGE_UNITS), &[0x0085]);
    }

    #[test]
    fn validates_reply_shape_before_observation_and_recipients_after_it() {
        let target = [b'p' as u16];
        let duplicated = [target.to_vec()];
        let room = Room {
            id: &target,
            archived: false,
            participants: None,
            members: &[],
            last_at: None,
        };
        let draft = Draft {
            author: Author::Agent(&target),
            text: &target,
            attachments: false,
            reply_to: Some(&target),
            also_answers: Some(&duplicated),
            addresses: Some(&duplicated),
            now: 0.,
        };
        assert_eq!(
            prepare(&room, &draft, |_| -> Result<Option<ReplyEvidence>, ()> {
                panic!("duplicate reply was read")
            }),
            Err(Error::Refused(Refusal::InvalidReplyLinks))
        );
        let single = Draft {
            also_answers: None,
            ..draft
        };
        assert_eq!(
            prepare(&room, &single, |_| Ok::<_, ()>(None)),
            Err(Error::Refused(Refusal::MissingReply))
        );
        assert_eq!(
            prepare(&room, &single, |id| Ok::<_, ()>(Some(ReplyEvidence {
                id: id.to_vec(),
                room_id: target.to_vec(),
                deleted: false,
            }))),
            Err(Error::Refused(Refusal::OutsideRoom(&target))),
        );
    }
}
