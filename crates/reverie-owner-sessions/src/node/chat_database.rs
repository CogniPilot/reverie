//! Node transport for the native chat database. These requests carry values, never SQL.
use super::chat_archive::OfficeChatArchive;
use napi::{
    Env, Status, Task,
    bindgen_prelude::{AsyncTask, Buffer},
};
use napi_derive::napi;
use reverie_store::chat_archive::{Archive, Week};
use reverie_store::chat_database::{
    self, Cursor, Journal, NoticeBudget, Retirement, SearchCursor, Store, WindowInput,
    WindowMessage, WindowRoom,
};
use reverie_store::chat_history::Source;
use serde::{Deserialize, Serialize};
use std::{fmt::Display, path::Path, sync::Arc};

#[napi(object)]
pub struct OfficeChatWindow {
    pub live: Vec<String>,
    pub limit: u32,
    pub selected: Vec<OfficeChatWindowRoom>,
}

#[napi(object)]
pub struct OfficeChatWindowRoom {
    pub id: String,
    pub data: String,
    pub week: Option<String>,
    pub message_ids: Vec<String>,
    pub visible_ids: Option<Vec<String>>,
    /// Exact JSON.stringify records separated by LF, which cannot occur unescaped in a record.
    pub message_rows: Buffer,
}

#[napi(object)]
pub struct OfficeRoomRetirement {
    pub file: String,
    pub expected: Option<String>,
    pub wire: String,
}

impl OfficeChatWindow {
    fn view(&self) -> napi::Result<WindowInput<'_>> {
        Ok(WindowInput {
            live: &self.live,
            limit: self.limit as usize,
            selected: self
                .selected
                .iter()
                .map(OfficeChatWindowRoom::view)
                .collect::<napi::Result<_>>()?,
        })
    }
}

impl OfficeChatWindowRoom {
    fn view(&self) -> napi::Result<WindowRoom<'_>> {
        let text = std::str::from_utf8(&self.message_rows).map_err(native_error)?;
        let mut rows = text.split_terminator('\n');
        let messages = self
            .message_ids
            .iter()
            .map(|id| {
                let data = rows.next().ok_or_else(|| {
                    native_error("Chat window has fewer records than message IDs")
                })?;
                Ok(WindowMessage { id, data })
            })
            .collect::<napi::Result<_>>()?;
        if rows.next().is_some() {
            return Err(native_error(
                "Chat window has more records than message IDs",
            ));
        }
        Ok(WindowRoom {
            id: &self.id,
            data: &self.data,
            week: self.week.as_deref(),
            messages,
            visible: self.visible_ids.as_deref(),
        })
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
enum Request {
    Source,
    Current,
    Message {
        room: String,
        id: String,
    },
    Load {
        limit: u32,
    },
    Rooms,
    Committed,
    Contents,
    Counts,
    JournalMode,
    Search {
        rooms: Vec<String>,
        query: String,
        before: Option<SearchCursor>,
    },
    Window {
        room: String,
        id: String,
        older: u32,
        newer: u32,
        include: bool,
    },
    Notices {
        room: String,
        budget: NoticeBudget,
        before: Option<Cursor>,
    },
}

#[napi]
pub struct OfficeChatDatabase {
    store: Option<Store>,
}

#[napi]
impl OfficeChatDatabase {
    #[napi(factory)]
    pub fn open(file: String) -> napi::Result<Self> {
        let store = Store::open(Path::new(&file)).map_err(store_error)?;
        Ok(Self { store: Some(store) })
    }

    #[napi]
    pub fn dispatch(&mut self, request: String) -> napi::Result<String> {
        let request = serde_json::from_str(&request).map_err(native_error)?;
        dispatch(self.store_mut()?, request)
    }

    #[napi]
    pub fn close(&mut self) {
        self.store = None;
    }

    #[napi]
    pub fn sync_window(&mut self, window: OfficeChatWindow) -> napi::Result<String> {
        reply(self.store_mut()?.sync_window(window.view()?, None))
    }

    #[napi]
    pub fn commit_journaled(
        &mut self,
        archive: &OfficeChatArchive,
        window: OfficeChatWindow,
        at: f64,
        default_week: String,
        retirement: Option<OfficeRoomRetirement>,
    ) -> napi::Result<String> {
        let journal = Journal {
            archive: archive.selected(),
            at,
            default_week,
        };
        let store = self.store_mut()?;
        let input = window.view()?;
        if let Some(retirement) = retirement {
            return reply(store.commit_room_retirement(
                input,
                journal,
                Retirement {
                    file: Path::new(&retirement.file),
                    expected: retirement.expected.as_deref(),
                    wire: &retirement.wire,
                },
            ));
        }
        reply(store.sync_window(input, Some(journal)))
    }

