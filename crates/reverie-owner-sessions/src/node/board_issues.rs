//! Node transport for authorized reads of the installed Board's committed cards.
use napi_derive::napi;
use reverie_contracts::{
    board_issues::{BoardError, Snapshot},
    board_state::{issue, track},
};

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
}

#[napi]
pub fn office_board_issue(
    operation: String,
    body: String,
    may_plan: bool,
) -> OfficeBoardCardCommand {
    let command = match operation.as_str() {
        "create" => issue::Command::parse(issue::Kind::Create, &body, may_plan),
        "edit" => issue::Command::parse(issue::Kind::Edit, &body, may_plan),
        _ => Err(BoardError {
            status: 400,
            message: "Unknown Board issue operation".into(),
        }),
    };
    OfficeBoardCardCommand {
        command: command.map(Command::Issue),
    }
}

#[napi]
pub fn office_board_track(body: String) -> OfficeBoardCardCommand {
    OfficeBoardCardCommand {
        command: track::Command::parse(&body).map(Command::Track),
    }
}

enum Command {
    Issue(issue::Command),
    Track(track::Command),
}

impl Command {
    fn fields(&self) -> String {
        match self {
            Self::Issue(command) => command.fields(),
            Self::Track(command) => command.fields(),
        }
    }

    fn authorize(&self, observations: &str) -> Result<(), BoardError> {
        match self {
            Self::Issue(command) => command.authorize(observations),
            Self::Track(command) => command.authorize(observations),
        }
    }

    fn apply(&self, current: &str, observations: &str) -> Result<String, BoardError> {
        match self {
            Self::Issue(command) => command.apply(current, observations),
            Self::Track(command) => command.apply(current, observations),
        }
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
