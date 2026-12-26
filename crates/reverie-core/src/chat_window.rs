//! Ordering, visibility and delivery cursors for the bounded live chat window.
pub const MAX_MESSAGES_PER_ROOM: u32 = 1000;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RoomAccess {
    Read,
    Hidden,
    JoinFirst,
}

pub fn room_access(can_see_company: bool, agent: bool, joined: bool, public: bool) -> RoomAccess {
    if !can_see_company {
        RoomAccess::Hidden
    } else if agent && !joined {
        if public {
            RoomAccess::JoinFirst
        } else {
            RoomAccess::Hidden
        }
    } else {
        RoomAccess::Read
    }
}

pub struct OwnerHistory {
    pub verified: bool,
    pub agent: bool,
    pub parent_header: bool,
    pub service_header: bool,
    pub own_room: bool,
    pub personal_dm: bool,
}

impl OwnerHistory {
    pub fn enabled(&self) -> bool {
        self.verified
            && !self.agent
            && !self.parent_header
            && !self.service_header
            && self.own_room
            && self.personal_dm
    }
}

/// Select the primary or paired viewer's monotonic cutoff from committed data.
/// An invalid stored preference is empty. An invalid message time cannot be cleared.
pub fn owner_history_after(previous: Option<f64>, latest: Option<f64>) -> Option<f64> {
    let previous = previous
        .filter(|at| valid_history_time(*at))
        .unwrap_or(-1.0);
    match latest {
        Some(at) if valid_history_time(at) => Some(previous.max(at)),
        Some(_) => None,
        None => Some(previous),
    }
}

fn valid_history_time(at: f64) -> bool {
    (-1.0..=9_007_199_254_740_991.0).contains(&at) && at.fract() == 0.0
}

pub enum ReadPlan {
    Recent { limit: f64 },
    Unread { limit: usize },
    ExactSessionRequired,
    InvalidUnreadLimit,
}

pub fn read_plan(
    unread: bool,
    exact_session: bool,
    since_provided: bool,
    limit: Option<f64>,
) -> ReadPlan {
    let limit = limit.unwrap_or(50.);
    if !unread {
        return ReadPlan::Recent { limit };
    }
    if !exact_session {
        return ReadPlan::ExactSessionRequired;
    }
    if since_provided
        || !limit.is_finite()
        || limit.fract() != 0.
        || !(1. ..=9_007_199_254_740_991.).contains(&limit)
    {
        return ReadPlan::InvalidUnreadLimit;
    }
    ReadPlan::Unread {
        limit: limit.min(200.) as usize,
    }
}

/// A recent history read returns the tail after the timestamp, in room order.
pub fn recent_indices(times: &[f64], since: Option<f64>, limit: Option<f64>) -> Vec<usize> {
    let since = since.unwrap_or(0.);
    let limit = limit.unwrap_or(200.);
    let mut indices: Vec<_> = times
        .iter()
        .enumerate()
        .filter_map(|(index, &at)| (at > since).then_some(index))
        .collect();
    // JS slice truncates a fractional start and treats NaN as zero. Limit is
    // the requested tail length, so truncation belongs on the start, not limit.
    let discard = (indices.len() as f64 - limit).max(0.) as usize;
    indices.drain(..discard.min(indices.len()));
    indices
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Sender<'a> {
    Agent(&'a str),
    Person(&'a str),
    System,
    Other,
}

impl Sender<'_> {
    fn actionable_by(self, reader: Self) -> bool {
        match self {
            Self::System => false,
            Self::Agent(_) | Self::Person(_) => self != reader,
            Self::Other => true,
        }
    }
}

pub struct Message<'a> {
    pub id: &'a str,
    pub at: f64,
    pub sender: Sender<'a>,
    pub deleted: bool,
}

pub struct Cursor<'a> {
    pub id: &'a str,
    pub at: f64,
}

pub struct Page {
    pub indices: Vec<usize>,
    pub more: bool,
}

