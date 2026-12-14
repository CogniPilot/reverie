//! Synchronous Node-API adapter for the Rust session registry.
use crate::Sessions;
pub mod audit;
pub mod chat_archive;
pub mod chat_cursors;
pub mod chat_database;
pub mod chat_pending_delivery;
pub mod chat_read;
pub mod chat_registry;
pub mod chat_window;
pub mod employee;
pub mod journal;
pub mod office;
pub mod relations;
pub mod worker_credential;
pub mod worker_key;
pub mod worker_selection;
pub mod worker_source;
use napi_derive::napi;
pub mod board_decisions;
pub mod board_issues;
pub mod board_store;

#[napi]
#[derive(Default)]
pub struct OwnerSessions {
    sessions: Sessions,
}

#[napi]
impl OwnerSessions {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn dispatch(&mut self, wire: String) -> napi::Result<String> {
        self.sessions
            .dispatch(&wire)
            .map_err(|error| napi::Error::from_reason(error.to_string()))
    }
}
