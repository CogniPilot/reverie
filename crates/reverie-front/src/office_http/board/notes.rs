//! Exact path components for Board focus and poll notes.
use super::{Problem, path_component};
use reverie_contracts::board_state::notes::{AGENTS_PATH, POLLS_PATH, Target};

pub(in crate::office_http) enum NotePath<'a> {
    Focus(&'a str),
    Poll { room: &'a str, message: &'a str },
}

impl<'a> NotePath<'a> {
    pub(super) fn at(path: &'a str) -> Option<Self> {
        if let Some(member) = path.strip_prefix(AGENTS_PATH) {
            return one(member).then_some(Self::Focus(member));
        }
        let tail = path.strip_prefix(POLLS_PATH)?.strip_suffix("/note")?;
        let (room, message) = tail.split_once('/')?;
        (one(room) && one(message)).then_some(Self::Poll { room, message })
    }

    pub(super) fn decode(self) -> Result<Target, Problem> {
        match self {
            Self::Focus(member) => Ok(Target::Focus(decode(member)?)),
            Self::Poll { room, message } => Ok(Target::Poll {
                room: decode(room)?,
                message: decode(message)?,
            }),
        }
    }
}

fn one(part: &str) -> bool {
    !part.is_empty() && !part.contains('/')
}

fn decode(part: &str) -> Result<String, Problem> {
    path_component(part, 3072).ok_or(Problem::new(400, "Invalid Board note ID"))
}
