//! Node's provider launcher supplies observations to the Rust hook authority.
use napi::{Error, bindgen_prelude::ClassInstance};
use napi_derive::napi;
use reverie_core::provider_hooks::{
    Admission, Authority, Begin, Capability, Configuration, Dispatch, Generation, Settlement,
    SupervisedReports,
};
use reverie_store::hook_secret::HookSecret;
use std::path::Path;

#[napi]
pub fn office_boxed_claude_hook_settings() -> napi::Result<String> {
    serde_json::to_string(&reverie_contracts::office_hook::boxed_claude_settings())
        .map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub struct OfficeHookCredential {
    secret: HookSecret,
}

#[napi]
impl OfficeHookCredential {
    #[napi(constructor)]
    pub fn new(root: String) -> napi::Result<Self> {
        let secret = HookSecret::load_or_create(Path::new(&root))
            .map_err(|error| Error::from_reason(error.to_string()))?;
        Ok(Self { secret })
    }

    #[napi(getter)]
    pub fn value(&self) -> String {
        self.secret.value().to_owned()
    }

    #[napi]
    pub fn matches(&self, presented: Option<String>) -> bool {
        presented.is_some_and(|presented| self.secret.matches(presented.as_bytes()))
    }
}

#[napi]
#[derive(Default)]
pub struct OfficeHookAuthority {
    authority: Authority,
}

#[napi]
pub struct OfficeHookDispatch {
    dispatch: Dispatch,
}

#[napi(object)]
pub struct OfficeHookSettlement {
    pub succeeded: bool,
    pub fenced: bool,
}

#[napi]
impl OfficeHookAuthority {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi(getter)]
    pub fn epoch(&self) -> f64 {
        self.authority.epoch() as f64
    }

    #[napi(getter)]
    pub fn configuration(&self) -> String {
        configuration_name(self.authority.configuration()).to_owned()
    }

    #[napi(getter)]
    pub fn generation(&self) -> Option<String> {
        self.authority.generation().map(str::to_owned)
    }

    #[napi]
    pub fn fence(&mut self) {
        self.authority.fence();
    }

    #[napi]
    pub fn restore_attachment(&mut self) {
        self.authority.restore_attachment();
    }

    #[napi]
    pub fn attach_verified_worker(&mut self, generation: Option<String>) -> napi::Result<()> {
        let generation = generation.map(parse_generation).transpose()?;
        self.authority.attach_verified_worker(generation);
        Ok(())
    }

    #[napi]
    pub fn admit(
        &self,
        live: bool,
        mode_capability: Option<String>,
        presented: Option<String>,
    ) -> String {
        admission_name(self.authority.admit(
            live,
            capability(mode_capability.as_deref()),
            presented.as_deref(),
        ))
        .to_owned()
    }

    #[napi]
    pub fn permits_observation(&self, live: bool, mode_capability: Option<String>) -> bool {
        self.authority
            .permits_observation(live, capability(mode_capability.as_deref()))
    }

    #[napi]
    pub fn stage(
        &self,
        configuration: String,
        viewer_only: bool,
        exportable: bool,
    ) -> napi::Result<OfficeHookDispatch> {
        let configuration = match configuration.as_str() {
            "prepared" => Configuration::Prepared,
            "opted-out" => Configuration::OptedOut,
            "unknown" => Configuration::Unknown,
            _ => return Err(Error::from_reason("Unknown hook configuration")),
        };
        let generation = (configuration == Configuration::Prepared && !viewer_only && exportable)
            .then(random_generation)
            .transpose()?;
        Ok(OfficeHookDispatch {
            dispatch: Dispatch::new(&self.authority, configuration, viewer_only, generation),
        })
    }

    #[napi]
    pub fn current(&self, ticket: ClassInstance<'_, OfficeHookDispatch>) -> bool {
        ticket.dispatch.current(&self.authority)
    }

    #[napi]
    pub fn begin(&mut self, mut ticket: ClassInstance<'_, OfficeHookDispatch>) -> Option<bool> {
        match ticket.dispatch.begin(&mut self.authority) {
            Begin::Dispatched { fenced } => Some(fenced),
            Begin::Changed | Begin::Settled => None,
        }
    }

    #[napi]
    pub fn prepare(&mut self, ticket: ClassInstance<'_, OfficeHookDispatch>) -> bool {
        ticket.dispatch.prepare(&mut self.authority)
    }

    #[napi]
    pub fn can_adopt(&self, ticket: ClassInstance<'_, OfficeHookDispatch>) -> bool {
        ticket.dispatch.can_adopt(&self.authority)
    }

    #[napi]
    pub fn adopt(&self, mut ticket: ClassInstance<'_, OfficeHookDispatch>) -> bool {
        ticket.dispatch.adopt(&self.authority)
    }

    #[napi]
    pub fn settle(
        &mut self,
        mut ticket: ClassInstance<'_, OfficeHookDispatch>,
        success: bool,
        current_transport: bool,
    ) -> OfficeHookSettlement {
        let Settlement { succeeded, fenced } =
            ticket
                .dispatch
                .settle(&mut self.authority, success, current_transport);
        OfficeHookSettlement { succeeded, fenced }
    }
}

