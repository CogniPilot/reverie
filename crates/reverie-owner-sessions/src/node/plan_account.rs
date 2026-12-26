//! Transport for the native, descriptor-pinned destination account.
use napi::{Env, Error, JsString};
use napi_derive::napi;
use reverie_application::subscription_usage::{Reader, Selection};
use reverie_contracts::{
    plan_install_receipt::Provider, plan_move_status::AccountSelection,
    subscription_profiles_v1::Provider as SubscriptionProvider,
};
use reverie_host::codex_usage;
use reverie_host::plan_destination::{self, Confirmed, Pending, Verified};
use reverie_store::{StoreError, plan_account::Snapshot};
use std::path::{Path, PathBuf};

const REFUSED: &str = "DOCKER_PLAN_ACCOUNT_UNCONFIRMED";
const CLOSE: &str = "DOCKER_PLAN_ACCOUNT_CLOSE_UNCONFIRMED";

#[napi]
pub fn office_subscription_binding(
    provider: String,
    relocation: Option<String>,
    open_code_env: Option<String>,
) -> Option<&'static str> {
    if relocation
        .as_deref()
        .and_then(SubscriptionProvider::for_native_relocation)
        .is_some_and(|native| native.as_str() == provider)
    {
        Some("native")
    } else if provider == SubscriptionProvider::Openai.as_str()
        && open_code_env.as_deref() == Some("OPENCODE_CONFIG_CONTENT")
    {
        Some("opencode")
    } else {
        None
    }
}

#[napi]
pub fn office_plan_allocation_groups(
    accounts: u32,
    sessions: u32,
    bindings: Vec<Option<u32>>,
) -> napi::Result<Vec<Vec<u32>>> {
    if bindings.len() != sessions as usize {
        return Err(Error::from_reason("Unexpected plan allocation response"));
    }
    let assignments = bindings.into_iter().map(|index| index.map(|i| i as usize));
    reverie_core::plan_allocations::group(accounts as usize, assignments.zip(0..sessions))
        .ok_or_else(|| Error::from_reason("Unknown account in plan allocation response"))
}

#[napi]
pub async fn office_read_codex_usage(binary: String, version: String) -> Option<String> {
    let usage = codex_usage::read(Path::new(&binary), &version, None).await?;
    serde_json::to_string(&usage).ok()
}

#[napi]
pub struct OfficeSubscriptionUsageReader(Reader);

#[napi(object)]
pub struct OfficeUsageProfile {
    pub id: String,
    pub provider: String,
    pub config_dir: String,
}

impl OfficeUsageProfile {
    fn select(self) -> napi::Result<Selection> {
        let provider = Provider::parse(&self.provider).ok_or_else(usage_unavailable)?;
        Ok(Selection::new(self.id, provider, self.config_dir.into()))
    }
}

#[napi]
impl OfficeSubscriptionUsageReader {
    #[napi(constructor)]
    pub fn new(version: String) -> Self {
        Self(Reader::new(version))
    }

    #[napi]
    pub async fn read(
        &self,
        profile: OfficeUsageProfile,
        binary: Option<String>,
        cached: bool,
    ) -> napi::Result<String> {
        let reading = self
            .0
            .read(profile.select()?, binary.map(PathBuf::from), cached)
            .await
            .map_err(|_| usage_unavailable())?;
        serde_json::to_string(&*reading).map_err(|_| usage_unavailable())
    }

    #[napi]
    pub async fn refresh(
        &self,
        profiles: Vec<OfficeUsageProfile>,
        binary: Option<String>,
    ) -> napi::Result<String> {
        let profiles = profiles
            .into_iter()
            .map(OfficeUsageProfile::select)
            .collect::<napi::Result<_>>()?;
        let batch = self.0.refresh(profiles, binary.map(PathBuf::from)).await;
        serde_json::to_string(&batch.view()).map_err(|_| usage_unavailable())
    }
}

fn usage_unavailable() -> Error {
    Error::from_reason("SUBSCRIPTION_USAGE_UNAVAILABLE")
}

