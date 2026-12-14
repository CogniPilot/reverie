//! Existing-schema persistence. Filesystem custody is not owner authorization.
//!
//! These stores create no endpoint, native effect permit, or alternate backend.
//! The installing application supplies an existing private directory, and its
//! admission/authorization checks remain outside this crate.

mod audit_line;
pub mod board;
pub mod chat_archive;
pub mod chat_audit;
pub mod chat_cursors;
pub mod chat_database;
pub mod chat_history;
pub mod chat_images;
pub mod chat_journal;
pub mod chat_pending_delivery;
pub mod cycle_plan;
pub mod employee_journal;
mod error;
pub mod memory;
pub mod operations;
pub mod owner_account;
pub mod plan_usage_history;
mod private_document;
mod private_fs;
pub mod profiles;
pub mod recovery_ledger;
pub mod storage_identity;
pub mod subscription_profiles;
mod transaction;
pub mod worker_key;
pub mod worker_storage;

pub use error::{StoreError, StoreFault};

#[cfg(test)]
mod faults;
#[cfg(test)]
mod tests;

pub mod command_failures;
