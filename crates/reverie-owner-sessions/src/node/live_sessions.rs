//! Adapt session registration slots to the console's in-process Session objects.
mod deletion;
mod files;
pub mod models;
mod pane_adoption;
mod pane_recovery;
mod reads;
mod rebuild;
mod removal;
mod settings;
mod snapshots;
mod transcripts;
mod usage;

pub use deletion::{
    OfficeClaimedDeletion, OfficeDeletionDispatch, OfficeDeletionInput, OfficeDeletionIntent,
    OfficeDeletionReview, OfficeDeletionSelection, OfficeDeletionTicket, OfficeSavedDeletion,
    OfficeSelectedDeletion,
};
pub use files::{
    DiscardSessionFiles, OfficeSessionFileInspection, OfficeSessionFileLocations,
    office_prune_agent_preambles, office_retire_session_model_directory,
    office_seed_agent_preamble, office_session_model_directory,
};
pub use pane_adoption::{OfficeAdoptionEffect, OfficePaneAdoptionDriver, OfficePaneAdoptionTurn};
pub use pane_recovery::{
    OfficePaneRecovery, OfficePaneRecoveryDriver, OfficePaneRecoveryTurn, OfficeRecoveryAction,
    OfficeRecoveryPane, OfficeRecoveryWorkspace,
};
pub use reads::{
    OfficeListObservation, OfficeListRequest, OfficeResponseObservation, OfficeSessionCaller,
    OfficeSessionRead, OfficeSessionResponse, office_allows_owned,
};
pub use rebuild::{OfficeRebuildDriver, OfficeRebuildSettlement, OfficeRebuildTurn};
pub use removal::{OfficeRemovalDriver, OfficeRemovalTurn};
pub use settings::{
    AppendTitle, OfficeSessionEdit, OfficeSessionTitle, OfficeSettingTarget, OfficeStoppedPin,
};
pub use snapshots::{OfficeDueSnapshot, OfficeSnapshotAlarm};
pub use transcripts::OfficeTranscriptUpdate;
pub use usage::{OfficeUsageSubscription, OfficeUsageTick};

use super::{
    main_state::OfficeStateSessions, session_identity::OfficeSessionSource,
    usage_history::OfficeUsageHistory,
};
use napi::{
    Error, Result,
    bindgen_prelude::{ClassInstance, Utf16String},
};
use napi_derive::napi;
use reverie_core::live_sessions::{
    ListenerSetup, LiveSessions, RemovalEffect, SessionCleanup, SessionListeners,
    SessionRegistration, capacity::SessionCapacity,
};
use reverie_core::reboot_plan::rebuild::{Effect, Rebuild};
use reverie_host::session_artifacts::RestoreWorkspace;
use reverie_store::main_state::SessionRetirement;

#[napi]
#[derive(Default)]
pub struct OfficeLiveSessions(
    LiveSessions,
    transcripts::Watches,
    Option<usage::Sampler>,
    reads::ReadState,
    snapshots::Saves,
);

