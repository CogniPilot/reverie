//! Async Node transport for the native Board store's committed revision.
use napi::{Env, Task, bindgen_prelude::AsyncTask};
use napi_derive::napi;
use reverie_store::board::{Revision, RevisionRefusal};
use std::{path::PathBuf, sync::Arc};

#[napi]
pub fn office_load_board(path: String) -> AsyncTask<BoardIo> {
    AsyncTask::new(BoardIo::Read(PathBuf::from(path)))
}

#[napi]
pub struct OfficeBoardRevision {
    version: Arc<Revision>,
}

#[napi(object)]
pub struct OfficeBoardNext {
    pub revision: Option<f64>,
    pub error: Option<String>,
}

#[napi]
impl OfficeBoardRevision {
    #[napi]
    pub fn contents(&self) -> Option<String> {
        self.version.contents().map(str::to_owned)
    }

    #[napi]
    pub fn next(&self, expected: Option<f64>) -> OfficeBoardNext {
        if let Some(expected) = expected
            && !((0.0..=9_007_199_254_740_991.0).contains(&expected) && expected.fract() == 0.0)
        {
            return OfficeBoardNext {
                revision: None,
                error: Some("Invalid Board revision".into()),
            };
        }
        match self.version.next(expected.map(|value| value as u64)) {
            Ok(revision) => OfficeBoardNext {
                revision: Some(revision as f64),
                error: None,
            },
            Err(error) => OfficeBoardNext {
                revision: None,
                error: Some(refusal(error)),
            },
        }
    }

    #[napi]
    pub fn publish(&self, draft: String) -> AsyncTask<BoardIo> {
        AsyncTask::new(BoardIo::Publish {
            base: Arc::clone(&self.version),
            draft,
        })
    }
}

fn refusal(error: RevisionRefusal) -> String {
    match error {
        RevisionRefusal::Conflict { current, sent } => {
            format!("The board changed (rev {current}, you sent {sent}); reload and try again")
        }
        RevisionRefusal::Exhausted => "The Board revision limit was reached".into(),
    }
}

pub enum BoardIo {
    Read(PathBuf),
    Publish { base: Arc<Revision>, draft: String },
}

impl Task for BoardIo {
    type Output = Revision;
    type JsValue = OfficeBoardRevision;

    fn compute(&mut self) -> napi::Result<Self::Output> {
        match self {
            Self::Read(path) => Revision::load(path),
            Self::Publish { base, draft } => base.publish(draft),
        }
        .map_err(|error| napi::Error::from_reason(error.code()))
    }

    fn resolve(&mut self, _env: Env, version: Self::Output) -> napi::Result<Self::JsValue> {
        Ok(OfficeBoardRevision {
            version: Arc::new(version),
        })
    }
}
