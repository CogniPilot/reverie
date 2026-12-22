//! Node transport for authorized reads of the installed Board's committed cards.
use napi::bindgen_prelude::Function;
use napi_derive::napi;
use reverie_contracts::{
    board_attention,
    board_issues::{BoardError, Snapshot},
    board_state::cards::{Command, Kind},
    board_view,
};

#[napi]
pub fn office_board_identity(caller: String) -> OfficeBoardRead {
    response(board_view::identity(&caller))
}

#[napi]
pub fn office_board_capabilities(observation: String) -> OfficeBoardRead {
    response(board_view::capabilities(&observation))
}

#[napi]
pub fn office_board_waiting(
    rooms: String,
    decisions: String,
    session: Option<String>,
    now: f64,
    messages: Function<'_, u32, String>,
) -> napi::Result<String> {
    board_attention::waiting(&rooms, &decisions, session.as_deref(), now, |index| {
        observed_messages(&messages, index)
    })
    .map_err(unavailable)
}

fn observed_messages(
    messages: &Function<'_, u32, String>,
    index: usize,
) -> Result<String, BoardError> {
    u32::try_from(index)
        .ok()
        .and_then(|index| messages.call(index).ok())
        .ok_or_else(|| BoardError::new(503, "The committed Board is unavailable"))
}

fn unavailable(error: BoardError) -> napi::Error {
    napi::Error::from_reason(error.message)
}

#[napi(object)]
pub struct OfficeBoardRead {
    pub status: u32,
    pub body: String,
}

fn response(result: Result<String, BoardError>) -> OfficeBoardRead {
    match result {
        Ok(data) => OfficeBoardRead {
            status: 200,
            body: format!(r#"{{"success":true,"data":{data}}}"#),
        },
        Err(error) => OfficeBoardRead {
            status: u32::from(error.status),
            body: serde_json::json!({"success": false, "error": error.message}).to_string(),
        },
    }
}

#[napi]
pub struct OfficeBoardIssues {
    snapshot: Snapshot,
}

#[napi]
impl OfficeBoardIssues {
    #[napi(factory)]
    pub fn open(wire: String) -> napi::Result<Self> {
        let snapshot = Snapshot::parse(&wire).map_err(unavailable)?;
        Ok(Self { snapshot })
    }

    #[napi]
    pub fn issue(&self, id: String) -> Option<String> {
        self.snapshot.issue(&id)
    }

    #[napi]
    pub fn exact(&self, id: String) -> OfficeBoardRead {
        response(self.snapshot.exact(&id))
    }

    #[napi]
    pub fn list(&self, query: String, roster: String, member: Option<String>) -> OfficeBoardRead {
        let member = member.map(|id| id.encode_utf16().collect::<Vec<_>>());
        response(self.snapshot.list(&query, &roster, member.as_deref()))
    }

    #[napi]
    pub fn owner_ids(&self, roster: String) -> napi::Result<String> {
        self.snapshot.owner_ids(&roster).map_err(unavailable)
    }

    #[napi]
    pub fn projection(&self, roster: String, now: f64) -> napi::Result<String> {
        self.snapshot.projection(&roster, now).map_err(unavailable)
    }

    #[napi]
    pub fn view(
        &self,
        observation: String,
        rooms: String,
        stored: Function<'_, (), String>,
        messages: Function<'_, u32, String>,
    ) -> OfficeBoardRead {
        response(board_view::view(
            &self.snapshot,
            &observation,
            &rooms,
            || {
                stored
                    .call(())
                    .map_err(|_| BoardError::new(503, "The committed Board is unavailable"))
            },
            |index| observed_messages(&messages, index),
        ))
    }

    #[napi]
    pub fn open_assignments(&self, employee: String) -> String {
        let employee: Vec<_> = employee.encode_utf16().collect();
        self.snapshot.open_assignments(&employee)
    }

    #[napi]
    pub fn resume_assignment(&self, employee: String) -> String {
        let employee: Vec<_> = employee.encode_utf16().collect();
        self.snapshot.resume_assignment(&employee)
    }
}

#[napi]
pub fn office_board_issue(
    operation: String,
    body: String,
    may_plan: bool,
) -> OfficeBoardCardCommand {
    let command = match operation.as_str() {
        "create" => Command::parse(Kind::Create, &body, may_plan),
        "edit" => Command::parse(Kind::Edit, &body, may_plan),
        _ => Err(BoardError {
            status: 400,
            message: "Unknown Board issue operation".into(),
        }),
    };
    OfficeBoardCardCommand { command }
}

#[napi]
pub fn office_board_track(body: String) -> OfficeBoardCardCommand {
    OfficeBoardCardCommand {
        command: Command::parse(Kind::Track, &body, false),
    }
}

#[napi]
pub struct OfficeBoardCardCommand {
    command: Result<Command, BoardError>,
}

#[napi]
impl OfficeBoardCardCommand {
    #[napi]
    pub fn fields(&self) -> OfficeBoardRead {
        self.result(|command| Ok(command.fields()))
    }

    #[napi]
    pub fn detail(&self, id: String) -> OfficeBoardRead {
        self.result(|command| Ok(command.detail(&id)))
    }

    #[napi]
    pub fn authorize(&self, observations: String) -> OfficeBoardRead {
        self.result(|command| command.authorize(&observations).map(|()| "null".into()))
    }

    #[napi]
    pub fn apply(&self, current: String, observations: String) -> OfficeBoardRead {
        self.result(|command| command.apply(&current, &observations))
    }
}

impl OfficeBoardCardCommand {
    fn result(
        &self,
        action: impl FnOnce(&Command) -> Result<String, BoardError>,
    ) -> OfficeBoardRead {
        let result = self
            .command
            .as_ref()
            .map_err(|error| BoardError {
                status: error.status,
                message: error.message.clone(),
            })
            .and_then(action);
        match result {
            Ok(body) => OfficeBoardRead { status: 200, body },
            Err(error) => OfficeBoardRead {
                status: u32::from(error.status),
                body: error.message,
            },
        }
    }
}