pub fn unread_page(
    window: &[Message<'_>],
    session: &str,
    seen: Option<Cursor<'_>>,
    limit: usize,
) -> Page {
    let prior = seen
        .as_ref()
        .and_then(|seen| window.iter().position(|row| row.id == seen.id));
    let new_rows = window.iter().enumerate().filter(|(index, row)| {
        seen.as_ref()
            .is_none_or(|seen| prior.map_or(row.at > seen.at, |prior| *index > prior))
            && !row.deleted
            && row.sender.actionable_by(Sender::Agent(session))
    });
    let mut indices: Vec<_> = new_rows
        .take(limit.saturating_add(1))
        .map(|(index, _)| index)
        .collect();
    let more = indices.len() > limit;
    indices.truncate(limit);
    Page { indices, more }
}

pub struct Crossing {
    pub count: usize,
    pub latest: Vec<usize>,
}

/// Guarded posts require the cursor to be visible in the same room window.
/// Only the latest five crossings are needed for the refusal envelope.
pub fn crossing(
    window: &[Message<'_>],
    cursor: &str,
    author: Sender<'_>,
    history_after: Option<f64>,
) -> Option<Crossing> {
    let visible = |row: &Message<'_>| history_after.is_none_or(|after| row.at > after);
    let from = window
        .iter()
        .position(|row| row.id == cursor && visible(row))?;
    let eligible = window
        .iter()
        .enumerate()
        .skip(from + 1)
        .filter(|(_, row)| visible(row) && !row.deleted && row.sender.actionable_by(author));
    let mut count = 0;
    let mut latest = Vec::with_capacity(5);
    for (index, _) in eligible.rev() {
        count += 1;
        if latest.len() < 5 {
            latest.push(index);
        }
    }
    latest.reverse();
    Some(Crossing { count, latest })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_history_advances_only_through_a_valid_committed_time() {
        assert_eq!(owner_history_after(None, None), Some(-1.0));
        assert_eq!(owner_history_after(Some(2.5), None), Some(-1.0));
        assert_eq!(owner_history_after(Some(4.0), Some(3.0)), Some(4.0));
        assert_eq!(owner_history_after(Some(2.0), Some(7.0)), Some(7.0));
        assert_eq!(owner_history_after(Some(2.0), Some(f64::INFINITY)), None);
    }

    fn message(id: &str, at: f64) -> Message<'_> {
        Message {
            id,
            at,
            sender: Sender::Person("owner"),
            deleted: false,
        }
    }

    #[test]
    fn equal_timestamp_rows_follow_a_present_cursor_and_stop_at_the_page_limit() {
        let rows = [
            message("first", 1.),
            message("second", 1.),
            message("third", 1.),
        ];
        let cursor = Cursor {
            id: "first",
            at: 1.,
        };
        let page = unread_page(&rows, "agent", Some(cursor), 1);
        assert_eq!(page.indices, [1]);
        assert!(page.more);
        let cursor = Cursor { id: "gone", at: 1. };
        assert!(
            unread_page(&rows, "agent", Some(cursor), 1)
                .indices
                .is_empty()
        );
    }

    #[test]
    fn crossing_does_not_expose_rows_or_cursors_before_the_owners_cutoff() {
        let rows = [
            message("hidden", 1.),
            message("shown", 2.),
            message("same-writer", 3.),
            Message {
                sender: Sender::Agent("agent"),
                ..message("later", 4.)
            },
        ];
        assert!(crossing(&rows, "hidden", Sender::Person("owner"), Some(1.)).is_none());
        let refusal = crossing(&rows, "shown", Sender::Person("owner"), Some(1.)).unwrap();
        assert_eq!(refusal.count, 1);
        assert_eq!(refusal.latest, [3]);
    }

    #[test]
    fn fractional_recent_limit_matches_slice_start_semantics() {
        assert_eq!(recent_indices(&[1., 2., 3.], Some(0.), Some(1.25)), [1, 2]);
    }
}
