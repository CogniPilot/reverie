//! Transport observations from the installed Board and chat services.
use super::board_issues::OfficeBoardRead;
use napi_derive::napi;
use reverie_contracts::{
    board_issues::BoardError,
    board_state::notes::{Admission, Command, PollOptions, Target},
};

#[napi(object)]
pub struct BoardNoteAdmission {
    pub current: bool,
    pub member: Option<String>,
    pub may_edit: bool,
    pub may_plan: bool,
    pub may_decide: bool,
    pub target_exists: Option<bool>,
    pub session: Option<String>,
    pub room_members: Option<Vec<String>>,
}

#[napi]
pub struct OfficeBoardNote {
    command: Result<Command, BoardError>,
}

#[napi]
pub fn office_board_note(id: String, message: Option<String>, body: String) -> OfficeBoardNote {
    let target = match message {
        Some(message) => Target::Poll { room: id, message },
        None => Target::Focus(id),
    };
    OfficeBoardNote {
        command: Command::parse(target, &body),
    }
}

#[napi]
impl OfficeBoardNote {
    #[napi]
    pub fn describe(&self) -> OfficeBoardRead {
        self.reply(|command| Ok(command.describe()))
    }

    #[napi]
    pub fn authorize(&self, admission: BoardNoteAdmission, write: bool) -> OfficeBoardRead {
        self.reply(|command| {
            command.authorize(
                &Admission {
                    current: admission.current,
                    member: admission.member.as_deref(),
                    may_edit: admission.may_edit,
                    may_plan: admission.may_plan,
                    may_decide: admission.may_decide,
                    target_exists: admission.target_exists.unwrap_or_default(),
                    session: admission.session.as_deref(),
                    room_members: admission.room_members.as_deref(),
                },
                write,
            )?;
            Ok("null".into())
        })
    }

    #[napi]
    pub fn check_poll(&self, options: Option<String>, expected: Option<String>) -> OfficeBoardRead {
        self.reply(|command| {
            let options = options.ok_or_else(|| command.target().missing())?;
            let observed = PollOptions::parse(&options)?;
            if let Some(expected) = expected {
                PollOptions::parse(&expected)?.verify(&observed)?;
            }
            Ok("null".into())
        })
    }

    #[napi]
    pub fn apply(
        &self,
        current: String,
        actor: String,
        options: Option<String>,
    ) -> OfficeBoardRead {
        self.reply(|command| {
            let poll = options.as_deref().map(PollOptions::parse).transpose()?;
            command.apply(&current, &actor, poll.as_ref())
        })
    }

    #[napi]
    pub fn read(&self, current: String, revision: f64) -> OfficeBoardRead {
        self.reply(|_| Command::read(&current, revision as u64))
    }
}

impl OfficeBoardNote {
    fn reply(
        &self,
        action: impl FnOnce(&Command) -> Result<String, BoardError>,
    ) -> OfficeBoardRead {
        match self
            .command
            .as_ref()
            .map_err(|error| BoardError::new(error.status, error.message.clone()))
            .and_then(action)
        {
            Ok(body) => OfficeBoardRead { status: 200, body },
            Err(error) => OfficeBoardRead {
                status: u32::from(error.status),
                body: error.message,
            },
        }
    }
}