    #[napi]
    pub fn recover_room_retirement(
        &mut self,
        archive: &OfficeChatArchive,
        file: String,
        at: f64,
        default_week: String,
    ) -> napi::Result<Option<String>> {
        let journal = Journal {
            archive: archive.selected(),
            at,
            default_week,
        };
        self.store_mut()?
            .recover_room_retirement(Path::new(&file), journal)
            .map_err(store_error)
    }

    #[napi]
    pub fn recover_journal(
        &self,
        archive: &OfficeChatArchive,
        week: String,
        at: f64,
    ) -> napi::Result<AsyncTask<Maintenance>> {
        let store = self
            .store
            .as_ref()
            .ok_or_else(|| native_error("Chat database is closed"))?;
        Ok(AsyncTask::new(Maintenance::RecoverJournal {
            source: store.history_source().clone(),
            archive: archive.selected().clone(),
            week: Week::parse(&week).map_err(native_error)?,
            at,
        }))
    }
}

impl OfficeChatDatabase {
    fn store_mut(&mut self) -> napi::Result<&mut Store> {
        self.store
            .as_mut()
            .ok_or_else(|| native_error("Chat database is closed"))
    }
}

fn dispatch(store: &mut Store, request: Request) -> napi::Result<String> {
    match request {
        Request::Source => {
            let source = store.history_source();
            encode(&serde_json::json!({
                "path": source.path,
                "device": source.device.to_string(),
                "inode": source.inode.to_string()
            }))
        }
        Request::Current => encode(&store.history_current()),
        Request::Message { room, id } => reply(store.message(&room, &id)),
        Request::Load { limit } => reply(store.load_window(limit)),
        Request::Rooms => reply(store.rooms(None)),
        Request::Committed => encode(&store.committed_window()),
        Request::Contents => reply(store.contents()),
        Request::Counts => reply(store.counts()),
        Request::JournalMode => reply(store.journal_mode()),
        Request::Search {
            rooms,
            query,
            before,
        } => reply(store.search(&rooms, &query, before)),
        Request::Window {
            room,
            id,
            older,
            newer,
            include,
        } => reply(store.history_window(&room, &id, older, newer, include)),
        Request::Notices {
            room,
            budget,
            before,
        } => reply(store.notice_history(&room, budget, before)),
    }
}

fn reply<T: Serialize>(operation: Result<T, chat_database::Error>) -> napi::Result<String> {
    encode(&operation.map_err(store_error)?)
}

fn encode(value: &impl Serialize) -> napi::Result<String> {
    serde_json::to_string(value).map_err(native_error)
}

fn native_error(error: impl Display) -> napi::Error {
    napi::Error::from_reason(error.to_string())
}

fn store_error(error: chat_database::Error) -> napi::Error {
    if matches!(error, chat_database::Error::Refused(_)) {
        napi::Error::new(Status::InvalidArg, error.to_string())
    } else {
        native_error(error)
    }
}

#[napi]
pub fn office_chat_database_check(file: String) -> AsyncTask<Maintenance> {
    AsyncTask::new(Maintenance::Check { file })
}

#[napi]
pub fn office_chat_database_backup(source: String, destination: String) -> AsyncTask<Maintenance> {
    AsyncTask::new(Maintenance::Backup {
        source,
        destination,
    })
}

#[napi]
pub fn office_chat_database_import(
    json: String,
    archive: String,
    destination: String,
) -> napi::Result<String> {
    reply(chat_database::import_legacy(
        Path::new(&json),
        Path::new(&archive),
        Path::new(&destination),
    ))
}

#[napi]
pub fn office_chat_database_rebuild(archive: String, destination: String) -> napi::Result<String> {
    reply(chat_database::rebuild_from_archive(
        Path::new(&archive),
        Path::new(&destination),
    ))
}

#[napi]
pub fn office_chat_journal_audit(
    directory: String,
    plain_only: bool,
    standing_only: bool,
) -> napi::Result<String> {
    reverie_store::chat_journal::audit_json(Path::new(&directory), plain_only, standing_only)
        .map_err(store_error)
}

pub enum Maintenance {
    Check {
        file: String,
    },
    Backup {
        source: String,
        destination: String,
    },
    RecoverJournal {
        source: Source,
        archive: Arc<Archive>,
        week: Week,
        at: f64,
    },
}

impl Task for Maintenance {
    type Output = String;
    type JsValue = String;

    fn compute(&mut self) -> napi::Result<Self::Output> {
        match self {
            Self::Check { file } => reply(chat_database::check_file(Path::new(file))),
            Self::Backup {
                source,
                destination,
            } => reply(chat_database::backup(
                Path::new(source),
                Path::new(destination),
            )),
            Self::RecoverJournal {
                source,
                archive,
                week,
                at,
            } => reply(chat_database::recover_archive(source, archive, week, *at)),
        }
    }

    fn resolve(&mut self, _env: Env, reply: Self::Output) -> napi::Result<Self::JsValue> {
        Ok(reply)
    }
}
