//! Session records and the checked main-state writer.
use napi::bindgen_prelude::{ClassInstance, Utf16String};
use napi_derive::napi;
use reverie_core::live_sessions::{LiveSessions, deletion::DetachedDeletion};
use reverie_store::main_state::{
    ApplicationFields, DetachedRetirement, SavedCodexThreadRepair, SavedDeletion, SavedPaneRestore,
    SavedPin, SessionFragments, SessionRetirement, StaleSession, StaleSessionSweep, tab_layout,
};
use std::sync::Arc;

use super::{
    provider_launch::OfficeProviderLaunchHistory,
    reboot_restore::{
        OfficeSavedBootOffer,
        panes::{OfficeRebootPaneSnapshot, OfficeRebootRegistration},
    },
    tab_layouts::OfficeTabLayouts,
    usage_history::OfficeUsageHistory,
};

pub mod fields;
pub mod publication;
pub use publication::OfficeMainStateProblem;

#[napi(object, object_from_js = false)]
pub struct OfficeStaleSession {
    pub id: Utf16String,
    pub name: Option<Utf16String>,
    pub layout_owner: Utf16String,
}

impl From<StaleSession> for OfficeStaleSession {
    fn from(row: StaleSession) -> Self {
        Self {
            id: row.id.into(),
            name: row.name.map(Into::into),
            layout_owner: row.layout_owner.into(),
        }
    }
}

#[napi]
pub struct OfficeStaleSessionSweep(StaleSessionSweep);

#[napi]
impl OfficeStaleSessionSweep {
    #[napi]
    pub fn summaries(&self) -> Vec<OfficeStaleSession> {
        self.0.summaries().cloned().map(Into::into).collect()
    }
}

#[napi(object, object_to_js = false)]
pub struct OfficeStaleLayoutPublication {
    pub layouts: String,
    pub projection: String,
}

#[napi(object, object_from_js = false)]
pub struct OfficeStaleCleanup {
    pub cleaned: Vec<OfficeStaleSession>,
    pub projection: Option<String>,
}

#[napi(object)]
pub struct OfficeTabLayoutLimits {
    pub groups: u32,
    pub name_units: u32,
    pub refs: u32,
}

#[napi]
pub fn office_tab_layout_limits() -> OfficeTabLayoutLimits {
    OfficeTabLayoutLimits {
        groups: tab_layout::MAX_GROUPS,
        name_units: tab_layout::MAX_NAME_UNITS,
        refs: tab_layout::MAX_REFS,
    }
}

#[napi]
pub fn office_validate_tab_layout(json: String, repair_duplicates: bool) -> napi::Result<String> {
    tab_layout::validate(&json, repair_duplicates).map_err(napi::Error::from_reason)
}

#[napi]
pub fn office_reconcile_tab_layout(layout: String, metadata: String) -> napi::Result<String> {
    tab_layout::reconcile(&layout, &metadata).map_err(napi::Error::from_reason)
}

#[napi]
pub fn office_materialize_tab_orphans(
    layout: String,
    metadata: String,
    removed_parents: Vec<Utf16String>,
) -> napi::Result<String> {
    let removed = removed_parents
        .into_iter()
        .map(|id| id.to_vec())
        .collect::<Vec<_>>();
    tab_layout::materialize_orphans(&layout, &metadata, &removed).map_err(napi::Error::from_reason)
}

#[napi]
pub fn office_rank_session_tabs(
    layout: String,
    metadata: String,
    requested: Vec<Utf16String>,
    append_unlisted: bool,
) -> napi::Result<String> {
    let requested = requested.into_iter().map(|id| id.to_vec()).collect();
    tab_layout::rank_sessions(&layout, &metadata, requested, append_unlisted)
        .map_err(napi::Error::from_reason)
}

#[napi]
pub fn office_prepare_owner_tab_layout(snapshot: String) -> napi::Result<String> {
    tab_layout::prepare_owner_layout(&snapshot).map_err(napi::Error::from_reason)
}

#[napi]
pub fn office_review_tab_layout_edit(
    current: String,
    base_version: f64,
    desired: String,
    metadata: String,
) -> napi::Result<String> {
    tab_layout::review_edit(&current, base_version, &desired, &metadata)
        .map_err(napi::Error::from_reason)
}

#[napi]
pub fn office_stage_tab_layout_version(
    next: String,
    updated_at: Utf16String,
    base_version: Option<f64>,
) -> napi::Result<String> {
    tab_layout::stage_layout_version(base_version, &next, &updated_at)
        .map_err(napi::Error::from_reason)
}

#[napi]
pub fn office_move_tab(
    layout: String,
    metadata: String,
    kind: String,
    id: Utf16String,
    index: f64,
    group: Option<Utf16String>,
) -> napi::Result<String> {
    tab_layout::move_tab(&layout, &metadata, &kind, &id, group.as_deref(), index)
        .map_err(napi::Error::from_reason)
}

