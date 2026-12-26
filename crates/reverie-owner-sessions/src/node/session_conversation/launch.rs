use super::OfficeSessionConversation;
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_core::session_terminal::conversation::{
    InteractiveLaunch, LaunchAliases, MuxLaunch, ResumeSource,
};

#[napi(object, object_to_js = false)]
pub struct OfficeLaunchAliases {
    pub session_id: Utf16String,
    pub explicit_resume: Option<Utf16String>,
    pub omp_resume: Option<Utf16String>,
    pub codex_resume: Option<Utf16String>,
    pub configured_resume: Option<Utf16String>,
}

impl From<OfficeLaunchAliases> for LaunchAliases {
    fn from(aliases: OfficeLaunchAliases) -> Self {
        Self {
            session_id: aliases.session_id.to_vec(),
            explicit_resume: aliases.explicit_resume.map(|value| value.to_vec()),
            omp_resume: aliases.omp_resume.map(|value| value.to_vec()),
            codex_resume: aliases.codex_resume.map(|value| value.to_vec()),
            configured_resume: aliases.configured_resume.map(|value| value.to_vec()),
        }
    }
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeResumeSource {
    Configured,
    RuntimeSelected,
    LegacyChain,
}

#[napi(object, object_to_js = false)]
pub struct OfficeMuxConversationLaunch {
    pub restored: bool,
    pub respawned: bool,
    pub actual_resume: Option<Utf16String>,
}

#[napi(object, object_to_js = false)]
pub struct OfficeInteractiveConversationLaunch {
    pub aliases: OfficeLaunchAliases,
    pub mux: Option<OfficeMuxConversationLaunch>,
    pub resume_source: OfficeResumeSource,
    pub remote: bool,
}

#[napi]
impl OfficeSessionConversation {
    #[napi]
    pub fn complete_interactive_launch(&mut self, launch: OfficeInteractiveConversationLaunch) {
        self.conversation
            .complete_interactive_launch(InteractiveLaunch {
                aliases: launch.aliases.into(),
                mux: launch.mux.map(|mux| MuxLaunch {
                    restored: mux.restored,
                    respawned: mux.respawned,
                    actual_resume: mux.actual_resume.map(|id| id.to_vec()),
                }),
                resume_source: match launch.resume_source {
                    OfficeResumeSource::Configured => ResumeSource::Configured,
                    OfficeResumeSource::RuntimeSelected => ResumeSource::RuntimeSelected,
                    OfficeResumeSource::LegacyChain => ResumeSource::LegacyChain,
                },
                remote: launch.remote,
            });
    }

    #[napi]
    pub fn launch_candidates(
        &self,
        session_id: Utf16String,
        explicit_resume: Option<Utf16String>,
    ) -> Vec<Utf16String> {
        self.conversation
            .launch_candidates(session_id.to_vec(), explicit_resume.map(|id| id.to_vec()))
            .into_iter()
            .map(Into::into)
            .collect()
    }
}
