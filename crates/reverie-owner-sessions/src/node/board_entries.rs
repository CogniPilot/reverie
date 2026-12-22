//! Installed Console transport for the shared Board entry commands.
use super::board_issues::OfficeBoardRead;
use napi_derive::napi;
use reverie_contracts::{
    board_issues::BoardError,
    board_state::entries::{Actor, Admission, Command, Kind},
};

#[napi(object)]
pub struct BoardEntryActor {
    pub by: String,
    pub name: String,
    pub owner: bool,
    pub may_plan: bool,
}

#[napi(object)]
pub struct BoardEntryAdmission {
    pub current: bool,
    pub may_edit: bool,
    pub may_plan: bool,
    pub name: String,
}

#[napi]
pub struct OfficeBoardEntry {
    command: Result<Command, BoardError>,
    actor: BoardEntryActor,
}

#[napi]
pub fn office_board_entry(
    operation: String,
    body: String,
    actor: BoardEntryActor,
) -> OfficeBoardEntry {
    OfficeBoardEntry {
        command: Kind::named(&operation).and_then(|kind| Command::parse(kind, &body)),
        actor,
    }
}

#[napi]
impl OfficeBoardEntry {
    #[napi]
    pub fn id_prefix(&self) -> Option<String> {
        self.command
            .as_ref()
            .ok()?
            .kind()
            .id_prefix()
            .map(|prefix| prefix.to_string())
    }

    #[napi]
    pub fn describe(&self, id: String) -> OfficeBoardRead {
        self.reply(|command, actor| Ok(command.describe(&id, actor)))
    }

    #[napi]
    pub fn authorize(&self, admission: BoardEntryAdmission) -> OfficeBoardRead {
        self.reply(|command, actor| {
            command.authorize(
                actor,
                &Admission {
                    current: admission.current,
                    may_edit: admission.may_edit,
                    may_plan: admission.may_plan,
                    name: &admission.name,
                },
            )?;
            Ok("null".into())
        })
    }

    #[napi]
    pub fn apply(&self, current: String, id: String, at: f64) -> OfficeBoardRead {
        self.reply(|command, actor| command.apply(&current, &id, actor, at as u64))
    }
}

impl OfficeBoardEntry {
    fn reply(
        &self,
        action: impl FnOnce(&Command, &Actor<'_>) -> Result<String, BoardError>,
    ) -> OfficeBoardRead {
        let actor = Actor {
            by: &self.actor.by,
            name: &self.actor.name,
            owner: self.actor.owner,
            may_plan: self.actor.may_plan,
        };
        match self.command.as_ref() {
            Ok(command) => match action(command, &actor) {
                Ok(body) => OfficeBoardRead { status: 200, body },
                Err(error) => refused(error),
            },
            Err(error) => refused(BoardError::new(error.status, error.message.clone())),
        }
    }
}

fn refused(error: BoardError) -> OfficeBoardRead {
    OfficeBoardRead {
        status: u32::from(error.status),
        body: error.message,
    }
}
