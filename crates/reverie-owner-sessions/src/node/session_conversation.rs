//! Node transport for an Office session's native provider transcript identity.
use super::session_terminal::OfficeSessionTerminal;
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_contracts::office_hook::CallbackEvent;
use reverie_core::session_terminal::conversation::{
    Change, Conversation, RuntimeSwitch, SavedThread,
};

pub mod launch;
mod prompt_cache;
use launch::OfficeLaunchAliases;
use prompt_cache::PromptCache;

#[napi]
pub struct OfficeSessionConversation {
    conversation: Conversation,
    prompt_cache: PromptCache,
}

#[napi(object, object_from_js = false)]
pub struct OfficeConversationChange {
    pub id_changed: bool,
    pub tail_changed: bool,
    pub record_changed: bool,
}

impl From<Change> for OfficeConversationChange {
    fn from(change: Change) -> Self {
        Self {
            id_changed: change.id_changed,
            tail_changed: change.tail_changed,
            record_changed: change.record_changed,
        }
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeHookConversationChange {
    pub id_changed: bool,
    pub record_changed: bool,
    pub record_summary: bool,
}

#[napi(object)]
pub struct OfficeRuntimeThread {
    pub key: Utf16String,
    pub thread: Option<Utf16String>,
    pub legacy_json: Option<Utf16String>,
}

#[napi]
impl OfficeSessionConversation {
    #[napi(constructor)]
    pub fn new(
        aliases: OfficeLaunchAliases,
        chain: Vec<Utf16String>,
        pending: bool,
        threads: Option<Vec<OfficeRuntimeThread>>,
    ) -> Self {
        let threads = threads
            .unwrap_or_default()
            .into_iter()
            .filter_map(saved_thread)
            .collect();
        Self {
            conversation: Conversation::restore(
                reverie_core::session_terminal::conversation::LaunchAliases::from(aliases).seed(),
                chain.into_iter().map(|id| id.to_vec()).collect(),
                pending,
            )
            .with_runtime_threads(threads),
            prompt_cache: PromptCache::default(),
        }
    }

    #[napi(getter)]
    pub fn id(&self) -> Option<Utf16String> {
        self.conversation.id().map(|id| id.to_vec().into())
    }

    #[napi(getter)]
    pub fn pending(&self) -> bool {
        self.conversation.is_pending()
    }

    #[napi(getter)]
    pub fn first_hand(&self) -> bool {
        self.conversation.is_first_hand()
    }

    #[napi(getter)]
    pub fn chain(&self) -> Vec<Utf16String> {
        self.conversation
            .chain()
            .iter()
            .cloned()
            .map(Utf16String::from)
            .collect()
    }

    #[napi]
    pub fn begin_selection(&mut self) {
        self.conversation.begin_selection();
        self.prompt_cache.clear();
    }

    #[napi]
    pub fn cancel_selection(&mut self) {
        self.conversation.cancel_selection();
    }

    #[napi]
    pub fn use_launch_alias(&mut self, id: Utf16String) {
        self.conversation.use_launch_alias(id.to_vec());
    }

    #[napi]
    pub fn observe(&mut self, id: Utf16String, first_hand: bool) -> OfficeConversationChange {
        let change = self.conversation.observe(id.to_vec(), first_hand);
        self.prompt_cache.observe_conversation(change.id_changed);
        change.into()
    }

    #[napi]
    pub fn observe_provider_hook(
        &mut self,
        terminal: &mut OfficeSessionTerminal,
        event: String,
        now: f64,
        monotonic: f64,
        id: Option<Utf16String>,
    ) -> napi::Result<OfficeHookConversationChange> {
        let event = CallbackEvent::parse(&event)
            .filter(|event| *event != CallbackEvent::ChatWake)
            .ok_or_else(|| napi::Error::from_reason("Invalid conversation hook event"))?;
        let prompt_submitted = event == CallbackEvent::PromptSubmitted;
        let change = self.conversation.observe_provider_hook(
            &mut terminal.terminal,
            id.map_or_else(Vec::new, |id| id.to_vec()),
            prompt_submitted,
            now,
            monotonic,
        );
        self.prompt_cache.observe_conversation(change.id_changed);
        Ok(OfficeHookConversationChange {
            id_changed: change.id_changed,
            record_changed: change.record_changed,
            record_summary: !prompt_submitted || change.record_changed,
        })
    }

    #[napi]
    pub fn observe_recovery(
        &mut self,
        id: Utf16String,
        previous: Option<Utf16String>,
    ) -> OfficeConversationChange {
        let change = self
            .conversation
            .observe_recovery(id.to_vec(), previous.map(|id| id.to_vec()));
        self.prompt_cache.observe_conversation(change.id_changed);
        change.into()
    }

    #[napi]
    pub fn runtime_threads(&self) -> Vec<OfficeRuntimeThread> {
        self.conversation
            .runtime_threads()
            .map(wire_thread)
            .collect()
    }
}

impl OfficeSessionConversation {
    pub(super) fn selected(&self) -> &Conversation {
        &self.conversation
    }

    pub(super) fn capture(&self) -> Self {
        Self {
            conversation: self.conversation.clone(),
            prompt_cache: self.prompt_cache.clone(),
        }
    }

    pub(super) fn same_session(&self, before: &Self) -> bool {
        self.conversation.same_session(&before.conversation)
    }

    pub(super) fn switch_runtime(
        &mut self,
        before: &OfficeSessionConversation,
        change: RuntimeSwitch,
    ) -> napi::Result<Option<Vec<u16>>> {
        self.conversation
            .switch_runtime(&before.conversation, change)
            .map_err(|_| {
                napi::Error::from_reason("The previous conversation belongs to another session")
            })
    }
}

fn saved_thread(value: OfficeRuntimeThread) -> Option<(Vec<u16>, SavedThread)> {
    let thread = value
        .thread
        .map(|thread| SavedThread::Id(thread.to_vec()))
        .or_else(|| {
            value
                .legacy_json
                .map(|json| SavedThread::LegacyJson(json.to_vec()))
        })?;
    Some((value.key.to_vec(), thread))
}

fn wire_thread((key, value): (&[u16], &SavedThread)) -> OfficeRuntimeThread {
    let (thread, legacy_json) = match value {
        SavedThread::Id(units) => (Some(units.clone().into()), None),
        SavedThread::LegacyJson(units) => (None, Some(units.clone().into())),
    };
    OfficeRuntimeThread {
        key: key.to_vec().into(),
        thread,
        legacy_json,
    }
}
