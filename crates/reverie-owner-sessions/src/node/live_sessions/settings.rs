//! Resolve one decoded setting against the caller's original registration.
use super::{OfficeLiveSessions, OfficeSessionCaller};
use crate::node::{
    session_conversation::OfficeSessionConversation, session_identity::OfficeSessionSource,
    session_runtime::OfficeSessionRuntime, session_tab::OfficeSessionTab,
};
use napi::{
    Env, Error, Result, Task,
    bindgen_prelude::{AsyncTask, Utf16String},
};
use napi_derive::napi;
use reverie_application::office_sessions::transcripts::claude_title;
use reverie_contracts::session_settings_api::Setting;
use reverie_core::live_sessions::{SessionEdit, SessionSettingTarget, SessionTitle, StoppedPin};
use std::path::PathBuf;

#[napi]
pub struct OfficeStoppedPin(StoppedPin);

#[napi]
pub struct OfficeSessionEdit {
    edit: SessionEdit,
    setting: Option<Setting>,
}

#[napi(
    discriminant = "kind",
    discriminant_case = "lowercase",
    object_from_js = false
)]
pub enum OfficeSettingTarget {
    Missing,
    Stopped { pin: OfficeStoppedPin },
    Live { slot: u32, edit: OfficeSessionEdit },
}

#[napi]
impl OfficeLiveSessions {
    #[napi]
    pub fn select_session_setting(
        &self,
        id: Utf16String,
        caller: OfficeSessionCaller,
        setting: String,
    ) -> OfficeSettingTarget {
        let Some(setting) = Setting::parse(&setting) else {
            return OfficeSettingTarget::Missing;
        };
        match self.0.select_setting(id.to_vec(), caller.access()) {
            SessionSettingTarget::Live(edit) => OfficeSettingTarget::Live {
                slot: edit.slot(),
                edit: OfficeSessionEdit {
                    edit,
                    setting: Some(setting),
                },
            },
            SessionSettingTarget::Stopped(pin) if setting == Setting::Pin => {
                OfficeSettingTarget::Stopped {
                    pin: OfficeStoppedPin(pin),
                }
            }
            SessionSettingTarget::Stopped(_) | SessionSettingTarget::Unavailable => {
                OfficeSettingTarget::Missing
            }
        }
    }

    #[napi]
    pub fn allows_stopped_pin(&self, pin: &OfficeStoppedPin, owner: Option<Utf16String>) -> bool {
        pin.0.allows(&self.0, owner.as_deref())
    }
}

#[napi]
impl OfficeSessionEdit {
    #[napi]
    pub fn current(&self) -> bool {
        self.edit.current()
    }

    /// Only a committed rename can hand off to the optional title writer.
    #[napi]
    pub fn take_title(
        &mut self,
        source: &OfficeSessionSource,
        tab: &OfficeSessionTab,
        conversation: &OfficeSessionConversation,
        runtime: &OfficeSessionRuntime,
    ) -> Option<OfficeSessionTitle> {
        if self.setting.take()? != Setting::Name {
            return None;
        }
        let title = self.edit.clone().into_title(
            &source.shared(),
            &tab.shared().borrow(),
            conversation.selected(),
            &runtime.shared().borrow(),
        )?;
        Some(OfficeSessionTitle(Some(title)))
    }
}

#[napi]
pub struct OfficeSessionTitle(Option<SessionTitle>);

#[napi]
impl OfficeSessionTitle {
    #[napi]
    pub fn current(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(|title| title.current_name().is_some())
    }

    #[napi]
    pub fn append(&mut self, path: String, conversation: Utf16String) -> AsyncTask<AppendTitle> {
        AsyncTask::new(AppendTitle {
            title: self.0.take(),
            path: PathBuf::from(path),
            conversation: conversation.to_vec(),
        })
    }
}

pub struct AppendTitle {
    title: Option<SessionTitle>,
    path: PathBuf,
    conversation: Vec<u16>,
}

impl Task for AppendTitle {
    type Output = bool;
    type JsValue = bool;

    fn compute(&mut self) -> Result<bool> {
        let Some(title) = self.title.take() else {
            return Ok(false);
        };
        claude_title::append(title, &self.path, &self.conversation)
            .map_err(|error| Error::from_reason(error.to_string()))
    }

    fn resolve(&mut self, _env: Env, written: bool) -> Result<bool> {
        Ok(written)
    }
}