#[napi]
pub fn office_follow_tab_parent(
    layout: String,
    metadata: String,
    kind: String,
    id: Utf16String,
) -> napi::Result<String> {
    tab_layout::follow_parent(&layout, &metadata, &kind, &id).map_err(napi::Error::from_reason)
}

#[napi]
pub fn office_place_created_tab(
    layout: String,
    metadata: String,
    id: Utf16String,
    follow: bool,
    group: Option<Utf16String>,
) -> napi::Result<String> {
    tab_layout::place_created_tab(&layout, &metadata, &id, group.as_deref(), follow)
        .map_err(napi::Error::from_reason)
}

#[napi]
#[derive(Default)]
pub struct OfficeStateSessions(SessionFragments, ApplicationFields);

#[napi]
pub struct OfficeSavedPin(SavedPin);

#[napi]
impl OfficeSavedPin {
    #[napi(getter)]
    pub fn owner(&self) -> Option<Utf16String> {
        self.0.owner().map(|owner| owner.to_vec().into())
    }
}

#[napi]
pub struct OfficeSavedPaneRestore(pub(super) Arc<SavedPaneRestore>);

#[napi]
pub struct OfficeSavedCodexThreadRepair(SavedCodexThreadRepair);

#[napi]
impl OfficeSavedCodexThreadRepair {
    #[napi(getter)]
    pub fn id(&self) -> Utf16String {
        self.0.id().to_vec().into()
    }

    #[napi(getter)]
    pub fn profile_id(&self) -> Option<Utf16String> {
        self.0.profile().map(|id| id.to_vec().into())
    }
}

#[napi]
impl OfficeSavedPaneRestore {
    #[napi(getter)]
    pub fn config(&self) -> String {
        self.0.config().to_owned()
    }

    #[napi(getter)]
    pub fn saved(&self) -> Option<String> {
        self.0.saved().map(str::to_owned)
    }
}

impl OfficeStateSessions {
    pub(super) fn pane_restore_current(&self, plan: &SavedPaneRestore) -> bool {
        plan.current(&self.0)
    }

    pub(super) fn retained_upload_workspaces(
        &self,
        needs_workspace: impl Fn(&[u16]) -> bool,
    ) -> Option<Vec<String>> {
        self.0.retained_upload_workspaces(needs_workspace)
    }

    pub(super) fn retire_record(&mut self, id: &[u16]) -> napi::Result<SessionRetirement> {
        self.0.retire(id).map_err(napi::Error::from_reason)
    }

    pub(super) fn select_detached_record(&self, request: DetachedDeletion) -> SavedDeletion {
        self.0.select_detached(request)
    }

    pub(super) fn retire_selected_record(
        &mut self,
        live: &LiveSessions,
        selected: SavedDeletion,
    ) -> napi::Result<&'static str> {
        self.0
            .retire_detached(live, selected)
            .map_err(napi::Error::from_reason)
            .map(|result| match result {
                DetachedRetirement::Absent => "absent",
                DetachedRetirement::Held => "held",
                DetachedRetirement::Changed => "changed",
                DetachedRetirement::Preserved => "preserved",
                DetachedRetirement::Removed => "removed",
            })
    }

    pub(super) fn save_snapshot(
        &mut self,
        id: &[u16],
        snapshot: super::live_sessions::OfficeSessionSnapshot,
        stopped: bool,
    ) -> napi::Result<()> {
        self.0
            .set_owner_snapshot(
                id.to_vec(),
                snapshot.owner.as_deref(),
                snapshot.json,
                &snapshot.supplied,
                stopped,
            )
            .map_err(napi::Error::from_reason)
    }
}

#[napi]
impl OfficeStateSessions {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn set(&mut self, id: Utf16String, json: String) -> napi::Result<()> {
        self.0
            .set(id.to_vec(), json)
            .map_err(|error| napi::Error::from_reason(error.to_string()))
    }

    #[napi]
    pub fn set_from_owner(
        &mut self,
        id: Utf16String,
        owner: Option<Utf16String>,
        snapshot: String,
        supplied: Vec<String>,
    ) -> napi::Result<()> {
        let owner = owner.map(|owner| owner.to_vec());
        self.0
            .set_from_owner(id.to_vec(), owner.as_deref(), snapshot, &supplied)
            .map_err(napi::Error::from_reason)
    }

    #[napi]
    pub fn delete(&mut self, id: Utf16String) {
        self.0.remove(&id);
    }

    #[napi]
    pub fn capture_reboot_panes(
        &self,
        panes: Vec<OfficeRebootRegistration>,
    ) -> OfficeRebootPaneSnapshot {
        OfficeRebootPaneSnapshot::capture(&self.0, panes)
    }

