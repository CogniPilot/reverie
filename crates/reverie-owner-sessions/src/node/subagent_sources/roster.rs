//! Node projections of the live subagent roster.
use super::OfficeSubagentSources;
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::subagent_sources::{AgentRegistration, AgentRow, AgentStatus};

#[napi(object)]
pub struct OfficeAgentRegistration {
    pub agent_id: Utf16String,
    pub session_id: Utf16String,
    pub project_hash: Utf16String,
    pub file_path: Utf16String,
    pub started_at: Utf16String,
    pub last_activity_at: f64,
    pub file_size: f64,
    pub description: Option<Utf16String>,
    pub metadata: bool,
}

#[napi(string_enum = "lowercase")]
pub enum OfficeAgentStatus {
    Active,
    Idle,
    Completed,
}

#[napi(object, object_from_js = false)]
pub struct OfficeAgentRow {
    pub generation: u32,
    pub agent_id: Utf16String,
    pub session_id: Utf16String,
    pub project_hash: Utf16String,
    pub file_path: Utf16String,
    pub started_at: Utf16String,
    pub last_activity_at: f64,
    pub status: OfficeAgentStatus,
    pub tool_call_count: u32,
    pub entry_count: u32,
    pub file_size: f64,
    pub description: Option<Utf16String>,
    pub model: Option<Utf16String>,
    pub model_short: Option<String>,
    pub total_input_tokens: Option<f64>,
    pub total_output_tokens: Option<f64>,
    pub pid: Option<u32>,
}

impl From<&AgentRow> for OfficeAgentRow {
    fn from(row: &AgentRow) -> Self {
        let info = &row.info;
        Self {
            generation: row.generation,
            agent_id: info.agent_id.clone().into(),
            session_id: info.session_id.clone().into(),
            project_hash: info.project_hash.clone().into(),
            file_path: info.file_path.clone().into(),
            started_at: info.started_at.clone().into(),
            last_activity_at: info.last_activity_at,
            status: match row.status {
                AgentStatus::Active => OfficeAgentStatus::Active,
                AgentStatus::Idle => OfficeAgentStatus::Idle,
                AgentStatus::Completed => OfficeAgentStatus::Completed,
            },
            tool_call_count: row.tool_call_count,
            entry_count: row.entry_count,
            file_size: info.file_size,
            description: info.description.clone().map(Into::into),
            model: row.model.clone().map(Into::into),
            model_short: row.model_short().map(str::to_owned),
            total_input_tokens: row.input_tokens,
            total_output_tokens: row.output_tokens,
            pid: row.pid,
        }
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeRegisteredAgent {
    pub row: OfficeAgentRow,
    pub updated: bool,
    pub retired: Vec<OfficeAgentRow>,
}

#[napi]
impl OfficeSubagentSources {
    #[napi(getter)]
    pub fn agent_count(&self) -> u32 {
        self.0.agents().count().try_into().unwrap_or(u32::MAX)
    }

    #[napi]
    pub fn agents(&self) -> Vec<OfficeAgentRow> {
        self.0.agents().map(Into::into).collect()
    }

    #[napi]
    pub fn agent(&self, id: Utf16String) -> Option<OfficeAgentRow> {
        self.0.agent(&id).map(Into::into)
    }

    #[napi]
    pub fn register_agent(
        &mut self,
        request: OfficeAgentRegistration,
    ) -> Option<OfficeRegisteredAgent> {
        let registered = self.0.register_agent(AgentRegistration {
            agent_id: request.agent_id.to_vec(),
            session_id: request.session_id.to_vec(),
            project_hash: request.project_hash.to_vec(),
            file_path: request.file_path.to_vec(),
            started_at: request.started_at.to_vec(),
            last_activity_at: request.last_activity_at,
            file_size: request.file_size,
            description: request.description.map(|description| description.to_vec()),
            metadata: request.metadata,
        })?;
        Some(OfficeRegisteredAgent {
            row: (&registered.row).into(),
            updated: registered.updated,
            retired: registered.retired.iter().map(Into::into).collect(),
        })
    }

    #[napi]
    pub fn remove_agent(&mut self, id: Utf16String, generation: u32) -> Option<OfficeAgentRow> {
        self.0
            .remove_agent(&id, generation)
            .as_ref()
            .map(Into::into)
    }

    #[napi]
    pub fn prune_agents(&mut self, now: f64) -> Vec<OfficeAgentRow> {
        self.0.prune_agents(now).iter().map(Into::into).collect()
    }

    #[napi]
    pub fn agent_active(&self, id: Utf16String, generation: u32) -> bool {
        self.0
            .agent(&id)
            .is_some_and(|row| row.generation == generation && row.active())
    }

    #[napi]
    pub fn complete_agent(&mut self, id: Utf16String, generation: u32) -> Option<OfficeAgentRow> {
        self.0
            .complete_agent(&id, generation)
            .as_ref()
            .map(Into::into)
    }

    #[napi]
    pub fn observe_agent_pid(&mut self, id: Utf16String, generation: u32, pid: u32) {
        if let Some(row) = self
            .0
            .agent_current_mut(&id, generation)
            .filter(|row| row.active())
        {
            row.pid = Some(pid);
        }
    }

    #[napi]
    pub fn observe_agent_file(
        &mut self,
        id: Utf16String,
        generation: u32,
        now: f64,
        size: f64,
    ) -> Option<OfficeAgentRow> {
        let row = self.0.agent_current_mut(&id, generation)?;
        row.observe_file(now, size);
        Some((&*row).into())
    }

    #[napi]
    pub fn idle_agent(&mut self, id: Utf16String, generation: u32) {
        if let Some(row) = self.0.agent_current_mut(&id, generation) {
            row.idle();
        }
    }

    #[napi]
    pub fn describe_agent(
        &mut self,
        id: Utf16String,
        generation: u32,
        description: Utf16String,
    ) -> Option<OfficeAgentRow> {
        let row = self.0.agent_current_mut(&id, generation)?;
        row.info.description = Some(description.to_vec());
        Some((&*row).into())
    }

    #[napi]
    pub fn observe_agent_model(
        &mut self,
        id: Utf16String,
        generation: u32,
        model: Utf16String,
    ) -> Option<OfficeAgentRow> {
        let row = self.0.agent_current_mut(&id, generation)?;
        row.observe_model(model.to_vec()).then(|| (&*row).into())
    }

    #[napi]
    pub fn observe_agent_usage(
        &mut self,
        id: Utf16String,
        generation: u32,
        input: Option<f64>,
        output: Option<f64>,
    ) {
        if let Some(row) = self.0.agent_current_mut(&id, generation) {
            row.observe_usage(input, output);
        }
    }

    #[napi]
    pub fn count_agent_entry(&mut self, id: Utf16String, generation: u32) {
        if let Some(row) = self.0.agent_current_mut(&id, generation) {
            row.count_entry();
        }
    }

    #[napi]
    pub fn count_agent_tool_call(&mut self, id: Utf16String, generation: u32) {
        if let Some(row) = self.0.agent_current_mut(&id, generation) {
            row.count_tool_call();
        }
    }
}