#[napi]
impl OfficeHookDispatch {
    #[napi(getter)]
    pub fn generation(&self) -> Option<String> {
        self.dispatch.generation().map(str::to_owned)
    }

    #[napi(getter)]
    pub fn staged(&self) -> bool {
        self.dispatch.staged()
    }

    #[napi(getter)]
    pub fn dispatched(&self) -> bool {
        self.dispatch.dispatched()
    }

    #[napi]
    pub fn refuse(&mut self) {
        self.dispatch.refuse();
    }

    #[napi]
    pub fn attempted(&self, publication_fenced: bool, provider_only: bool) -> bool {
        self.dispatch.attempted(publication_fenced, provider_only)
    }
}

#[napi]
#[derive(Default)]
pub struct OfficeSupervisedHookReports {
    reports: SupervisedReports,
}

#[napi]
impl OfficeSupervisedHookReports {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn admit(&mut self, session: String, sequence: f64, now_ms: f64) -> bool {
        self.reports.admit(session, sequence, now_ms)
    }
}

#[napi]
pub fn office_provider_hook_effects(
    admission: String,
    event: String,
    hooks_available: bool,
) -> OfficeProviderHookEffects {
    let admission = match admission.as_str() {
        "current" => Admission::Current,
        "supervised" => Admission::Supervised,
        "legacy-attachment" => Admission::LegacyAttachment,
        _ => Admission::Refused,
    };
    let effects = admission.effects(&event, hooks_available);
    OfficeProviderHookEffects {
        signal: effects.signal.map(|signal| signal.label().to_owned()),
        prompt: effects.prompt.map(|prompt| prompt.label().to_owned()),
        clears_prompt: effects.clears_prompt,
        compaction: effects.compaction.map(|report| report.label().to_owned()),
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeProviderHookEffects {
    pub signal: Option<String>,
    pub prompt: Option<String>,
    pub clears_prompt: bool,
    pub compaction: Option<String>,
}

#[napi]
pub fn office_provider_hook_display(payload: String) -> String {
    reverie_contracts::provider_hook_display::display_payload(&payload)
}

#[napi]
pub fn office_status_telemetry_report(payload: String) -> Option<String> {
    reverie_contracts::status_telemetry::normalize(&payload)
}

#[napi]
pub fn office_provider_callback_error(
    event: Option<String>,
    has_session: bool,
    valid_data: bool,
) -> Option<String> {
    reverie_contracts::office_hook::validate_callback(event.as_deref(), has_session, valid_data)
        .err()
        .map(str::to_owned)
}

fn capability(value: Option<&str>) -> Capability {
    match value {
        Some("always") => Capability::Always,
        Some("supervised") => Capability::Supervised,
        _ => Capability::None,
    }
}

fn configuration_name(configuration: Configuration) -> &'static str {
    match configuration {
        Configuration::Prepared => "prepared",
        Configuration::OptedOut => "opted-out",
        Configuration::Unknown => "unknown",
    }
}

fn admission_name(admission: Admission) -> &'static str {
    match admission {
        Admission::Refused => "refused",
        Admission::LegacyAttachment => "legacy-attachment",
        Admission::Preparing => "preparing",
        Admission::Current => "current",
        Admission::Supervised => "supervised",
    }
}

fn random_generation() -> napi::Result<Generation> {
    let mut bytes = [0; 16];
    getrandom::getrandom(&mut bytes)
        .map_err(|_| Error::from_reason("Provider hook generation unavailable"))?;
    parse_generation(
        uuid::Builder::from_random_bytes(bytes)
            .into_uuid()
            .to_string(),
    )
}

fn parse_generation(value: String) -> napi::Result<Generation> {
    Generation::parse(value).ok_or_else(|| Error::from_reason("Invalid provider hook generation"))
}
