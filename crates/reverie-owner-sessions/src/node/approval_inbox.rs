//! Preserve the original JavaScript projection for each retained native prompt.
use napi::Result;
use napi::bindgen_prelude::{Env, Object, ObjectFinalize, ObjectRef, Utf16String};
use napi_derive::napi;
use reverie_core::terminal_composer::approval::{Answer, Inbox, Prompt, Resolution};
use std::rc::Rc;

#[napi]
pub struct OfficeApprovalPrompt {
    prompt: Rc<Prompt>,
}

#[napi]
impl OfficeApprovalPrompt {
    #[napi(getter)]
    pub fn id(&self) -> Utf16String {
        self.prompt.id().to_vec().into()
    }

    #[napi(getter)]
    pub fn state(&self) -> &'static str {
        self.prompt.answer().map_or("unbound", Answer::label)
    }

    #[napi]
    pub fn expired(&self, now: f64) -> bool {
        self.prompt.expired(now)
    }
}

#[napi(string_enum = "snake_case")]
pub enum OfficeApprovalResolution {
    Answered,
    ResolvedInTerminal,
    Superseded,
    SessionEnded,
    Dismissed,
    Expired,
}

impl From<OfficeApprovalResolution> for Resolution {
    fn from(value: OfficeApprovalResolution) -> Self {
        match value {
            OfficeApprovalResolution::Answered => Self::Answered,
            OfficeApprovalResolution::ResolvedInTerminal => Self::ResolvedInTerminal,
            OfficeApprovalResolution::Superseded => Self::Superseded,
            OfficeApprovalResolution::SessionEnded => Self::SessionEnded,
            OfficeApprovalResolution::Dismissed => Self::Dismissed,
            OfficeApprovalResolution::Expired => Self::Expired,
        }
    }
}

#[napi(custom_finalize)]
#[derive(Default)]
pub struct OfficeApprovalInbox {
    inbox: Inbox<ObjectRef>,
}

impl ObjectFinalize for OfficeApprovalInbox {
    fn finalize(mut self, env: Env) -> Result<()> {
        self.stop(&env)
    }
}

#[napi]
impl OfficeApprovalInbox {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn create(&mut self, session: Utf16String, now: f64) -> Option<OfficeApprovalPrompt> {
        self.inbox
            .create(session.to_vec(), now)
            .map(|prompt| OfficeApprovalPrompt { prompt })
    }

    #[napi]
    pub fn unbound(
        &self,
        session: Utf16String,
        id: Utf16String,
        created_at: f64,
    ) -> OfficeApprovalPrompt {
        OfficeApprovalPrompt {
            prompt: self
                .inbox
                .unbound(session.to_vec(), id.to_vec(), created_at),
        }
    }

    #[napi]
    pub fn current<'env>(
        &self,
        env: &'env Env,
        session: Utf16String,
    ) -> Result<Option<Object<'env>>> {
        self.inbox
            .current(&session)
            .map(|view| view.get_value(env))
            .transpose()
    }

    #[napi]
    pub fn answering<'env>(
        &self,
        env: &'env Env,
        session: Utf16String,
    ) -> Result<Option<Object<'env>>> {
        self.inbox
            .answering(&session)
            .map(|view| view.get_value(env))
            .transpose()
    }

    #[napi]
    pub fn values<'env>(&self, env: &'env Env) -> Result<Vec<Object<'env>>> {
        self.inbox
            .values()
            .into_iter()
            .map(|view| view.get_value(env))
            .collect()
    }

    #[napi]
    pub fn sessions(&self) -> Vec<Utf16String> {
        self.inbox.sessions().map(|id| id.to_vec().into()).collect()
    }

    #[napi]
    pub fn publish(
        &mut self,
        env: &Env,
        key: &OfficeApprovalPrompt,
        item: Object<'_>,
    ) -> Result<bool> {
        ref_change(env, self.inbox.publish(&key.prompt, item.create_ref()?))
    }

    #[napi]
    pub fn restore(
        &mut self,
        env: &Env,
        key: &OfficeApprovalPrompt,
        item: Object<'_>,
    ) -> Result<bool> {
        ref_change(
            env,
            self.inbox
                .restore(&key.prompt, item.create_ref()?)
                .map(|()| None),
        )
    }

    #[napi]
    pub fn begin(
        &mut self,
        env: &Env,
        key: &OfficeApprovalPrompt,
        item: Object<'_>,
    ) -> Result<bool> {
        ref_change(env, self.inbox.begin(&key.prompt, item.create_ref()?))
    }

    #[napi]
    pub fn settle(
        &mut self,
        env: &Env,
        key: &OfficeApprovalPrompt,
        confirmed: bool,
    ) -> Result<bool> {
        let (settled, dropped) = self.inbox.settle(&key.prompt, confirmed);
        release(env, dropped)?;
        Ok(settled)
    }

    #[napi]
    pub fn remove(
        &mut self,
        env: &Env,
        key: &OfficeApprovalPrompt,
        resolution: OfficeApprovalResolution,
    ) -> Result<()> {
        release(
            env,
            self.inbox
                .remove(&key.prompt, resolution.into())
                .into_iter()
                .flatten(),
        )
    }

    #[napi]
    pub fn stop(&mut self, env: &Env) -> Result<()> {
        release(env, self.inbox.stop())
    }
}

fn ref_change(
    env: &Env,
    result: std::result::Result<Option<ObjectRef>, ObjectRef>,
) -> Result<bool> {
    match result {
        Ok(old) => release(env, old).map(|()| true),
        Err(unused) => unused.unref(env).map(|()| false),
    }
}

fn release(env: &Env, refs: impl IntoIterator<Item = ObjectRef>) -> Result<()> {
    let mut result = Ok(());
    for view in refs {
        result = result.and(view.unref(env));
    }
    result
}
