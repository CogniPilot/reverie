//! Async Node transport for the native Board store's committed revision.
use napi::{Env, Task, bindgen_prelude::AsyncTask};
use napi_derive::napi;
use reverie_contracts::board_state::{Draft, Invalid};
use reverie_store::board::{Opened, Revision};
use std::{path::PathBuf, sync::Arc};

#[napi]
pub fn office_load_board(path: String) -> AsyncTask<BoardIo> {
    AsyncTask::new(BoardIo::Read(PathBuf::from(path)))
}

/// The same load on the calling thread, for a reader that found its revision replaced and
/// has to answer from the Board now on disk before it returns.
#[napi]
pub fn office_load_board_now(path: String) -> napi::Result<OfficeBoardRevision> {
    let opened = Revision::load(&PathBuf::from(path))
        .map_err(|error| napi::Error::from_reason(error.code()))?;
    Ok(OfficeBoardRevision {
        version: Arc::new(opened.revision),
        view: opened.view,
    })
}

#[napi]
pub struct OfficeBoardRevision {
    version: Arc<Revision>,
    view: Option<String>,
}

#[napi(object)]
pub struct OfficeBoardNext {
    pub revision: Option<f64>,
    pub error: Option<String>,
}

#[napi]
impl OfficeBoardRevision {
    #[napi]
    pub fn take_loaded_view(&mut self) -> Option<String> {
        self.view.take()
    }

    /// Whether the Board file is still the one this revision read or published. False when
    /// another writer has replaced it, and when that cannot be told: the caller loads again.
    #[napi]
    pub fn current(&self) -> bool {
        self.version.current().unwrap_or(false)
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
                error: Some(error.to_string()),
            },
        }
    }

    #[napi]
    pub fn prepare(&self, wire: String) -> AsyncTask<PrepareBoard> {
        AsyncTask::new(PrepareBoard {
            base: Arc::clone(&self.version),
            wire: Some(wire),
        })
    }
}

#[napi(object)]
#[derive(Clone)]
pub struct OfficeBoardProblem {
    pub status: u32,
    pub message: String,
}

impl From<Invalid> for OfficeBoardProblem {
    fn from(error: Invalid) -> Self {
        if error.capacity() {
            return Self {
                status: 409,
                message: format!("The board is full at {}; nothing was written", error.path()),
            };
        }
        Self {
            status: 400,
            message: format!("Invalid board change: {error}"),
        }
    }
}

#[napi]
pub struct OfficeBoardDraft {
    base: Arc<Revision>,
    draft: Option<Draft>,
    problem: Option<OfficeBoardProblem>,
}

#[napi]
impl OfficeBoardDraft {
    #[napi]
    pub fn problem(&self) -> Option<OfficeBoardProblem> {
        self.problem.clone()
    }

    #[napi]
    pub fn publish(&mut self) -> napi::Result<AsyncTask<BoardIo>> {
        let draft = self
            .draft
            .take()
            .ok_or_else(|| napi::Error::from_reason("No checked Board draft"))?;
        Ok(AsyncTask::new(BoardIo::Publish {
            base: Arc::clone(&self.base),
            draft,
        }))
    }
}

pub struct PrepareBoard {
    base: Arc<Revision>,
    wire: Option<String>,
}

impl Task for PrepareBoard {
    type Output = Result<Draft, Invalid>;
    type JsValue = OfficeBoardDraft;

    fn compute(&mut self) -> napi::Result<Self::Output> {
        let wire = self
            .wire
            .take()
            .ok_or_else(|| napi::Error::from_reason("No Board draft to check"))?;
        Ok(Draft::parse(wire))
    }

    fn resolve(&mut self, _env: Env, checked: Self::Output) -> napi::Result<Self::JsValue> {
        let (draft, problem) = match checked {
            Ok(draft) => (Some(draft), None),
            Err(error) => (None, Some(error.into())),
        };
        Ok(OfficeBoardDraft {
            base: Arc::clone(&self.base),
            draft,
            problem,
        })
    }
}

pub enum BoardIo {
    Read(PathBuf),
    Publish { base: Arc<Revision>, draft: Draft },
}

impl Task for BoardIo {
    type Output = Opened;
    type JsValue = OfficeBoardRevision;

    fn compute(&mut self) -> napi::Result<Self::Output> {
        match self {
            Self::Read(path) => Revision::load(path),
            Self::Publish { base, draft } => base.publish(draft).map(|revision| Opened {
                revision,
                view: None,
            }),
        }
        .map_err(|error| napi::Error::from_reason(error.code()))
    }

    fn resolve(&mut self, _env: Env, opened: Self::Output) -> napi::Result<Self::JsValue> {
        Ok(OfficeBoardRevision {
            version: Arc::new(opened.revision),
            view: opened.view,
        })
    }
}