impl OfficeLiveSessions {
    fn session_capacity(&self, owner: Option<&[u16]>, limit: Option<f64>) -> SessionCapacity {
        self.0
            .capacity(owner.filter(|name| !name.is_empty()).zip(limit))
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeLiveSlot {
    pub slot: u32,
    pub id: Utf16String,
}

#[napi(object, object_from_js = false)]
pub struct OfficeSessionCapacity {
    pub at_global_cap: bool,
    pub at_user_cap: bool,
    pub global_limit: u32,
    pub user_limit: Option<f64>,
}

impl From<SessionCapacity> for OfficeSessionCapacity {
    fn from(capacity: SessionCapacity) -> Self {
        Self {
            at_global_cap: capacity.at_global_cap,
            at_user_cap: capacity.at_user_cap,
            global_limit: capacity.global_limit,
            user_limit: capacity.user_limit,
        }
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeNewSessionPublication {
    pub slot: Option<u32>,
    pub refusal: Option<OfficeSessionCapacity>,
}

#[napi]
pub struct OfficeSessionCleanup {
    claim: SessionCleanup,
    publication: Option<deletion::Publication>,
}

impl OfficeSessionCleanup {
    fn observe_removal(&self, slot: Option<u32>) {
        if slot.is_some()
            && let Some(proof) = &self.publication
        {
            proof.published();
        }
    }
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeRemovalEffect {
    PrepareCleanup,
    ClearRunningIntent,
    RemoveWithLayout,
    AnnounceRemoval,
    StopGuarded,
    StopSubagents,
    StopSession,
    DetachObservers,
    RemoveSessionFiles,
    Retire,
    RemoveSlot,
    SaveSnapshot,
    ResolveWaits,
    Complete,
}

impl From<RemovalEffect> for OfficeRemovalEffect {
    fn from(effect: RemovalEffect) -> Self {
        match effect {
            RemovalEffect::PrepareCleanup => Self::PrepareCleanup,
            RemovalEffect::ClearRunningIntent => Self::ClearRunningIntent,
            RemovalEffect::RemoveWithLayout => Self::RemoveWithLayout,
            RemovalEffect::AnnounceRemoval => Self::AnnounceRemoval,
            RemovalEffect::StopGuarded => Self::StopGuarded,
            RemovalEffect::StopSubagents => Self::StopSubagents,
            RemovalEffect::StopSession => Self::StopSession,
            RemovalEffect::DetachObservers => Self::DetachObservers,
            RemovalEffect::RemoveSessionFiles => Self::RemoveSessionFiles,
            RemovalEffect::Retire => Self::Retire,
            RemovalEffect::RemoveSlot => Self::RemoveSlot,
            RemovalEffect::SaveSnapshot => Self::SaveSnapshot,
            RemovalEffect::ResolveWaits => Self::ResolveWaits,
            RemovalEffect::Complete => Self::Complete,
        }
    }
}

#[napi]
pub struct OfficeSessionListeners(SessionListeners);

#[napi(object, object_from_js = false)]
pub struct OfficeListenerSetup {
    pub id: u32,
    pub claim: Option<OfficeSessionListeners>,
}

#[napi]
pub struct OfficeSessionVacancy(Rebuild, Option<RestoreWorkspace>);

impl OfficeSessionVacancy {
    fn workspace_current(&self) -> bool {
        self.1.as_ref().is_some_and(RestoreWorkspace::current)
    }
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeRebuildEffect {
    Register,
    Prepare,
    Listen,
    Start,
    RestoreHistory,
    Persist,
    InstallHooks,
    SeedPreamble,
    Announce,
    Complete,
}

impl From<Effect> for OfficeRebuildEffect {
    fn from(effect: Effect) -> Self {
        match effect {
            Effect::Register => Self::Register,
            Effect::Prepare => Self::Prepare,
            Effect::Listen => Self::Listen,
            Effect::Start => Self::Start,
            Effect::RestoreHistory => Self::RestoreHistory,
            Effect::Persist => Self::Persist,
            Effect::InstallHooks => Self::InstallHooks,
            Effect::SeedPreamble => Self::SeedPreamble,
            Effect::Announce => Self::Announce,
            Effect::Complete => Self::Complete,
        }
    }
}

#[napi]
pub struct OfficeSessionRegistration(SessionRegistration);

#[napi]
impl OfficeSessionRegistration {
    #[napi]
    pub fn current(&self) -> bool {
        self.0.current()
    }
}

#[napi]
impl OfficeSessionListeners {
    #[napi]
    pub fn current(&self) -> bool {
        self.0.current()
    }
}

#[napi(object, object_from_js = false)]
pub struct OfficeSessionCleanupPublication {
    pub removed_slot: Option<u32>,
}

#[napi(object, object_from_js = false)]
pub struct OfficeSessionRetirementPublication {
    pub removed_slot: Option<u32>,
    pub changed: bool,
    pub global_warning: Option<String>,
    pub daily_warning: Option<String>,
}

#[napi(object)]
pub struct OfficeSessionSnapshot {
    pub owner: Option<Utf16String>,
    pub json: String,
    pub supplied: Vec<String>,
}

#[napi]
impl OfficeLiveSessions {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi(getter)]
    pub fn size(&self) -> u32 {
        self.0.count().try_into().unwrap_or(u32::MAX)
    }

    #[napi]
    pub fn get(&self, id: Utf16String) -> Option<u32> {
        self.0.get(&id)
    }

    #[napi]
    pub fn capture_registration(&self, id: Utf16String) -> Option<OfficeSessionRegistration> {
        self.0
            .capture_registration(id.to_vec())
            .map(OfficeSessionRegistration)
    }

    #[napi]
    pub fn publish_registered_snapshot(
        &self,
        registration: &OfficeSessionRegistration,
        mut saved: ClassInstance<'_, OfficeStateSessions>,
        snapshot: OfficeSessionSnapshot,
    ) -> Result<bool> {
        let Some(id) = self
            .0
            .snapshot_id(&registration.0, snapshot.owner.as_deref())
        else {
            return Ok(false);
        };
        saved.save_snapshot(id, snapshot, false)?;
        Ok(true)
    }

    #[napi]
    pub fn capacity(
        &self,
        owner: Option<Utf16String>,
        configured_limit: Option<f64>,
    ) -> OfficeSessionCapacity {
        self.session_capacity(owner.as_deref(), configured_limit)
            .into()
    }

    #[napi]
    pub fn register(
        &mut self,
        id: Utf16String,
        replacing: bool,
        source: &OfficeSessionSource,
    ) -> Result<u32> {
        let session = source.shared();
        if &id[..] != session.id() {
            return Err(Error::from_reason(
                "Session identity does not match the map key",
            ));
        }
        let slot = self
            .0
            .register(session, replacing)
            .ok_or_else(|| Error::from_reason("Live session registration is unavailable"))?;
        if replacing {
            self.1.stop(&id);
        }
        Ok(slot)
    }

    #[napi]
    pub fn remove(&mut self, id: Utf16String) -> Option<u32> {
        self.1.stop(&id);
        self.0.remove(&id)
    }

    #[napi]
    pub fn claim_vacancy(&mut self, id: Utf16String) -> Option<OfficeSessionVacancy> {
        self.0
            .claim_vacancy(id.to_vec())
            .map(|claim| OfficeSessionVacancy(Rebuild::new(claim), None))
    }

    #[napi]
    pub fn rebuild_current(
        &self,
        vacancy: &OfficeSessionVacancy,
        owner_current: bool,
        offer_current: bool,
    ) -> bool {
        vacancy.0.current(&self.0, owner_current, offer_current) && vacancy.workspace_current()
    }

    #[napi]
    pub fn vacancy_current(&self, vacancy: &OfficeSessionVacancy) -> bool {
        self.0.vacancy_current(vacancy.0.vacancy())
    }

    #[napi]
    pub fn vacancy_published(&self, vacancy: &OfficeSessionVacancy) -> bool {
        self.0.vacancy_published(vacancy.0.vacancy())
    }

    #[napi]
    pub fn publish_vacancy(
        &mut self,
        vacancy: &OfficeSessionVacancy,
        source: &OfficeSessionSource,
    ) -> Option<u32> {
        self.0.publish_vacancy(vacancy.0.vacancy(), source.shared())
    }

    #[napi]
    pub fn publish_new(
        &mut self,
        vacancy: &OfficeSessionVacancy,
        configured_limit: Option<f64>,
        source: &OfficeSessionSource,
    ) -> OfficeNewSessionPublication {
        match self
            .0
            .publish_new(vacancy.0.vacancy(), configured_limit, source.shared())
        {
            Ok(slot) => OfficeNewSessionPublication {
                slot,
                refusal: None,
            },
            Err(capacity) => OfficeNewSessionPublication {
                slot: None,
                refusal: Some(capacity.into()),
            },
        }
    }

    #[napi]
    pub fn release_vacancy(
        &mut self,
        mut vacancy: ClassInstance<'_, OfficeSessionVacancy>,
    ) -> bool {
        let released = self.0.release_vacancy(vacancy.0.vacancy());
        if released {
            vacancy.1 = None;
        }
        released
    }

    #[napi]
    pub fn begin_listener_setup(&mut self, id: Utf16String) -> Option<OfficeListenerSetup> {
        Some(match self.0.begin_listener_setup(id.to_vec())? {
            ListenerSetup::Start { id, claim } => OfficeListenerSetup {
                id,
                claim: Some(OfficeSessionListeners(claim)),
            },
            ListenerSetup::Join(id) => OfficeListenerSetup { id, claim: None },
        })
    }

    #[napi]
    pub fn authorize_listener_install(&mut self, listeners: &OfficeSessionListeners) -> bool {
        self.0.authorize_listener_install(&listeners.0)
    }

    #[napi]
    pub fn finish_listener_setup(&mut self, listeners: &OfficeSessionListeners, installed: bool) {
        self.0.finish_listener_setup(&listeners.0, installed);
    }

    #[napi]
    pub fn listener_setup_open(&self) -> bool {
        self.0.listener_setup_open()
    }

    #[napi]
    pub fn stop_listener_setup(&mut self) {
        self.0.stop_listener_setup();
    }

    #[napi]
    pub fn release_listeners(&mut self, listeners: &OfficeSessionListeners) -> bool {
        self.0.release_listeners(&listeners.0)
    }

    #[napi]
    pub fn cleanup_pending(&self, id: Utf16String) -> bool {
        self.0.cleanup_pending(&id)
    }

    #[napi]
    pub fn protects_saved_record(&self, id: Utf16String) -> bool {
        self.0.protects_saved_record(&id)
    }

    #[napi]
    pub fn claim_cleanup(
        &mut self,
        id: Utf16String,
        killing: bool,
    ) -> Option<OfficeSessionCleanup> {
        self.0
            .claim_cleanup(id.to_vec(), killing)
            .map(|claim| OfficeSessionCleanup {
                claim,
                publication: None,
            })
    }

    #[napi]
    pub fn cleanup_current(&self, cleanup: &OfficeSessionCleanup) -> bool {
        self.0.cleanup_current(&cleanup.claim)
    }

    #[napi]
    pub fn cleanup_published(&self, cleanup: &OfficeSessionCleanup) -> bool {
        self.0.cleanup_published(&cleanup.claim)
    }

    #[napi]
    pub fn begin_removal(
        &mut self,
        cleanup: &OfficeSessionCleanup,
        guarded: bool,
        pinned: bool,
    ) -> Option<bool> {
        self.0.begin_removal(&cleanup.claim, guarded, pinned)
    }

    #[napi]
    pub fn publish_cleanup(
        &mut self,
        cleanup: &OfficeSessionCleanup,
    ) -> Option<OfficeSessionCleanupPublication> {
        let result = self.0.publish_cleanup(&cleanup.claim)?;
        cleanup.observe_removal(result.removed_slot);
        self.1.retain_current(&self.0);
        Some(OfficeSessionCleanupPublication {
            removed_slot: result.removed_slot,
        })
    }

    #[napi]
    pub fn publish_retiring_cleanup(
        &mut self,
        cleanup: &OfficeSessionCleanup,
        mut saved: ClassInstance<'_, OfficeStateSessions>,
        mut history: ClassInstance<'_, OfficeUsageHistory>,
        now: i64,
    ) -> Result<Option<OfficeSessionRetirementPublication>> {
        let published = self.0.publish_saved_cleanup(&cleanup.claim, |id, usage| {
            let retirement = saved.retire_record(id)?;
            let (global, daily) = history.retire_session(id, usage, now);
            Ok::<_, Error>((retirement, global, daily))
        })?;
        self.1.retain_current(&self.0);
        Ok(published.map(|(publication, (retirement, global, daily))| {
            cleanup.observe_removal(publication.removed_slot);
            OfficeSessionRetirementPublication {
                removed_slot: publication.removed_slot,
                changed: !matches!(retirement, SessionRetirement::Absent)
                    || global.updated
                    || daily.updated,
                global_warning: global.warning,
                daily_warning: daily.warning,
            }
        }))
    }

    #[napi]
    pub fn publish_cleanup_snapshot(
        &mut self,
        cleanup: &OfficeSessionCleanup,
        mut saved: ClassInstance<'_, OfficeStateSessions>,
        snapshot: OfficeSessionSnapshot,
        stopped: bool,
    ) -> Result<Option<OfficeSessionCleanupPublication>> {
        let owner = snapshot.owner.as_deref().map(<[u16]>::to_vec);
        let published =
            self.0
                .publish_cleanup_snapshot(&cleanup.claim, owner.as_deref(), |id| {
                    saved.save_snapshot(id, snapshot, stopped)
                })?;
        self.1.retain_current(&self.0);
        Ok(
            published.map(|(publication, ())| OfficeSessionCleanupPublication {
                removed_slot: publication.removed_slot,
            }),
        )
    }

    #[napi]
    pub fn release_cleanup(&mut self, cleanup: &OfficeSessionCleanup) -> bool {
        self.0.release_cleanup(&cleanup.claim)
    }

    #[napi]
    pub fn clear_cleanups(&mut self) {
        self.0.clear_cleanups();
    }

    #[napi]
    pub fn clear(&mut self) {
        self.4.clear();
        self.1.clear();
        self.0.clear();
    }

    #[napi]
    pub fn next(&self, after: u32) -> Option<OfficeLiveSlot> {
        self.0.next(after).map(|(slot, id)| OfficeLiveSlot {
            slot,
            id: id.to_vec().into(),
        })
    }
}
