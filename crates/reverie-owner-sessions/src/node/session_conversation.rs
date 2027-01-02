//! Node transport for the application-owned conversation and cached-prefix evidence.
use super::session_terminal::OfficeSessionTerminal;
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_application::office_sessions::conversation::ConversationOwner;
use reverie_contracts::office_hook::CallbackEvent;
use reverie_core::session_terminal::conversation::{Change, Conversation, SavedThread};

pub mod launch;
mod prompt_cache;
use launch::OfficeLaunchAliases;

#[napi]
pub struct OfficeSessionConversation {
    pub(super) owner: ConversationOwner,
}

impl OfficeSessionConversation {
    pub(super) fn from_owner(owner: ConversationOwner) -> Self {
        Self { owner }
    }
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
        Self::from_owner(ConversationOwner::new(
            aliases.into(),
            chain.into_iter().map(|id| id.to_vec()).collect(),
            pending,
            saved_threads(threads),
        ))
    }

    #[napi(getter)]
    pub fn id(&self) -> Option<Utf16String> {
        self.owner.selected().id().map(|id| id.to_vec().into())
    }

    #[napi(getter)]
    pub fn pending(&self) -> bool {
        self.owner.selected().is_pending()
    }

    #[napi(getter)]
    pub fn first_hand(&self) -> bool {
        self.owner.selected().is_first_hand()
    }

    #[napi(getter)]
    pub fn chain(&self) -> Vec<Utf16String> {
        self.owner
            .selected()
            .chain()
            .iter()
            .cloned()
            .map(Utf16String::from)
            .collect()
    }

    #[napi]
    pub fn begin_selection(&mut self) {
        self.owner.begin_selection();
    }

    #[napi]
    pub fn cancel_selection(&mut self) {
        self.owner.cancel_selection();
    }

    #[napi]
    pub fn use_launch_alias(&mut self, id: Utf16String) {
        self.owner.use_launch_alias(id.to_vec());
    }

    #[napi]
    pub fn observe(&mut self, id: Utf16String, first_hand: bool) -> OfficeConversationChange {
        self.owner.observe(id.to_vec(), first_hand).into()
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
        let change = self.owner.observe_provider_hook(
            &mut terminal.terminal,
            id.map_or_else(Vec::new, |id| id.to_vec()),
            event == CallbackEvent::PromptSubmitted,
            now,
            monotonic,
        );
        Ok(OfficeHookConversationChange {
            id_changed: change.id_changed,
            record_changed: change.record_changed,
            record_summary: change.record_summary,
        })
    }

    #[napi]
    pub fn observe_recovery(
        &mut self,
        id: Utf16String,
        previous: Option<Utf16String>,
    ) -> OfficeConversationChange {
        self.owner
            .observe_recovery(id.to_vec(), previous.map(|id| id.to_vec()))
            .into()
    }

    #[napi]
    pub fn runtime_threads(&self) -> Vec<OfficeRuntimeThread> {
        self.owner
            .selected()
            .runtime_threads()
            .map(wire_thread)
            .collect()
    }
}

impl OfficeSessionConversation {
    pub(super) fn selected(&self) -> &Conversation {
        self.owner.selected()
    }
}

pub(super) fn saved_threads(
    threads: Option<Vec<OfficeRuntimeThread>>,
) -> Vec<(Vec<u16>, SavedThread)> {
    threads
        .unwrap_or_default()
        .into_iter()
        .filter_map(saved_thread)
        .collect()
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
