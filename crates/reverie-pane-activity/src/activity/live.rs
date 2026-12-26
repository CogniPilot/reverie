use super::PANE_PROBE_MIN_INTERVAL_MS;

/// The activity of one pane and the last admitted read of its footer.
#[derive(Default)]
pub struct PaneActivity {
    working: bool,
    watching: Option<String>,
    last_probe_at: Option<u64>,
    probe_working: Option<bool>,
    probe_sequence: u32,
    pending_probe: Option<u32>,
}

impl PaneActivity {
    pub fn working(&self) -> bool {
        self.working
    }

    pub fn note_working(&mut self) -> bool {
        !std::mem::replace(&mut self.working, true)
    }

    pub fn note_idle(&mut self) {
        self.working = false;
    }

    pub fn watching(&self) -> Option<&str> {
        self.watching.as_deref()
    }

    pub fn clear_watching(&mut self) {
        self.watching = None;
    }

    pub fn probe_working(&self) -> Option<bool> {
        self.probe_working
    }

    pub fn probe_current(&self, id: u32) -> bool {
        self.pending_probe == Some(id)
    }

    pub fn begin_probe(&mut self, now: u64) -> Option<u32> {
        if self.pending_probe.is_some()
            || self
                .last_probe_at
                .is_some_and(|at| now.saturating_sub(at) < PANE_PROBE_MIN_INTERVAL_MS)
        {
            return None;
        }
        let id = self.probe_sequence.checked_add(1)?;
        self.probe_sequence = id;
        self.last_probe_at = Some(now);
        self.pending_probe = Some(id);
        Some(id)
    }

    /// Return a change only for the exact pending read. An observed unreadable
    /// pane has no known working line or background label.
    pub fn complete_probe(
        &mut self,
        id: u32,
        working: Option<bool>,
        watching: Option<String>,
    ) -> Option<bool> {
        if self.pending_probe != Some(id) {
            return None;
        }
        self.pending_probe = None;
        self.probe_working = working;
        let changed = self.watching != watching;
        self.watching = watching;
        Some(changed)
    }

    pub fn cancel_probe(&mut self, id: u32) {
        if self.pending_probe == Some(id) {
            self.pending_probe = None;
        }
    }

    pub fn discard_probes(&mut self) {
        self.last_probe_at = None;
        self.probe_working = None;
        self.pending_probe = None;
    }
}

#[cfg(test)]
mod tests;
