//! The current agent and transcript registration share one generation.
use super::{SubagentSources, Text};
use std::collections::HashSet;

const MAX_TRACKED_AGENTS: usize = 500;
const COMPLETED_AGE_MS: f64 = 3_600_000.0;
const IDLE_AGE_MS: f64 = 4.0 * COMPLETED_AGE_MS;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AgentStatus {
    Active,
    Idle,
    Completed,
}

#[derive(Clone)]
pub struct AgentRegistration {
    pub agent_id: Text,
    pub session_id: Text,
    pub project_hash: Text,
    pub file_path: Text,
    pub started_at: Text,
    pub last_activity_at: f64,
    pub file_size: f64,
    pub description: Option<Text>,
    pub metadata: bool,
}

#[derive(Clone)]
pub struct AgentRow {
    pub info: AgentRegistration,
    pub generation: u32,
    pub status: AgentStatus,
    pub entry_count: u32,
    pub tool_call_count: u32,
    pub model: Option<Text>,
    pub input_tokens: Option<f64>,
    pub output_tokens: Option<f64>,
    pub pid: Option<u32>,
    pub(super) census: Option<std::sync::Weak<()>>,
}

pub struct RegisteredAgent {
    pub row: AgentRow,
    pub updated: bool,
    pub retired: Vec<AgentRow>,
}

impl AgentRow {
    pub fn active(&self) -> bool {
        self.status != AgentStatus::Completed
    }

    pub fn observe_file(&mut self, now: f64, bytes: f64) {
        self.census = None;
        self.info.last_activity_at = now;
        self.info.file_size = bytes;
        self.status = AgentStatus::Active;
    }

    pub fn idle(&mut self) {
        if self.status == AgentStatus::Active {
            self.status = AgentStatus::Idle;
        }
    }

    pub fn observe_model(&mut self, model: Text) -> bool {
        if self.model.is_some() || model.is_empty() {
            return false;
        }
        self.model = Some(model);
        true
    }

    pub fn model_short(&self) -> Option<&'static str> {
        let model = String::from_utf16_lossy(self.model.as_deref()?).to_lowercase();
        ["haiku", "sonnet", "opus"]
            .into_iter()
            .find(|name| model.contains(name))
    }

    pub fn observe_usage(&mut self, input: Option<f64>, output: Option<f64>) {
        add_tokens(&mut self.input_tokens, input);
        add_tokens(&mut self.output_tokens, output);
    }

    pub fn count_entry(&mut self) {
        self.census = None;
        self.entry_count = self.entry_count.saturating_add(1);
    }

    pub fn count_tool_call(&mut self) {
        self.tool_call_count = self.tool_call_count.saturating_add(1);
    }

    fn stale(&self, now: f64) -> bool {
        let age = now - self.info.last_activity_at;
        match self.status {
            AgentStatus::Active => false,
            AgentStatus::Idle => age > IDLE_AGE_MS,
            AgentStatus::Completed => age > COMPLETED_AGE_MS,
        }
    }
}

fn add_tokens(total: &mut Option<f64>, amount: Option<f64>) {
    if let Some(amount) = amount.filter(|value| !value.is_nan() && *value != 0.0) {
        *total = Some(total.unwrap_or_default() + amount);
    }
}

impl SubagentSources {
    pub fn agents(&self) -> impl Iterator<Item = &AgentRow> {
        self.agents.values()
    }

    pub fn agent(&self, agent: &[u16]) -> Option<&AgentRow> {
        self.agents.get(agent)
    }

    pub fn agent_current_mut(&mut self, agent: &[u16], generation: u32) -> Option<&mut AgentRow> {
        self.agents
            .get_mut(agent)
            .filter(|row| row.generation == generation)
    }

    pub fn register_agent(&mut self, info: AgentRegistration) -> Option<RegisteredAgent> {
        if info
            .description
            .as_deref()
            .is_some_and(super::description::internal)
        {
            return None;
        }
        let previous = self.agents.get(&info.agent_id);
        if info.metadata && previous.is_some() {
            return None;
        }
        let updated = previous.is_some_and(|row| row.info.metadata);
        let evict = if previous.is_none() && self.agents.len() >= MAX_TRACKED_AGENTS {
            self.inactive_agents()
                .min_by(|left, right| compare_activity(left, right))
                .map(|row| row.info.agent_id.clone())
        } else {
            None
        };
        let generation = self.register(
            info.file_path.clone(),
            info.agent_id.clone(),
            info.session_id.clone(),
        )?;
        let mut retired = Vec::new();
        if let Some(row) = evict.and_then(|id| self.remove_agent_row(&id)) {
            retired.push(row);
        }
        let row = AgentRow {
            info,
            generation,
            status: AgentStatus::Active,
            entry_count: 0,
            tool_call_count: 0,
            model: None,
            input_tokens: None,
            output_tokens: None,
            pid: None,
            census: None,
        };
        if let Some(previous) = self.agents.insert(row.info.agent_id.clone(), row.clone()) {
            self.remove(&previous.info.file_path);
            retired.push(previous);
        }
        Some(RegisteredAgent {
            row,
            updated,
            retired,
        })
    }

    fn inactive_agents(&self) -> impl Iterator<Item = &AgentRow> {
        self.agents
            .values()
            .filter(|row| row.status != AgentStatus::Active)
    }

    pub fn remove_agent(&mut self, agent: &[u16], generation: u32) -> Option<AgentRow> {
        if self.agent(agent)?.generation != generation {
            return None;
        }
        self.remove_agent_row(agent)
    }

    fn remove_agent_row(&mut self, agent: &[u16]) -> Option<AgentRow> {
        let removed = self.agents.shift_remove(agent)?;
        self.remove(&removed.info.file_path);
        Some(removed)
    }

    pub fn prune_agents(&mut self, now: f64) -> Vec<AgentRow> {
        let stale: Vec<_> = self
            .agents
            .values()
            .filter(|row| row.stale(now))
            .map(|row| row.info.agent_id.clone())
            .collect();
        let excess = (self.agents.len() - stale.len()).saturating_sub(MAX_TRACKED_AGENTS);
        let evicted = self.excess_inactive(&stale, excess);
        self.expire_tool_calls(now);
        stale
            .into_iter()
            .chain(evicted)
            .filter_map(|id| self.remove_agent_row(&id))
            .collect()
    }

    fn excess_inactive(&self, stale: &[Text], excess: usize) -> Vec<Text> {
        if excess == 0 {
            return Vec::new();
        }
        let stale_ids: HashSet<_> = stale.iter().collect();
        let mut rows: Vec<_> = self
            .inactive_agents()
            .filter(|row| !stale_ids.contains(&row.info.agent_id))
            .collect();
        rows.sort_by(|left, right| compare_activity(left, right));
        rows.into_iter()
            .take(excess)
            .map(|row| row.info.agent_id.clone())
            .collect()
    }

    pub(super) fn complete_agent(&mut self, agent: &[u16], generation: u32) -> Option<AgentRow> {
        // A concurrent liveness scan cannot settle a pending process stop.
        if self.stopping(&self.agent(agent)?.info.session_id) {
            return None;
        }
        let row = self.agent_current_mut(agent, generation)?;
        if !row.active() {
            return None;
        }
        row.pid = None;
        row.status = AgentStatus::Completed;
        let completed = row.clone();
        self.clear_tool_calls(&completed.info.file_path, generation);
        Some(completed)
    }
}

fn compare_activity(left: &AgentRow, right: &AgentRow) -> std::cmp::Ordering {
    left.info
        .last_activity_at
        .total_cmp(&right.info.last_activity_at)
}

#[cfg(test)]
mod tests;
