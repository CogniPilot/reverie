//! Installed Office adapter for the shared Rust Board importer.
use super::board_issues::OfficeBoardRead;
use napi_derive::napi;
use reverie_contracts::{
    board_issues::BoardError,
    board_state::{
        State,
        import::{Authority, Context, Plan, Request},
    },
};

#[napi(object)]
pub struct BoardImportAuthority {
    pub current: bool,
    pub may_plan: bool,
    pub may_decide: bool,
    pub structured: bool,
}

impl From<BoardImportAuthority> for Authority {
    fn from(authority: BoardImportAuthority) -> Self {
        Self {
            current: authority.current,
            may_plan: authority.may_plan,
            may_decide: authority.may_decide,
            structured: authority.structured,
        }
    }
}

#[napi]
pub struct OfficeBoardImport {
    plan: Result<Plan, BoardError>,
}

#[napi]
pub fn office_board_import(
    body: String,
    context: String,
    by: String,
    at: f64,
    authority: BoardImportAuthority,
) -> OfficeBoardImport {
    let authority = Authority::from(authority);
    let plan = authority.planning().and_then(|()| {
        let request = Request::parse(&body)?;
        request.plan(Context::parse(&context)?, &by, at as u64, &authority)
    });
    OfficeBoardImport { plan }
}

#[napi]
impl OfficeBoardImport {
    #[napi]
    pub fn describe(&self) -> OfficeBoardRead {
        self.reply(|plan| Ok(plan.describe()))
    }

    #[napi]
    pub fn authorize(&self, context: String, authority: BoardImportAuthority) -> OfficeBoardRead {
        self.reply(|plan| {
            plan.authorize(&Context::parse(&context)?, &Authority::from(authority))?;
            Ok("null".into())
        })
    }

    #[napi]
    pub fn preview(&self, current: String) -> OfficeBoardRead {
        self.reply(|plan| plan.preview(read_state(&current)?))
    }

    #[napi]
    pub fn apply(&self, current: String) -> OfficeBoardRead {
        self.reply(|plan| plan.apply(read_state(&current)?))
    }
}

impl OfficeBoardImport {
    fn reply(&self, action: impl FnOnce(&Plan) -> Result<String, BoardError>) -> OfficeBoardRead {
        match self
            .plan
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

fn read_state(wire: &str) -> Result<State, BoardError> {
    State::parse(wire).map_err(|_| BoardError::unavailable())
}
