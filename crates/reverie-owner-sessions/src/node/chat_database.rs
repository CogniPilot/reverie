//! Node transport for the native chat database. These requests carry values, never SQL.
use napi::{Env, Status, Task, bindgen_prelude::AsyncTask};
use napi_derive::napi;
use reverie_store::chat_database::{self, Batch, Cursor, NoticeBudget, SearchCursor, Store};
use serde::{Deserialize, Serialize};
use std::{fmt::Display, path::Path};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
enum Request {
    Source,
    Current,
    Message {
        room: String,
        id: String,
    },
    Rooms {
        limit: Option<u32>,
    },
    Contents,
    Counts,
    JournalMode,
    Receipts {
        ids: Vec<String>,
    },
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
    Commit {
        batch: Batch,
    },
    Seed {
        batch: Batch,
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
        let store = self
            .store
            .as_mut()
            .ok_or_else(|| native_error("Chat database is closed"))?;
        dispatch(store, request)
    }

    #[napi]
    pub fn close(&mut self) {
        self.store = None;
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
        Request::Rooms { limit } => reply(store.rooms(limit)),
        Request::Contents => reply(store.contents()),
        Request::Counts => reply(store.counts()),
        Request::JournalMode => reply(store.journal_mode()),
        Request::Receipts { ids } => reply(store.committed_txns(&ids)),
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
        Request::Commit { batch } => reply(store.commit(&batch)),
        Request::Seed { batch } => reply(store.seed(&batch)),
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

pub enum Maintenance {
    Check { file: String },
    Backup { source: String, destination: String },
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
        }
    }

    fn resolve(&mut self, _env: Env, reply: Self::Output) -> napi::Result<Self::JsValue> {
        Ok(reply)
    }
}
