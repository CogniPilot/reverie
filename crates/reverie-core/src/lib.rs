//! Checked domain values. No wire decoder, process authority or host effects.
pub mod assignment_goal;
pub mod background_tasks;
pub mod bash_observer;
pub mod capacity;
pub mod chat_delivery;
pub mod chat_images;
pub mod chat_interaction;
pub mod chat_message;
pub mod chat_post;
pub mod chat_read;
pub mod chat_room;
pub mod chat_window;
pub mod command_telemetry;
pub mod decimal;
pub mod device_policy;
pub mod diagnostic_text;
pub mod docker_owner_resources;
pub mod docker_pane;
pub mod employee_recovery;
pub mod gpu_access;
pub mod host_scope;
pub mod ids;
pub mod journal_source;
pub mod lease_policy;
pub mod limit_resume;
pub mod live_sessions;
pub mod memory;
pub mod memory_configuration;
pub mod memory_context;
pub mod memory_documents;
pub mod memory_instance;
pub mod mentions;
pub mod office_access;
pub mod office_relay;
pub mod office_sessions;
pub mod operations;
pub mod ops;
pub mod orientation;
pub mod pane_end;
pub mod pane_text;
pub mod pane_turn;
pub mod persona;
pub mod plan_allocations;
pub mod plan_burn;
pub mod plan_fallback;
pub mod plan_limits;
pub mod plan_move;
pub mod plan_pace;
pub mod plan_quota;
pub mod plan_rebalance;
pub mod plan_sampling;
pub mod posix_path;
pub mod posix_text;
pub mod privacy_floor;
pub mod private_access;
pub mod profiles;
pub mod provider_usage;
pub mod python_glob;
pub(crate) mod python_text;
pub use python_text::regex as python_regex;
pub use python_text::split_lines as python_split_lines;
pub use python_text::trim_text as python_trim_text;
pub use python_text::{python_lowercase_character, python_lowercase_string, python_numeric_text};
pub mod provider_hooks;
pub mod provider_launch;
pub mod reboot_plan;
pub mod recovery_prompt;
pub mod resource_projection;
pub mod resources;
pub mod revision;
pub mod rootless;
pub mod runtime_flights;
pub mod sensitive_path;
pub mod session_auto_name;
pub mod session_clock;
pub mod session_environment;
pub mod session_order;
pub mod session_output;
pub mod session_tab;
pub mod session_terminal;
pub mod session_usage;
pub mod session_waits;
pub mod shutdown;
pub mod subagent_sources;
pub mod task_perf;
pub mod terminal_buffer;
pub mod terminal_composer;
pub mod terminal_connections;
pub mod terminal_control;
pub mod terminal_input_receipts;
pub mod terminal_pane;
pub mod terminal_reconcile;
pub mod terminal_registry;
pub mod terminal_response;
pub mod token_maintenance;
pub mod viewer_repairs;
pub mod worker_child;
pub mod worker_laptop;
pub mod worker_launch;
pub mod worker_options;
pub mod worker_schema;
pub mod worker_wire;

pub use python_text::{PythonText, PythonTextError, PythonTextRef};
use std::fmt;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ValueError {
    ContainerId,
    CanonicalUuid,
    NativeUuid,
    NilOperationId,
    CounterRange,
    CpuLimit,
    ResourceLimit,
    GenerationRegression,
    EmployeeBinding,
}

impl ValueError {
    pub fn code(self) -> &'static str {
        match self {
            Self::ContainerId => "CONTAINER_ID",
            Self::CanonicalUuid => "CANONICAL_UUID",
            Self::NativeUuid | Self::NilOperationId => "UUID",
            Self::CounterRange => "VERSION_TYPE",
            Self::CpuLimit | Self::ResourceLimit => "RESOURCE_LIMIT",
            Self::GenerationRegression => "GENERATION_REGRESSION",
            Self::EmployeeBinding => "EMPLOYEE_BINDING",
        }
    }
}

impl fmt::Display for ValueError {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output.write_str(self.code())
    }
}
impl std::error::Error for ValueError {}
