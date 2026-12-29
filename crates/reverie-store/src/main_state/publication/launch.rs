//! Only a successful main-state transaction can publish or retire a launch.
use super::{
    MainStatePublication, PublicationKind, StoppedRevision, Submission, submission::TransferKind,
};
use crate::error::{Result, StoreError, StoreFault, need};
use reverie_contracts::provider_launch::state_edit::{self, Change};
use reverie_core::provider_launch::{Publication, Retirement, WriterAdmission};

pub(super) enum ProviderEffect {
    Publish {
        admission: WriterAdmission,
        id: Vec<u16>,
        intent: String,
        prior: Option<String>,
    },
    Retire {
        id: Vec<u16>,
        removal: Retirement,
    },
    RetireSaved(Vec<u16>),
}

impl ProviderEffect {
    pub(super) fn session(&self) -> &[u16] {
        match self {
            Self::Publish { id, .. } | Self::Retire { id, .. } | Self::RetireSaved(id) => id,
        }
    }

    pub(super) fn committed(self, owner: &mut MainStatePublication) {
        owner.loaded_launches.remove(self.session());
        match self {
            Self::Publish {
                admission,
                intent,
                prior,
                ..
            } => {
                admission.committed_to(owner.launch_owner.clone(), intent, prior);
            }
            Self::Retire { removal, .. } => removal.committed(),
            Self::RetireSaved(_) => {}
        }
    }
}

fn changed(_: impl Sized) -> StoreError {
    StoreError::Refused(StoreFault::Changed)
}

impl MainStatePublication {
    /// Only a projection of the named absent view can remove its denial.
    /// The owner rechecks the Company retirement before and after publication.
    pub fn submit_absent(
        &mut self,
        base: &str,
        target: &state_edit::AbsentLaptop<'_>,
    ) -> Result<(Submission, String, String)> {
        let original = self.denials.row_json(target.session);
        let (json, saved) =
            state_edit::clear_absent(base, target, original.as_deref()).map_err(changed)?;
        let ticket = self.submit_snapshot(
            json.clone(),
            TransferKind::Save(PublicationKind::Checked),
            original.map(|_| ProviderEffect::RetireSaved(target.session.to_vec())),
        )?;
        Ok((ticket, json, saved))
    }

    /// The original writer supplies both rows. The caller can check the
    /// previous denial against its live owner, but cannot substitute one.
    pub fn submit_unused(
        &mut self,
        launch: &mut Publication,
        base: &str,
        id: &[u16],
        expected_prior: Option<&str>,
    ) -> Result<(Submission, String)> {
        let (original, restore) = launch
            .retained_intent(&self.launch_owner)
            .ok_or(StoreError::Refused(StoreFault::Changed))?;
        need(restore == expected_prior, StoreFault::Changed)?;
        self.require_observed_launch(id, Some(original))?;
        let json = state_edit::project(base, id, Some(original), Change::RetireUnused { restore })
            .map_err(changed)?;
        let removal = launch.reserve_unused().map_err(changed)?;
        let ticket = self.submit_snapshot(
            json.clone(),
            TransferKind::Save(PublicationKind::Checked),
            Some(ProviderEffect::Retire {
                id: id.to_vec(),
                removal,
            }),
        )?;
        Ok((ticket, json))
    }

    /// Loaded sessions have no in-process launch. In both cases the stopped
    /// revision pins the session and its denial through a lost reply.
    pub fn submit_stopped(
        &mut self,
        recovery: &StoppedRevision,
        base: &str,
        snapshot: &str,
        launch: Option<&mut Publication>,
    ) -> Result<(Submission, String)> {
        let (id, original) = recovery.launch(&self.epoch)?;
        let json = state_edit::project(base, id, original, Change::RetireStopped { snapshot })
            .map_err(changed)?;
        let effect = if let Some(launch) = launch {
            let (intent, _) = launch
                .retained_intent(&self.launch_owner)
                .ok_or(StoreError::Refused(StoreFault::Changed))?;
            need(Some(intent) == original, StoreFault::Changed)?;
            Some(ProviderEffect::Retire {
                id: id.to_vec(),
                removal: launch.reserve_stopped().map_err(changed)?,
            })
        } else if original.is_some() {
            // Dropping the live handle must never turn a new launch into a
            // denial observed on startup. Only that initial row can use this path.
            need(self.loaded_launches.contains(id), StoreFault::Changed)?;
            Some(ProviderEffect::RetireSaved(id.to_vec()))
        } else {
            None
        };
        let ticket = self.submit_snapshot(
            json.clone(),
            TransferKind::Stopped(recovery.clone()),
            effect,
        )?;
        Ok((ticket, json))
    }
}
