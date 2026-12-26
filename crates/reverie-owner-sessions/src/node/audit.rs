//! Keep filesystem effects off the Node event loop.
use napi::{Env, Task, bindgen_prelude::AsyncTask};
use napi_derive::napi;
use reverie_store::{chat_audit, office_sessions::lifecycle_audit, owner_account};
use std::path::PathBuf;

pub enum AuditTask {
    Append {
        file: PathBuf,
        record: String,
    },
    Mutate {
        file: PathBuf,
        request: String,
    },
    Owner {
        file: PathBuf,
        request: String,
    },
    LifecycleAppend {
        file: PathBuf,
        record: String,
    },
    LifecycleQuery {
        file: PathBuf,
        filter: lifecycle_audit::Query,
    },
    LifecycleTrim {
        file: PathBuf,
    },
}

impl Task for AuditTask {
    type Output = String;
    type JsValue = String;

    fn compute(&mut self) -> napi::Result<String> {
        match self {
            Self::Append { file, record } => chat_audit::append(file, record)
                .map(|()| String::new())
                .map_err(|error| error.to_string()),
            Self::Mutate { file, request } => {
                chat_audit::mutate(file, request).map_err(|error| error.to_string())
            }
            Self::Owner { file, request } => owner_account::audit::append_request(file, request)
                .map(|()| String::new())
                .map_err(|error| error.to_string()),
            Self::LifecycleAppend { file, record } => lifecycle_audit::append(file, record)
                .map(|()| String::new())
                .map_err(|error| error.to_string()),
            Self::LifecycleQuery { file, filter } => {
                lifecycle_audit::query(file, filter).map_err(|error| error.to_string())
            }
            Self::LifecycleTrim { file } => lifecycle_audit::trim(file)
                .map(|()| String::new())
                .map_err(|error| error.to_string()),
        }
        .map_err(napi::Error::from_reason)
    }

    fn resolve(&mut self, _env: Env, result: String) -> napi::Result<String> {
        Ok(result)
    }
}

#[napi]
pub fn office_chat_append_audit(file: String, record: String) -> AsyncTask<AuditTask> {
    AsyncTask::new(AuditTask::Append {
        file: file.into(),
        record,
    })
}

#[napi]
pub fn office_chat_mutate_message(file: String, request: String) -> AsyncTask<AuditTask> {
    AsyncTask::new(AuditTask::Mutate {
        file: file.into(),
        request,
    })
}

#[napi]
pub fn office_owner_append_audit(file: String, request: String) -> AsyncTask<AuditTask> {
    AsyncTask::new(AuditTask::Owner {
        file: file.into(),
        request,
    })
}

#[napi(object)]
pub struct LifecycleAuditQuery {
    pub session_id: Option<String>,
    pub event: Option<String>,
    pub since: Option<f64>,
    pub limit: Option<f64>,
}

#[napi]
pub fn office_lifecycle_append(file: String, record: String) -> AsyncTask<AuditTask> {
    AsyncTask::new(AuditTask::LifecycleAppend {
        file: file.into(),
        record,
    })
}

#[napi]
pub fn office_lifecycle_query(file: String, query: LifecycleAuditQuery) -> AsyncTask<AuditTask> {
    AsyncTask::new(AuditTask::LifecycleQuery {
        file: file.into(),
        filter: lifecycle_audit::Query {
            session_id: query.session_id,
            event: query.event,
            since: query.since,
            limit: query.limit,
        },
    })
}

#[napi]
pub fn office_lifecycle_trim(file: String) -> AsyncTask<AuditTask> {
    AsyncTask::new(AuditTask::LifecycleTrim { file: file.into() })
}
