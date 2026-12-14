//! Node transport for authorized reads of the installed Board's committed cards.
use napi_derive::napi;
use reverie_contracts::board_issues::{BoardError, Snapshot};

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
