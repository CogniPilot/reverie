//! Adapt session registration slots to the console's in-process Session objects.
mod pane_adoption;
mod rebuild;
mod removal;
mod transcripts;
mod usage;

pub use pane_adoption::{
    OfficeAdoptionEffect, OfficePaneAdoption, OfficePaneAdoptionDriver, OfficePaneAdoptionTurn,
};
pub use rebuild::{OfficeRebuildDriver, OfficeRebuildTurn};
pub use removal::{OfficeRemovalDriver, OfficeRemovalTurn};
pub use transcripts::OfficeTranscriptUpdate;
pub use usage::{OfficeUsageSubscription, OfficeUsageTick};

use super::{
    main_state::OfficeStateSessions, session_usage::OfficeUsageSource,
    usage_history::OfficeUsageHistory,
};
use napi::{
    Error, Result,
    bindgen_prelude::{ClassInstance, Utf16String},
};
use napi_derive::napi;
use reverie_core::live_sessions::{
    ListenerSetup, LiveSessions, RemovalEffect, SessionCleanup, SessionListeners,
    SessionRegistration, SessionVacancy,
    capacity::{OwnerCapacity, SessionCapacity},
};
use reverie_core::reboot_plan::rebuild::{Effect, Rebuild};
use reverie_store::main_state::SessionRetirement;

#[napi]
#[derive(Default)]
pub struct OfficeLiveSessions(LiveSessions, transcripts::Watches, Option<usage::Sampler>);

#[napi(object, object_from_js = false)]
pub struct OfficeLiveSlot {
    pub slot: u32,
    pub id: Utf16String,
}

#[napi(object, object_to_js = false)]
pub struct OfficeOwnerCapacity {
    pub count: u32,
    pub configured_limit: f64,
}

impl From<OfficeOwnerCapacity> for OwnerCapacity {
    fn from(owner: OfficeOwnerCapacity) -> Self {
        Self {
            count: owner.count,
            configured_limit: owner.configured_limit,
        }
    }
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

#[napi]
pub fn office_session_capacity(
    total: u32,
    owner: Option<OfficeOwnerCapacity>,
) -> OfficeSessionCapacity {
    SessionCapacity::evaluate(total, owner.map(Into::into)).into()
}

#[napi(object, object_from_js = false)]
pub struct OfficeNewSessionPublication {
    pub slot: Option<u32>,
    pub refusal: Option<OfficeSessionCapacity>,
}

#[napi]
pub struct OfficeSessionCleanup {
    claim: SessionCleanup,
}

#[napi(string_enum = "kebab-case")]
pub enum OfficeRemovalEffect {
    PrepareCleanup,
    ClearRunningIntent,
    RemoveWithLayout,
    AnnounceRemoval,
    StopGuarded,
    ClearDisplacement,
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
            RemovalEffect::ClearDisplacement => Self::ClearDisplacement,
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
pub struct OfficeSessionVacancy(SessionVacancy, Rebuild);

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
    pub fn registration_current(&self, registration: &OfficeSessionRegistration) -> bool {
        self.0.registration_current(&registration.0)
    }

    #[napi]
    pub fn publish_registered_snapshot(
        &self,
        registration: &OfficeSessionRegistration,
        mut saved: ClassInstance<'_, OfficeStateSessions>,
        snapshot: OfficeSessionSnapshot,
    ) -> Result<bool> {
        let Some(id) = self.0.registered_id(&registration.0) else {
            return Ok(false);
        };
        saved.save_snapshot(id, snapshot, false)?;
        Ok(true)
    }

    #[napi]
    pub fn register(
        &mut self,
        id: Utf16String,
        replacing: bool,
        usage: Option<&OfficeUsageSource>,
    ) -> Result<u32> {
        let slot = self
            .0
            .register(id.to_vec(), replacing, OfficeUsageSource::counters(usage))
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
            .map(|claim| OfficeSessionVacancy(claim, Rebuild::default()))
    }

    #[napi]
    pub fn rebuild_current(
        &self,
        vacancy: &OfficeSessionVacancy,
        owner_current: bool,
        offer_current: bool,
    ) -> bool {
        vacancy
            .1
            .current(&self.0, &vacancy.0, owner_current, offer_current)
    }

    #[napi]
    pub fn vacancy_current(&self, vacancy: &OfficeSessionVacancy) -> bool {
        self.0.vacancy_current(&vacancy.0)
    }

    #[napi]
    pub fn vacancy_published(&self, vacancy: &OfficeSessionVacancy) -> bool {
        self.0.vacancy_published(&vacancy.0)
    }

    #[napi]
    pub fn publish_vacancy(
        &mut self,
        vacancy: &OfficeSessionVacancy,
        usage: Option<&OfficeUsageSource>,
    ) -> Option<u32> {
        self.0
            .publish_vacancy(&vacancy.0, OfficeUsageSource::counters(usage))
    }

    #[napi]
    pub fn publish_new(
        &mut self,
        vacancy: &OfficeSessionVacancy,
        owner: Option<OfficeOwnerCapacity>,
        usage: Option<&OfficeUsageSource>,
    ) -> OfficeNewSessionPublication {
        match self.0.publish_new(
            &vacancy.0,
            owner.map(Into::into),
            OfficeUsageSource::counters(usage),
        ) {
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
    pub fn release_vacancy(&mut self, vacancy: &OfficeSessionVacancy) -> bool {
        self.0.release_vacancy(&vacancy.0)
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
    pub fn cleanup_killing(&self, id: Utf16String) -> bool {
        self.0.cleanup_killing(&id)
    }

    #[napi]
    pub fn claim_cleanup(
        &mut self,
        id: Utf16String,
        killing: bool,
    ) -> Option<OfficeSessionCleanup> {
        self.0
            .claim_cleanup(id.to_vec(), killing)
            .map(|claim| OfficeSessionCleanup { claim })
    }

    #[napi]
    pub fn claim_registered_cleanup(
        &mut self,
        registration: &OfficeSessionRegistration,
        killing: bool,
    ) -> Option<OfficeSessionCleanup> {
        self.0
            .claim_registered_cleanup(&registration.0, killing)
            .map(|claim| OfficeSessionCleanup { claim })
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

    /// Retire an authorized detached row while its identity has no live holder.
    /// The saved comparison and mutation run synchronously inside this boundary.
    #[napi]
    pub fn retire_detached(
        &self,
        id: Utf16String,
        observed: String,
        mut saved: ClassInstance<'_, OfficeStateSessions>,
    ) -> Result<&'static str> {
        if self.0.protects_saved_record(id.as_ref()) {
            return Ok("held");
        }
        saved.retire_observed_record(id.as_ref(), &observed)
    }

    #[napi]
    pub fn publish_cleanup_snapshot(
        &mut self,
        cleanup: &OfficeSessionCleanup,
        mut saved: ClassInstance<'_, OfficeStateSessions>,
        snapshot: OfficeSessionSnapshot,
        stopped: bool,
    ) -> Result<Option<OfficeSessionCleanupPublication>> {
        let published = self.0.publish_cleanup_snapshot(&cleanup.claim, |id| {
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