#[napi]
pub struct OfficeConfirmedPlanDestination(Option<Confirmed>);

#[napi]
impl OfficeConfirmedPlanDestination {
    #[napi]
    pub fn seal(&mut self, wire: Option<String>) -> napi::Result<OfficeVerifiedPlanDestination> {
        self.0
            .take()
            .ok_or_else(|| Error::from_reason("PLAN_DESTINATION_CHANGED"))?
            .seal(wire.as_deref().and_then(AccountSelection::parse))
            .map(OfficeVerifiedPlanDestination)
            .map_err(destination_error)
    }
}

#[napi]
pub struct OfficeVerifiedPlanDestination(Verified);

#[napi]
impl OfficeVerifiedPlanDestination {
    #[napi]
    pub fn mode(&self) -> &'static str {
        self.0.mode()
    }

    #[napi]
    pub fn require_selection(&self, wire: Option<String>) -> napi::Result<()> {
        self.0
            .require_selection(wire.as_deref().and_then(AccountSelection::parse).as_ref())
            .map_err(destination_error)
    }

    #[napi]
    pub fn require_reservation(
        &self,
        account: String,
        provider: String,
        digest: String,
    ) -> napi::Result<()> {
        self.0
            .require_reservation(&account, &provider, &digest)
            .map_err(destination_error)
    }
}

#[napi]
pub async fn office_check_plan_destination(
    wire: String,
    binary: Option<String>,
) -> napi::Result<OfficeConfirmedPlanDestination> {
    let selected = AccountSelection::parse(&wire)
        .ok_or_else(|| Error::from_reason("PLAN_DESTINATION_CHANGED"))?;
    Pending::start(selected, binary.as_deref().map(Path::new))
        .map_err(destination_error)?
        .finish()
        .await
        .map(|confirmed| OfficeConfirmedPlanDestination(Some(confirmed)))
        .map_err(destination_error)
}

fn destination_error(error: plan_destination::Failure) -> Error {
    Error::from_reason(error.code())
}

#[napi]
pub struct OfficePlanAccountSnapshot(Snapshot);

impl OfficePlanAccountSnapshot {
    pub(super) fn reservation_account(&self) -> napi::Result<(&AccountSelection, &str)> {
        self.0.reservation_account().map_err(refusal)
    }
}

#[napi]
impl OfficePlanAccountSnapshot {
    #[napi(factory)]
    pub fn capture(wire: String) -> napi::Result<Self> {
        let selected = AccountSelection::parse(&wire).ok_or_else(|| Error::from_reason(REFUSED))?;
        Snapshot::capture(selected).map(Self).map_err(refusal)
    }

    #[napi]
    pub fn available(&self) -> bool {
        self.0.available()
    }

    #[napi]
    pub fn revoke(&self) {
        self.0.revoke();
    }

    #[napi]
    pub fn require(&self) -> napi::Result<()> {
        self.0.require().map_err(refusal)
    }

    #[napi]
    pub fn matches_selection(&self, wire: String) -> bool {
        AccountSelection::parse(&wire).is_some_and(|selected| self.0.matches_selection(&selected))
    }

    #[napi]
    pub fn root_identity(&self) -> napi::Result<String> {
        serialized(self.0.root_identity().map_err(refusal)?)
    }

    #[napi]
    pub fn descriptor(&self) -> napi::Result<String> {
        serialized(self.0.descriptor().map_err(refusal)?)
    }

    #[napi]
    pub fn auth_text<'env>(&self, env: &'env Env) -> napi::Result<JsString<'env>> {
        env.create_string(self.0.auth_text().map_err(refusal)?)
    }

    #[napi]
    pub fn close(&mut self) -> napi::Result<()> {
        self.0.close().map_err(refusal)
    }
}

fn serialized(value: &impl serde::Serialize) -> napi::Result<String> {
    serde_json::to_string(value).map_err(|_| Error::from_reason(REFUSED))
}

fn refusal(error: StoreError) -> Error {
    Error::from_reason(if error.has_unconfirmed_close() {
        CLOSE
    } else {
        REFUSED
    })
}
