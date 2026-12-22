//! Paired adapter for the Rust plan target publication.
use napi::{Error, Result};
use napi_derive::napi;
use reverie_contracts::{docker_worker_selection::publication_binding, native_thread::Profile};
use reverie_store::plan_move_journal::company::{self, CompanyPatch, PlanCompanyPublication};

#[napi]
pub fn office_plan_move_binding(row: String) -> Option<String> {
    publication_binding(&row)
}

#[napi]
pub fn office_plan_move_source_current(before: String, actual: String) -> bool {
    company::source_current_wire(&before, &actual)
}

#[napi]
pub fn office_plan_company_publication(wire: String) -> Result<OfficePlanCompanyPublication> {
    PlanCompanyPublication::open(&wire)
        .map(OfficePlanCompanyPublication)
        .map_err(Error::from_reason)
}

#[napi]
pub struct OfficePlanCompanyPublication(PlanCompanyPublication);

#[napi]
impl OfficePlanCompanyPublication {
    #[napi]
    pub fn require_source(&self, company: String) -> Result<()> {
        self.0.require_source(&company).map_err(Error::from_reason)
    }

    #[napi]
    pub fn require_session(&self, saved: String) -> Result<()> {
        self.0.require_session(&saved).map_err(Error::from_reason)
    }

    #[napi]
    pub fn project_session(&self, state: String, saved: String) -> Result<String> {
        self.0
            .project_session(&state, &saved)
            .map_err(Error::from_reason)
    }

    #[napi]
    pub fn require_recipe(&self, recipe: String, profile: Option<String>) -> Result<()> {
        self.0
            .require_recipe(&recipe, recipe_profile(profile)?)
            .map_err(Error::from_reason)
    }

    #[napi]
    pub fn publish(
        &self,
        company: String,
        recipe: String,
        profile: Option<String>,
    ) -> Result<String> {
        self.0
            .publish(&company, &recipe, recipe_profile(profile)?)
            .map(CompanyPatch::wire)
            .map_err(Error::from_reason)
    }

    #[napi]
    pub fn ready(&self, company: String) -> Result<String> {
        self.0
            .ready(&company)
            .map(CompanyPatch::wire)
            .map_err(Error::from_reason)
    }
}

fn recipe_profile(profile: Option<String>) -> Result<Option<Profile>> {
    profile
        .as_deref()
        .map(|profile| {
            Profile::from_name(profile)
                .ok_or_else(|| Error::from_reason("The selected publication recipe changed"))
        })
        .transpose()
}
