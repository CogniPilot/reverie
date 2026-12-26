use super::Admission;
use crate::{session_terminal::context::CompactionReport, session_waits::Signal};

#[derive(Clone, Copy)]
pub enum Prompt {
    Permission,
    Question,
    Idle,
}

impl Prompt {
    pub fn label(self) -> &'static str {
        match self {
            Self::Permission => "permission",
            Self::Question => "question",
            Self::Idle => "idle",
        }
    }
}

#[derive(Default)]
pub struct Effects {
    pub signal: Option<Signal>,
    pub prompt: Option<Prompt>,
    pub clears_prompt: bool,
    pub compaction: Option<CompactionReport>,
}

impl Admission {
    pub fn effects(self, event: &str, hooks_available: bool) -> Effects {
        if !hooks_available || matches!(self, Self::Refused | Self::Preparing) {
            return Effects::default();
        }
        Effects {
            signal: self.signal(event, true),
            prompt: match event {
                "permission_prompt" => Some(Prompt::Permission),
                "elicitation_dialog" => Some(Prompt::Question),
                "idle_prompt" => Some(Prompt::Idle),
                _ => None,
            },
            clears_prompt: matches!(
                event,
                "stop" | "elicitation_complete" | "elicitation_response" | "agent_working"
            ),
            compaction: match event {
                "compact_started" => Some(CompactionReport::Started),
                "compact_finished" => Some(CompactionReport::Finished),
                "stop" | "prompt_submitted" => Some(CompactionReport::Interrupted),
                _ => None,
            },
        }
    }
}
