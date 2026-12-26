use crate::node::deadline::OfficePaneDeadline;
use reverie_core::session_terminal::first_run_receipts::FirstRunReceipts;
use tokio::sync::watch;

/// The pending pane read and key receipts for a single Office session.
#[derive(Default)]
pub(super) struct FirstRunReads {
    retry: Option<(u32, watch::Sender<()>)>,
    pub(super) receipts: FirstRunReceipts,
}

impl FirstRunReads {
    pub(super) fn schedule(&mut self, delay_ms: u64) -> Option<OfficePaneDeadline> {
        if self.retry.is_some() {
            return None;
        }
        let id = self.receipts.next_id()?;
        let (cancel, deadline) = OfficePaneDeadline::start(id, delay_ms);
        self.retry = Some((id, cancel));
        Some(deadline)
    }

    pub(super) fn finish_retry(&mut self, id: u32) -> bool {
        if self
            .retry
            .as_ref()
            .is_none_or(|(pending, _)| *pending != id)
        {
            return false;
        }
        self.retry = None;
        true
    }

    pub(super) fn claim(&mut self) -> Option<u32> {
        let claim = self.receipts.claim_read()?;
        self.retry = None;
        Some(claim)
    }

    pub(super) fn stop(&mut self) {
        self.retry = None;
        self.receipts.clear();
    }
}
