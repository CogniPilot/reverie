//! Current worker candidates from the canonical company and saved session observations.
use super::{Employee, Publication, RecordImage, SelectedWorker, digest};
use crate::{
    boxed_provider::Namespace,
    docker_worker_credential::{MAX_SAFE_GENERATION, WorkerOwner},
    docker_worker_source::{Protocol, Source},
    subscription_profiles_v1::Provider,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::value::RawValue;
use std::collections::BTreeMap;

mod plan_move;
pub use plan_move::PlanMoveSource;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    employees: Vec<Box<RawValue>>,
    #[serde(default)]
    docker_employee_continuations: Vec<Box<RawValue>>,
    settings: Option<Box<RawValue>>,
}

struct EmployeeEntry {
    value: Employee,
    wire: Box<RawValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecordKey {
    employee_id: String,
    version: u8,
    source_digest: String,
    provider_source_digest: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReplacementNamespace {
    runtime_namespace: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NamespaceWire {
    plan_replacement: Option<ReplacementNamespace>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModeWire {
    runtime_recipe: Option<RecipeMode>,
}

#[derive(Deserialize)]
struct RecipeMode {
    mode: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoalRecipeWire {
    runtime_recipe: Option<GoalRecipe>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoalRecipe {
    subscription_profile: Option<GoalSubscription>,
    custom_model: Option<Box<RawValue>>,
}

/// A subscription selected in the employee recipe. The catalogue and live
/// pane still need to agree before an observation can be attributed.
#[derive(Clone, Deserialize, PartialEq, Eq)]
pub struct GoalSubscription {
    pub id: String,
    pub provider: Provider,
}

struct Record {
    key: RecordKey,
    wire: Box<RawValue>,
}

/// Read-only selection data from one immutable company view. Session custody
/// and holds must be observed afresh before obtaining a subject or provider.
pub struct CompanyWorkers {
    employees: Vec<EmployeeEntry>,
    records: Vec<Record>,
    settings: Option<Box<RawValue>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoalSettings {
    assignment_goals: Option<bool>,
    assignment_goals_on_extra_usage: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DecisionSettings {
    supervisor_enabled: Option<bool>,
    supervisor_auto_repair: Option<bool>,
    cross_account_resume: Option<DecisionPolicy>,
    #[serde(default)]
    cross_account_resume_by_employee: BTreeMap<String, DecisionPolicy>,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum DecisionPolicy {
    Ask,
    Copy,
}

pub struct SourceObservation {
    pub saved: String,
    pub protocol: Protocol,
}

pub struct SourceHolds {
    pub recovery_available: bool,
    pub stop_pending: bool,
}

#[derive(PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Subject {
    pub employee_id: String,
    pub session_id: String,
    pub session_generation: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<WorkerOwner>,
    pub source_digest: String,
    pub provider_source_digest: String,
    pub on_vacation: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desired_running: Option<bool>,
}

pub struct ExistingProvider {
    subject: Subject,
    publication: Publication,
    row_index: usize,
    namespace: Option<Namespace>,
    recipe_mode: Option<Option<String>>,
}

impl ExistingProvider {
    pub fn subject(&self) -> &Subject {
        &self.subject
    }

    pub fn selected_worker(&self) -> Option<SelectedWorker> {
        self.publication.selected_worker()
    }

    pub fn row_index(&self) -> usize {
        self.row_index
    }

    pub fn runtime_namespace(&self) -> Option<Namespace> {
        self.namespace
    }

    pub fn agrees_with_mode(&self, mode: &str) -> bool {
        self.recipe_mode
            .as_ref()
            .is_some_and(|recipe| recipe.as_deref().is_none_or(|value| value == mode))
    }
}

impl CompanyWorkers {
    /// Background goals currently belong to the installed primary Office.
    pub fn goals_enabled(&self) -> bool {
        self.primary_settings::<GoalSettings>()
            .is_some_and(|settings| settings.is_none_or(|row| row.assignment_goals != Some(false)))
    }

    pub fn goal_extra_usage_allowed(&self) -> bool {
        self.primary_settings::<GoalSettings>()
            .flatten()
            .is_some_and(|row| row.assignment_goals_on_extra_usage == Some(true))
    }

    fn primary_settings<T: DeserializeOwned>(&self) -> Option<Option<T>> {
        #[derive(Deserialize)]
        struct Owner {
            owner: Option<String>,
        }

        let Some(settings) = &self.settings else {
            return Some(None);
        };
        let settings: Vec<&RawValue> = serde_json::from_str(settings.get()).ok()?;
        let mut primary = None;
        for row in settings {
            let owner: Owner = serde_json::from_str(row.get()).ok()?;
            if owner.owner.is_none() && primary.replace(row).is_some() {
                return None;
            }
        }
        primary
            .map(|row| serde_json::from_str(row.get()))
            .transpose()
            .ok()
    }

    pub fn goal_sessions(&self) -> impl Iterator<Item = &str> {
        self.employees
            .iter()
            .filter(|entry| active_worker(&entry.value))
            .map(|entry| entry.value.session_id.as_str())
    }

    pub fn allows_goal(&self, employee: &str) -> bool {
        self.goals_enabled() && self.running_primary_worker(employee)
    }

    pub fn allows_recovery(&self, employee: &str) -> bool {
        self.running_primary_worker(employee)
    }

    /// Owner policy for initiating fresh recovery. Reconciliation of an issued
    /// recovery continues under its journal, independently of this setting.
    pub fn allows_fresh_recovery(&self, employee: &str) -> bool {
        self.employee(employee)
            .is_some_and(|entry| desired_worker(&entry.value))
            && self
                .primary_settings::<DecisionSettings>()
                .flatten()
                .is_some_and(|settings| settings.allows_fresh_recovery(employee))
    }

    pub fn fresh_recovery_sessions(&self) -> impl Iterator<Item = &str> {
        let settings = self.primary_settings::<DecisionSettings>().flatten();
        self.employees
            .iter()
            .filter(move |entry| {
                desired_worker(&entry.value)
                    && settings
                        .as_ref()
                        .is_some_and(|settings| settings.allows_fresh_recovery(&entry.value.id))
            })
            .map(|entry| entry.value.session_id.as_str())
    }

    fn running_primary_worker(&self, employee: &str) -> bool {
        self.employee(employee)
            .is_some_and(|entry| active_worker(&entry.value))
    }

    pub fn goal_subscription(&self, employee: &str) -> Option<GoalSubscription> {
        let entry = self.employee(employee)?;
        let wire: GoalRecipeWire = serde_json::from_str(entry.wire.get()).ok()?;
        let recipe = wire.runtime_recipe?;
        recipe
            .custom_model
            .is_none()
            .then_some(recipe.subscription_profile)?
    }

    /// Resolve the unique employee for an internally scheduled, saved session.
    pub fn employee_for_session(&self, session: &str) -> Option<&str> {
        let mut entries = self
            .employees
            .iter()
            .filter(|entry| entry.value.session_id == session);
        let entry = entries.next()?;
        entries.next().is_none().then_some(entry.value.id.as_str())
    }

    /// Published image pins can be tried after the confirmed fallback history.
    /// The durable publication provides candidates, with no authority to launch.
    pub fn laptop_images(&self) -> Vec<RecordImage> {
        self.records
            .iter()
            .filter_map(|record| self.published_image(record))
            .collect()
    }

    fn published_image(&self, record: &Record) -> Option<RecordImage> {
        let employee = self.employee(&record.key.employee_id)?;
        if self
            .records
            .iter()
            .filter(|entry| entry.key.employee_id == record.key.employee_id)
            .count()
            != 1
        {
            return None;
        }
        let publication = Publication::correlate(employee.wire.get(), record.wire.get())?;
        let worker = publication.primary_worker()?;
        let image = plan_move::record_image(record.wire.get())?;
        (image.image_id() == worker.image()).then_some(image)
    }

    pub fn parse(wire: &str) -> serde_json::Result<Self> {
        let snapshot: Snapshot = serde_json::from_str(wire)?;
        let employees = snapshot
            .employees
            .into_iter()
            .map(|wire| {
                let value = serde_json::from_str(wire.get())?;
                Ok(EmployeeEntry { value, wire })
            })
            .collect::<serde_json::Result<_>>()?;
        let records = snapshot
            .docker_employee_continuations
            .into_iter()
            .map(|wire| {
                let key = serde_json::from_str(wire.get())?;
                Ok(Record { key, wire })
            })
            .collect::<serde_json::Result<_>>()?;
        Ok(Self {
            employees,
            records,
            settings: snapshot.settings,
        })
    }

    pub fn subject(
        &self,
        id: &str,
        holds: impl FnOnce(&str) -> Option<SourceHolds>,
        observe: impl FnOnce(&str) -> Option<SourceObservation>,
    ) -> Option<Subject> {
        let employee = self.employee(id)?;
        let source = employee.source(holds, observe)?;
        Some(employee.subject(&source))
    }

    pub fn existing_provider(
        &self,
        id: &str,
        expected: Option<&str>,
        holds: impl FnOnce(&str) -> Option<SourceHolds>,
        observe: impl FnOnce(&str) -> Option<SourceObservation>,
    ) -> Option<ExistingProvider> {
        let employee = self.employee(id)?;
        let mut records = self
            .records
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.key.employee_id == id);
        let (row_index, actual) = records.next()?;
        if records.next().is_some()
            || expected.is_some_and(|expected| {
                !digest(expected).is_ok_and(|expected| digest(actual.wire.get()) == Ok(expected))
            })
        {
            return None;
        }
        let publication = Publication::correlate(employee.wire.get(), actual.wire.get())?;
        if !publication.provider_ready() {
            return None;
        }
        let source = employee.source(holds, observe)?;
        let subject = employee.subject(&source);
        actual
            .key
            .matches(&source, &subject)
            .then_some(ExistingProvider {
                subject,
                publication,
                row_index,
                namespace: actual.namespace(),
                recipe_mode: serde_json::from_str::<ModeWire>(employee.wire.get())
                    .ok()
                    .map(|wire| wire.runtime_recipe.map(|recipe| recipe.mode)),
            })
    }

    fn employee(&self, id: &str) -> Option<&EmployeeEntry> {
        let mut matching = self.employees.iter().filter(|entry| entry.value.id == id);
        let employee = matching.next()?;
        if matching.next().is_some()
            || employee.value.binding_migration.is_some()
            || !(1..=MAX_SAFE_GENERATION).contains(&employee.value.session_generation)
        {
            return None;
        }
        let mut sessions = self
            .employees
            .iter()
            .filter(|entry| entry.value.session_id == employee.value.session_id);
        sessions.nth(1).is_none().then_some(employee)
    }
}

impl DecisionSettings {
    fn allows_fresh_recovery(&self, employee: &str) -> bool {
        self.supervisor_enabled != Some(false)
            && self.supervisor_auto_repair != Some(false)
            && self
                .cross_account_resume_by_employee
                .get(employee)
                .or(self.cross_account_resume.as_ref())
                == Some(&DecisionPolicy::Ask)
    }
}

fn active_worker(employee: &Employee) -> bool {
    employee.owner.is_none()
        && employee.docker_binding.is_some()
        && employee.binding_migration.is_none()
        && employee.on_vacation != Some(true)
        && employee.desired_running != Some(false)
}

fn desired_worker(employee: &Employee) -> bool {
    active_worker(employee) && employee.desired_running == Some(true)
}

impl Record {
    fn namespace(&self) -> Option<Namespace> {
        let wire = serde_json::from_str::<NamespaceWire>(self.wire.get()).ok()?;
        match (self.key.version, wire.plan_replacement) {
            (1 | 2, None) => Some(Namespace::Shared),
            (3, Some(replacement)) => {
                Namespace::parse(replacement.runtime_namespace.as_deref()).ok()
            }
            _ => None,
        }
    }
}

impl EmployeeEntry {
    fn source(
        &self,
        holds: impl FnOnce(&str) -> Option<SourceHolds>,
        observe: impl FnOnce(&str) -> Option<SourceObservation>,
    ) -> Option<Source> {
        let employee = &self.value;
        let owner = employee.owner.as_ref().map(WorkerOwner::units);
        let hold = holds(&employee.session_id)?;
        if !hold.recovery_available || hold.stop_pending {
            return None;
        }
        let observed = observe(&employee.session_id)?;
        let source =
            Source::from_company(self.wire.get(), &observed.saved, observed.protocol).ok()?;
        let container = employee
            .docker_binding
            .as_ref()
            .map(|binding| binding.container_id.as_str());
        source
            .current_session(&employee.session_id, owner, container)
            .then_some(source)
    }

    fn subject(&self, source: &Source) -> Subject {
        let employee = &self.value;
        Subject {
            employee_id: employee.id.clone(),
            session_id: employee.session_id.clone(),
            session_generation: employee.session_generation,
            owner: employee.owner.clone(),
            provider_source_digest: source.provider_digest(),
            source_digest: source.launch_digest(),
            on_vacation: employee.on_vacation.unwrap_or_default(),
            desired_running: employee.desired_running,
        }
    }
}

impl RecordKey {
    fn matches(&self, source: &Source, subject: &Subject) -> bool {
        match self.version {
            1 => source.legacy_matches(&self.source_digest),
            2 | 3 => {
                self.provider_source_digest.as_deref()
                    == Some(subject.provider_source_digest.as_str())
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod goal_tests {
    use super::*;

    #[test]
    fn only_the_primary_office_settings_control_background_goals() {
        let company = |settings: &str| {
            CompanyWorkers::parse(&format!(r#"{{"employees":[],"settings":{settings}}}"#)).unwrap()
        };
        assert!(company(r#"[{"owner":"another-office","assignmentGoals":false}]"#).goals_enabled());
        assert!(!company(r#"[{"assignmentGoals":false}]"#).goals_enabled());
        assert!(!company(r#"[{"assignmentGoals":true},{"assignmentGoals":true}]"#).goals_enabled());
        assert!(!company(r#"[{"assignmentGoals":"true"}]"#).goals_enabled());
    }

    #[test]
    fn a_custom_endpoint_cannot_supply_goal_subscription_evidence() {
        let recipe = |custom: &str| {
            CompanyWorkers::parse(&format!(
                r#"{{"employees":[{{"id":"ada","sessionId":"current","sessionGeneration":1,"runtimeRecipe":{{"subscriptionProfile":{{"id":"seat","provider":"anthropic"}}{custom}}}}}]}}"#
            )).unwrap()
        };
        let subscription = recipe("").goal_subscription("ada").unwrap();
        assert_eq!(subscription.id, "seat");
        assert_eq!(subscription.provider, Provider::Anthropic);
        assert!(
            recipe(r#","customModel":{"id":"proxy"}"#)
                .goal_subscription("ada")
                .is_none()
        );
    }
}
