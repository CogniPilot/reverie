//! Bind a boot scan to the original recovery offer before any external lookup.
//! Keep accepted records native until an authorized request spends them.
use reverie_contracts::{
    native_thread::RebootProtocol,
    reboot_restore::{Evidence, OfferSnapshot, Rejection, SavedOfferCandidate},
};
use reverie_core::reboot_plan::{OfferStamp, Plan};
use reverie_host::session_artifacts::{RestoreWorkspace, session_boot_time};
use reverie_store::main_state::SavedBootOffer;

type Id = Vec<u16>;

pub struct BootScan(OfferStamp);

pub struct Observation {
    pub live_pane_count: f64,
    pub dead_session_count: f64,
    pub uptime_seconds: f64,
}

pub struct BootOffer {
    stamp: OfferStamp,
    entries: Vec<(Id, OfferSnapshot)>,
    skipped: Vec<(Id, Rejection)>,
}

pub struct Installed {
    pub offered: usize,
    pub skipped: Vec<(Id, Rejection)>,
}

impl BootScan {
    pub fn begin(plan: &Plan<OfferSnapshot>) -> Self {
        Self(plan.stamp())
    }

    /// No borrow of the live plan survives protocol lookup. A callback can
    /// replace or dismiss an offer without allowing an older scan to undo it.
    pub fn prepare<E>(
        &self,
        saved: &SavedBootOffer,
        observation: Observation,
        mut protocol: impl FnMut(Id) -> Result<RebootProtocol, E>,
    ) -> Result<Option<BootOffer>, E> {
        let evidence = Evidence {
            live_pane_count: observation.live_pane_count,
            dead_session_count: observation.dead_session_count,
            booted_at: session_boot_time(observation.uptime_seconds),
            newest_persisted_activity_at: saved.latest_activity(),
        };
        if !evidence.suggests_reboot() {
            return Ok(None);
        }
        let mut offer = BootOffer {
            stamp: self.0.clone(),
            entries: Vec::new(),
            skipped: Vec::new(),
        };
        for (id, row) in saved.rows() {
            let Some(candidate) = row.and_then(|raw| SavedOfferCandidate::parse(raw).ok()) else {
                offer.skipped.push((id.to_vec(), Rejection::WrongRecord));
                continue;
            };
            let mode = candidate.effective_mode();
            let selected = candidate.select(id, &protocol(mode)?, false);
            match selected.and_then(require_workspace) {
                Ok(entry) => offer.entries.push((id.to_vec(), entry)),
                Err(reason) => offer.skipped.push((id.to_vec(), reason)),
            }
        }
        Ok(Some(offer))
    }
}

// The actual launch reopens and pins this workspace at spend time.
fn require_workspace(entry: OfferSnapshot) -> Result<OfferSnapshot, Rejection> {
    entry
        .workspace()
        .and_then(RestoreWorkspace::open)
        .ok_or(Rejection::WorkspaceMissing)?;
    Ok(entry)
}

impl BootOffer {
    pub fn install(self, plan: &mut Plan<OfferSnapshot>, now: f64) -> Option<Installed> {
        let offered = plan.install_if_idle(&self.stamp, self.entries, now)?;
        Some(Installed {
            offered,
            skipped: self.skipped,
        })
    }
}

#[cfg(test)]
mod tests;
