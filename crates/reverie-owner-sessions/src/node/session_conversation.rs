//! Node transport for an Office session's native provider transcript identity.
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::session_terminal::conversation::{Change, Conversation};

#[napi]
pub struct OfficeSessionConversation {
    conversation: Conversation,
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

#[napi]
impl OfficeSessionConversation {
    #[napi(constructor)]
    pub fn new(launch_id: Utf16String, chain: Vec<Utf16String>, pending: bool) -> Self {
        Self {
            conversation: Conversation::restore(
                launch_id.to_vec(),
                chain.into_iter().map(|id| id.to_vec()).collect(),
                pending,
            ),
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
        self.conversation.observe(id.to_vec(), first_hand).into()
    }

    #[napi]
    pub fn observe_recovery(
        &mut self,
        id: Utf16String,
        previous: Option<Utf16String>,
    ) -> OfficeConversationChange {
        self.conversation
            .observe_recovery(id.to_vec(), previous.map(|id| id.to_vec()))
            .into()
    }

    #[napi]
    pub fn capture(&self) -> Self {
        Self {
            conversation: self.conversation.clone(),
        }
    }
}