    #[napi]
    pub fn capture_boot_offer(&self, ids: Vec<Utf16String>) -> OfficeSavedBootOffer {
        OfficeSavedBootOffer(
            self.0
                .capture_boot_offer(ids.into_iter().map(|id| id.to_vec()).collect()),
        )
    }

    #[napi]
    pub fn plan_surviving_pane(
        &self,
        id: Utf16String,
        mux: String,
        nested_resume: bool,
    ) -> napi::Result<Option<OfficeSavedPaneRestore>> {
        self.0
            .plan_surviving_pane(id.to_vec(), &mux, nested_resume)
            .map(|plan| plan.map(|plan| OfficeSavedPaneRestore(Arc::new(plan))))
            .map_err(napi::Error::from_reason)
    }

    #[napi]
    pub fn surviving_pane_restore_current(&self, plan: &OfficeSavedPaneRestore) -> bool {
        self.pane_restore_current(&plan.0)
    }

    #[napi]
    pub fn capture_codex_thread_repair(
        &self,
        id: Utf16String,
    ) -> napi::Result<Option<OfficeSavedCodexThreadRepair>> {
        self.0
            .capture_codex_thread_repair(id.to_vec())
            .map(|repair| repair.map(OfficeSavedCodexThreadRepair))
            .map_err(napi::Error::from_reason)
    }

    #[napi]
    pub fn commit_codex_thread_repair(
        &mut self,
        repair: &OfficeSavedCodexThreadRepair,
        profile_id: Option<Utf16String>,
        thread: Utf16String,
    ) -> napi::Result<bool> {
        self.0
            .commit_codex_thread_repair(&repair.0, profile_id.as_deref(), &thread)
            .map_err(napi::Error::from_reason)
    }

    #[napi]
    pub fn prepare_pin(
        &self,
        id: Utf16String,
        pinned_at: Option<f64>,
    ) -> napi::Result<Option<OfficeSavedPin>> {
        self.0
            .prepare_pin(&id, pinned_at)
            .map(|pin| pin.map(OfficeSavedPin))
            .map_err(napi::Error::from_reason)
    }

    #[napi]
    pub fn commit_pin(&mut self, pin: &OfficeSavedPin) -> bool {
        self.0.commit_pin(&pin.0)
    }

    #[napi]
    pub fn plan_stale(&self, excluded: Vec<Utf16String>) -> OfficeStaleSessionSweep {
        let ids = excluded.into_iter().map(|id| id.to_vec()).collect();
        OfficeStaleSessionSweep(self.0.plan_stale(&ids))
    }

    #[napi]
    pub fn confirm_stale(
        &self,
        sweep: &OfficeStaleSessionSweep,
        excluded: Vec<Utf16String>,
    ) -> OfficeStaleSessionSweep {
        let ids = excluded.into_iter().map(|id| id.to_vec()).collect();
        OfficeStaleSessionSweep(self.0.confirm_stale(&sweep.0, &ids))
    }

    #[napi]
    pub fn commit_stale(
        &mut self,
        sweep: &OfficeStaleSessionSweep,
        excluded: Vec<Utf16String>,
        layouts: Option<ClassInstance<'_, OfficeTabLayouts>>,
        publication: Option<OfficeStaleLayoutPublication>,
    ) -> napi::Result<OfficeStaleCleanup> {
        let ids = excluded.into_iter().map(|id| id.to_vec()).collect();
        let publish_layout = || match (layouts, publication) {
            (Some(layouts), Some(publication)) => {
                layouts.commit_stale(publication, &sweep.0).map(Some)
            }
            (None, None) => Ok(None),
            _ => Err(napi::Error::from_reason(
                "Incomplete stale session layout publication",
            )),
        };
        match self.0.commit_stale(&sweep.0, &ids, publish_layout)? {
            Some(projection) => Ok(OfficeStaleCleanup {
                cleaned: sweep.summaries(),
                projection,
            }),
            None if sweep.0.summaries().next().is_none() => Ok(OfficeStaleCleanup {
                cleaned: Vec::new(),
                projection: None,
            }),
            None => Err(napi::Error::from_reason(
                "Original stale session selection changed",
            )),
        }
    }

    #[napi]
    pub fn get(&self, id: Utf16String) -> Option<String> {
        self.0.get(&id).map(str::to_owned)
    }

    #[napi]
    pub fn sessions_json(&self) -> String {
        self.0.sessions_json()
    }

    #[napi]
    pub fn snapshot(
        &self,
        launches: &OfficeProviderLaunchHistory,
        usage: &OfficeUsageHistory,
        layouts: &OfficeTabLayouts,
    ) -> napi::Result<String> {
        self.0
            .snapshot(&self.1, &launches.0, &usage.0, &layouts.0.borrow())
            .ok_or_else(|| napi::Error::from_reason("Main state assembly is incomplete"))
    }
}
