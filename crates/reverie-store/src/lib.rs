//! Existing-schema persistence. Filesystem custody is not owner authorization.
//!
//! These stores create no endpoint, native effect permit, or alternate backend.
//! The installing application supplies an existing private directory, and its
//! admission/authorization checks remain outside this crate.

pub mod assignment_goals;
mod audit_line;
pub mod board;
pub mod boxed_recovery;
pub mod boxed_runtime;
pub mod boxed_worker;
pub mod chat_archive;
pub mod chat_audit;
pub mod chat_cursors;
pub mod chat_database;
pub mod chat_files;
pub mod chat_history;
pub mod chat_hook_queue;
pub mod chat_images;
pub mod chat_journal;
pub mod chat_notice;
pub mod chat_pending_delivery;
pub mod chat_retired;
pub mod cli_registry;
mod company_file;
pub mod cycle_plan;
pub mod docker_owner_decisions;
pub mod employee_journal;
mod error;
pub mod experts;
pub mod hook_secret;
pub mod laptop_image_history;
pub mod local_shell;
pub mod main_state;
pub mod memory;
pub mod mux_metadata;
pub mod office_sessions;
pub mod office_settings;
pub mod operations;
pub mod owner_account;
pub mod owner_stop;
pub mod phone_modes;
pub mod plan_account;
pub mod plan_allocations;
pub mod plan_cost;
pub mod plan_fallback;
pub mod plan_move_handoffs;
pub mod plan_move_journal;
pub mod plan_move_journal_lock;
pub mod plan_recovery_receipts;
pub mod plan_requests;
pub mod plan_resource_attempts;
pub mod plan_sign_ins;
pub mod plan_usage_history;
mod private_document;
mod private_fs;
pub mod profiles;
pub mod recovery_ledger;
pub mod storage_identity;
pub mod subscription_profiles;
pub mod terminal_holds;
pub mod terminal_receipts;
mod transaction;
mod uuid_wire;
pub mod worker_key;
pub mod worker_recovery_nonce_lock;
pub mod worker_storage;

pub use error::{StoreError, StoreFault};

#[cfg(test)]
mod faults;
#[cfg(test)]
mod tests;

pub mod command_failures;
