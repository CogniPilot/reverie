//! Provider conversation identity and the observations captured with its rollback.
mod prompt_cache;
#[cfg(test)]
mod tests;

use prompt_cache::PromptCache;
pub use prompt_cache::PromptCacheError;
use reverie_contracts::office_hook::CallbackEvent;
use reverie_core::session_terminal::{
    SessionTerminal,
    conversation::{
        Change, Conversation, ForeignConversation, InteractiveLaunch, LaunchAliases, RuntimeSwitch,
        SavedThread,
    },
};

#[derive(Clone)]
pub struct ConversationOwner {
    conversation: Conversation,
    prompt_cache: PromptCache,
}

pub struct HookConversationChange {
    pub id_changed: bool,
    pub record_changed: bool,
    pub record_summary: bool,
}

impl ConversationOwner {
    pub fn new(
        aliases: LaunchAliases,
        chain: Vec<Vec<u16>>,
        pending: bool,
        threads: Vec<(Vec<u16>, SavedThread)>,
    ) -> Self {
        Self {
            conversation: Conversation::restore(aliases.seed(), chain, pending)
                .with_runtime_threads(threads),
            prompt_cache: PromptCache::default(),
        }
    }

    pub fn selected(&self) -> &Conversation {
        &self.conversation
    }

    pub fn begin_selection(&mut self) {
        self.conversation.begin_selection();
        self.prompt_cache.clear();
    }

    pub fn cancel_selection(&mut self) {
        self.conversation.cancel_selection();
    }

    pub fn use_launch_alias(&mut self, id: Vec<u16>) {
        self.conversation.use_launch_alias(id);
    }

    pub fn observe(&mut self, id: Vec<u16>, first_hand: bool) -> Change {
        let change = self.conversation.observe(id, first_hand);
        self.prompt_cache.observe_conversation(change.id_changed);
        change
    }

    pub fn observe_recovery(&mut self, id: Vec<u16>, previous: Option<Vec<u16>>) -> Change {
        let change = self.conversation.observe_recovery(id, previous);
        self.prompt_cache.observe_conversation(change.id_changed);
        change
    }

    pub fn observe_provider_hook(
        &mut self,
        terminal: &mut SessionTerminal,
        id: Vec<u16>,
        event: &str,
        now: f64,
        monotonic: f64,
    ) -> Result<HookConversationChange, &'static str> {
        let event = CallbackEvent::parse(event)
            .filter(|event| *event != CallbackEvent::ChatWake)
            .ok_or("Invalid conversation hook event")?;
        let prompt_submitted = event == CallbackEvent::PromptSubmitted;
        let change =
            self.conversation
                .observe_provider_hook(terminal, id, prompt_submitted, now, monotonic);
        self.prompt_cache.observe_conversation(change.id_changed);
        Ok(HookConversationChange {
            id_changed: change.id_changed,
            record_changed: change.record_changed,
            record_summary: !prompt_submitted || change.record_changed,
        })
    }

    pub fn same_session(&self, before: &Self) -> bool {
        self.conversation.same_session(&before.conversation)
    }

    pub fn switch_runtime(
        &mut self,
        before: &Self,
        change: RuntimeSwitch,
    ) -> Result<Option<Vec<u16>>, ForeignConversation> {
        self.conversation
            .switch_runtime(&before.conversation, change)
    }

    pub fn complete_interactive_launch(&mut self, launch: InteractiveLaunch) {
        self.conversation.complete_interactive_launch(launch);
    }

    pub fn launch_candidates(&self, session: Vec<u16>, resume: Option<Vec<u16>>) -> Vec<Vec<u16>> {
        self.conversation.launch_candidates(session, resume)
    }

    pub fn restore_prompt_cache(&mut self, json: &str) -> Result<(), PromptCacheError> {
        self.prompt_cache.restore(json)
    }

    pub fn prompt_cache_json(&self) -> Option<String> {
        self.prompt_cache.json()
    }

    pub fn report_prompt_cache(&mut self, json: &str, now: f64) -> Result<bool, PromptCacheError> {
        self.prompt_cache.report_json(json, now)
    }
}
