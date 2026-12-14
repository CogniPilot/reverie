//! Node transport for the native rooms' durable cursor maps.
use napi::bindgen_prelude::AsyncTask;
use napi::{Env, Error, Result, Task};
use napi_derive::napi;
use reverie_store::chat_cursors::{BoardPosition, CursorFile, Cursors, Mark, SeenRow};
use std::{path::Path, sync::Arc};

#[napi(object)]
pub struct OfficeCursorMark {
    pub message_id: String,
    pub at: f64,
}

impl From<Mark> for OfficeCursorMark {
    fn from(mark: Mark) -> Self {
        Self {
            message_id: mark.message_id,
            at: mark.at,
        }
    }
}

impl From<OfficeCursorMark> for Mark {
    fn from(mark: OfficeCursorMark) -> Self {
        Self {
            message_id: mark.message_id,
            at: mark.at,
        }
    }
}

#[napi(object)]
pub struct OfficeSeenRow {
    pub id: String,
    pub at: f64,
}

#[napi(object)]
pub struct OfficeBoardPosition {
    pub at: f64,
    pub versions: Vec<String>,
}

impl From<BoardPosition> for OfficeBoardPosition {
    fn from(board: BoardPosition) -> Self {
        Self {
            at: board.at,
            versions: board.versions,
        }
    }
}

#[napi]
pub struct OfficeChatCursors {
    cursors: Arc<Cursors>,
}

#[napi]
impl OfficeChatCursors {
    #[napi(constructor)]
    pub fn new(file: Option<String>, digest: Option<bool>) -> Result<Self> {
        let kind = if digest == Some(true) {
            CursorFile::Digest
        } else {
            CursorFile::Seen
        };
        let root = if let Some(file) = &file {
            let file = Path::new(file);
            if !file.is_absolute() || CursorFile::for_path(file) != Some(kind) {
                return Err(Error::from_reason("Invalid cursor filename"));
            }
            file.parent().map(Path::to_path_buf)
        } else {
            None
        };
        Ok(Self {
            cursors: Arc::new(Cursors::new(kind, root)),
        })
    }

    #[napi]
    pub fn load(&self) -> AsyncTask<CursorIo> {
        AsyncTask::new(CursorIo {
            store: Arc::clone(&self.cursors),
            load: true,
        })
    }

    #[napi]
    pub fn flush(&self) -> AsyncTask<CursorIo> {
        AsyncTask::new(CursorIo {
            store: Arc::clone(&self.cursors),
            load: false,
        })
    }

    #[napi]
    pub fn get(&self, session: String, room: String) -> Option<OfficeCursorMark> {
        self.cursors.get(&session, &room).map(Into::into)
    }

    #[napi]
    pub fn board(&self, session: String) -> Option<OfficeBoardPosition> {
        self.cursors.board(&session).map(Into::into)
    }

    #[napi]
    pub fn seen(
        &self,
        session: String,
        room: String,
        timeline: Vec<OfficeSeenRow>,
        received: Vec<String>,
    ) -> bool {
        let rows: Vec<_> = timeline
            .into_iter()
            .map(|row| SeenRow {
                id: row.id,
                at: row.at,
            })
            .collect();
        self.cursors.seen(&session, &room, &rows, &received)
    }

    #[napi]
    pub fn digest_room(
        &self,
        session: String,
        room: String,
        mark: OfficeCursorMark,
        tied_after: Option<String>,
    ) -> bool {
        self.cursors
            .digest_room(&session, &room, mark.into(), tied_after.as_deref())
    }

    #[napi]
    pub fn digest_board(&self, session: String, at: f64, versions: Vec<String>) -> bool {
        self.cursors.digest_board(&session, at, &versions)
    }

    #[napi]
    pub fn forget(&self, session: Option<String>, room: Option<String>) {
        self.cursors.forget(session.as_deref(), room.as_deref());
    }
}

pub struct CursorIo {
    store: Arc<Cursors>,
    load: bool,
}

impl Task for CursorIo {
    type Output = ();
    type JsValue = ();

    fn compute(&mut self) -> Result<()> {
        if self.load {
            self.store.load()
        } else {
            self.store.flush()
        }
        Ok(())
    }

    fn resolve(&mut self, _: Env, (): ()) -> Result<()> {
        Ok(())
    }
}
