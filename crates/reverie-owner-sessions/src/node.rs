//! Synchronous Node-API adapter for the Rust session registry.
use crate::Sessions;

/// Queue only owned work. Returning an AsyncTask from an instance method
/// keeps its native receiver borrowed until completion, preventing the Office
/// from revoking a selection or handling an unrelated session in the meantime.
fn queue_owned<T: napi::Task + 'static>(
    env: &napi::Env,
    task: T,
) -> napi::Result<napi::bindgen_prelude::PromiseRaw<'_, T::JsValue>> {
    Ok(env.spawn(task)?.promise_object())
}

pub mod approval_evidence;
pub mod approval_inbox;
pub mod assignment_goal;
pub mod audit;
pub mod background_tasks;
pub mod bash_observer;
pub mod boxed_provider;
pub mod boxed_runtime;
pub mod boxed_worker_fingerprint;
pub mod browser_terminal;
pub mod capacity_retry;
pub mod chat_archive;
pub mod chat_briefing;
pub mod chat_cursors;
pub mod chat_database;
pub mod chat_delivery;
pub mod chat_notice;
pub mod chat_pending_delivery;
pub mod chat_read;
pub mod chat_registry;
pub mod chat_window;
pub mod cli_launch;
pub mod cli_registry;
#[cfg(target_os = "linux")]
pub mod console_pty;
mod deadline;
pub use deadline::OfficePaneDeadline;
pub mod docker_identity_helper;
pub mod employee;
pub mod employee_recovery;
pub mod experts;
pub mod input_identity;
pub mod input_receipts;
pub mod journal;
pub mod limit_resume;
pub mod live_sessions;
pub mod main_state;
pub mod mux_publication;
pub mod office;
pub mod office_docker_command;
pub mod office_docker_create;
pub mod office_docker_logs;
pub mod office_storage_holder;
pub mod owner_stops;
pub mod pane_turn;
pub mod phone_modes;
pub mod plan_account;
pub mod plan_approval;
pub mod plan_candidate_release;
pub mod plan_cost;
pub mod plan_fallback;
pub mod plan_history;
pub mod plan_install_receipt;
pub mod plan_move;
pub mod plan_move_abandonment;
pub mod plan_move_activity;
pub mod plan_move_company;
pub mod plan_move_continuation;
pub mod plan_move_dispatch;
pub mod plan_move_execution;
pub mod plan_move_force;
pub mod plan_move_handoffs;
pub mod plan_move_intent;
pub mod plan_move_publication;
pub mod plan_move_recipe;
pub mod plan_move_requester;
pub mod plan_move_reservation;
pub mod plan_move_view;
pub mod plan_request;
pub mod plan_resource_attempts;
pub mod plan_sign_ins;
pub mod plan_source_observation;
pub mod plan_source_reader;
pub mod plan_source_stop;
pub mod provider_hooks;
pub mod provider_launch;
pub mod provider_preparation;
pub mod provider_recovery;
pub mod reboot_plan;
pub mod reboot_restore;
pub mod recovery_prompt;
pub mod relations;
pub mod run_summaries;
pub mod runtime_flights;
pub mod session_artifacts;
pub mod session_clock;
pub mod session_conversation;
pub mod session_creation;
mod session_effects;
pub mod session_environment;
pub mod session_identity;
pub mod session_order;
pub mod session_output;
pub mod session_read;
pub mod session_response;
pub mod session_restore;
pub mod session_runtime;
pub mod session_settings;
pub mod session_tab;
pub mod session_terminal;
pub mod session_usage;
pub mod session_wait_panes;
pub mod session_waits;
pub mod startup_view_restore;
pub mod subagent_processes;
pub mod subagent_sources;
pub mod tab_layouts;
pub mod terminal_buffer;
pub mod terminal_composer;
pub mod terminal_connections;
pub mod terminal_delivery;
pub mod terminal_input;
pub mod terminal_launch;
pub mod terminal_panes;
pub mod terminal_registry;
pub mod terminal_response;
pub mod terminal_submit;
pub mod token_maintenance;
pub mod unified_sessions;
pub mod usage_history;
pub mod viewer_repairs;
pub mod worker_client;
pub mod worker_credential;
pub mod worker_execution;
pub mod worker_images;
pub mod worker_key;
pub mod worker_recovery_nonce_lock;
pub mod worker_selection;
pub mod worker_source;
pub mod workspace_settings;
use napi_derive::napi;
pub mod board_decisions;
pub mod board_entries;
pub mod board_import;
pub mod board_issues;
pub mod board_notes;
pub mod board_store;
pub mod first_run_scan;
pub mod pane_activity;
pub mod provider_usage;

#[napi]
pub fn office_redact_diagnostic(
    text: napi::bindgen_prelude::Utf16String,
    max_units: u32,
) -> napi::bindgen_prelude::Utf16String {
    reverie_core::diagnostic_text::redact(&text, max_units as usize).into()
}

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
